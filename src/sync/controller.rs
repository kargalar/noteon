use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::assistant::{
    runner::{self, RunEvent, RunHandle, RunRequest},
    tools::ToolHost,
};
use crate::domain::model::PageId;
use crate::error::Result;
use crate::storage::sync_data::{Applied, Snapshot, SyncStore, Update, Version};

use super::assets::{Asset, AssetRecord, MAX_ASSET_BYTES};
use super::assistant::{self, AssistantRequest};
use super::wire::Channel;
use super::{Key, invalid, random};

const PORT: u16 = 42739;
const SYNC_INTERVAL: Duration = Duration::from_secs(15);
const OFFLINE_RETRY: Duration = Duration::from_secs(3);
const PAIR_LIFETIME: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(900);
const PAIR_HEADER: &str = "noteon-pair-v1:";
const DISCOVERY_HEADER: &str = "noteon-find-v1:";
const DISCOVERY_REPLY: &str = "noteon-here-v1:";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Computer,
    Mobile,
}

impl Role {
    pub fn current() -> Self {
        if cfg!(target_os = "android") {
            Self::Mobile
        } else {
            Self::Computer
        }
    }
}

#[derive(Clone, Default)]
pub struct Status {
    pub message: String,
    pub pairing_code: Option<String>,
    pub peers: Vec<(String, String)>,
    pub conflicts: Vec<(String, String)>,
    pub marks: HashSet<PageId>,
    pub shared: HashSet<PageId>,
    pub known: HashSet<PageId>,
    pub pending: HashSet<PageId>,
    pub assistant_peers: HashSet<String>,
    pub connected: bool,
}

type SharedStatus = Arc<Mutex<Status>>;

enum Command {
    PairCode,
    Pair(String),
    Now,
    Mark { page: PageId, enabled: bool },
    Resolve { page: Key, use_local: bool },
    Forget(Key),
    AllowAssistant { peer: Key, enabled: bool },
    Shutdown,
}

pub struct ApplyJob {
    pub(crate) update: Update,
    pub(crate) reply: mpsc::SyncSender<Result<Applied>>,
    pub(crate) expires: Instant,
}

pub struct Controller {
    commands: mpsc::Sender<Command>,
    jobs: mpsc::Receiver<ApplyJob>,
    status: SharedStatus,
    running: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Controller {
    pub fn start(workspace: PathBuf, context: egui::Context, role: Role) -> Result<Self> {
        let (commands_tx, commands_rx) = mpsc::channel();
        let (jobs_tx, jobs_rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let running = Arc::new(AtomicBool::new(true));
        let runtime = Runtime {
            jobs: jobs_tx,
            status: status.clone(),
            context,
            running: running.clone(),
        };
        let thread = thread::Builder::new()
            .name("noteon-lan-sync".into())
            .spawn(move || {
                if let Err(error) = start(&workspace, runtime.clone(), commands_rx, role) {
                    runtime.message(error.to_string(), false);
                }
            })?;
        Ok(Self {
            commands: commands_tx,
            jobs: jobs_rx,
            status,
            running,
            thread: Some(thread),
        })
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    pub fn has_pending_pages(&self, pages: impl IntoIterator<Item = PageId>) -> bool {
        let status = guard(&self.status);
        pages.into_iter().any(|page| status.pending.contains(&page))
    }

    pub fn includes_page(&self, page: PageId, ancestors: impl IntoIterator<Item = PageId>) -> bool {
        let status = guard(&self.status);
        status.marks.contains(&page)
            || status.shared.contains(&page)
            || ancestors.into_iter().any(|ancestor| {
                status.marks.contains(&ancestor) || status.shared.contains(&ancestor)
            })
    }

    pub fn next_job(&self) -> Option<ApplyJob> {
        self.jobs.try_recv().ok()
    }

    pub fn create_pair_code(&self) {
        let _ = self.commands.send(Command::PairCode);
    }
    pub fn pair(&self, code: String) {
        let _ = self.commands.send(Command::Pair(code));
    }
    pub fn sync_now(&self) {
        let _ = self.commands.send(Command::Now);
    }

    pub fn mark(&self, page: PageId, enabled: bool) {
        let _ = self.commands.send(Command::Mark { page, enabled });
    }

    pub fn resolve(&self, page: &str, use_local: bool) {
        if let Some(page) = Key::parse(page) {
            let _ = self.commands.send(Command::Resolve { page, use_local });
        }
    }

    pub fn forget(&self, peer: &str) {
        if let Some(peer) = Key::parse(peer) {
            let _ = self.commands.send(Command::Forget(peer));
        }
    }

    pub fn allow_assistant(&self, peer: &str, enabled: bool) {
        if let Some(peer) = Key::parse(peer) {
            let _ = self
                .commands
                .send(Command::AllowAssistant { peer, enabled });
        }
    }

    pub(crate) fn start_assistant(request: RunRequest) -> RunHandle {
        runner::start_remote_task(request.context.clone(), move |sender, cancel| {
            let request_data = AssistantRequest {
                prompt: request.prompt,
                model: request.model.trim().to_owned(),
                effort: request.effort.trim().to_owned(),
            };
            request_data.validate()?;
            let device = Device::open(&request.data_directory)?;
            let hub = device
                .hub()?
                .ok_or_else(|| invalid("Pair with a computer in Sync to use the assistant."))?;
            let snapshot = runner::create_snapshot(&request.data_directory)?;
            let _ = sender.send(RunEvent::SnapshotReady(snapshot));
            let mut tools =
                ToolHost::open(&request.data_directory.join(crate::config::DATABASE_FILE))?;
            let (mut channel, _) = connect_to(&hub.id, &hub.credential, vec![hub.address])?;
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            channel.send(&Request::Assistant(request_data))?;
            match channel.receive()? {
                Response::AssistantReady => {
                    assistant::mobile(&mut channel, &mut tools, sender, cancel, &request.context)
                }
                Response::Error(message) => Err(invalid(message)),
                _ => Err(invalid(
                    "The computer does not support Android assistant sessions.",
                )),
            }
        })
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

#[derive(Clone)]
struct Runtime {
    jobs: mpsc::Sender<ApplyJob>,
    status: SharedStatus,
    context: egui::Context,
    running: Arc<AtomicBool>,
}

impl Runtime {
    fn status(&self, update: impl FnOnce(&mut Status)) {
        update(
            &mut self
                .status
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        );
        #[cfg(target_os = "android")]
        if !crate::platform::android::is_active() {
            return;
        }
        self.context.request_repaint();
    }

    fn message(&self, message: impl Into<String>, connected: bool) {
        self.status(|status| {
            status.message = message.into();
            status.connected = connected;
        });
    }

    fn apply(&self, update: Update) -> Result<Applied> {
        let (reply, receiver) = mpsc::sync_channel(1);
        let timeout = Duration::from_secs(9);
        self.jobs
            .send(ApplyJob {
                update,
                reply,
                expires: Instant::now() + timeout,
            })
            .map_err(|_| invalid("The workspace closed."))?;
        #[cfg(target_os = "android")]
        let should_repaint = crate::platform::android::is_active();
        #[cfg(not(target_os = "android"))]
        let should_repaint = true;
        if should_repaint {
            self.context.request_repaint();
        }
        receiver
            .recv_timeout(timeout)
            .map_err(|_| invalid("The workspace is busy. Sync will retry."))?
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Credential {
    id: Key,
    secret: String,
}

impl Credential {
    fn new() -> Result<Self> {
        Ok(Self {
            id: Key::new()?,
            secret: hex::encode(random::<32>()?),
        })
    }

    fn bytes(&self) -> Result<[u8; 32]> {
        let mut secret = [0; 32];
        if Key::parse(self.id.as_str()).is_none()
            || hex::decode_to_slice(&self.secret, &mut secret).is_err()
        {
            return Err(invalid("Invalid pairing key."));
        }
        Ok(secret)
    }
}

#[derive(Clone)]
struct Draft {
    credential: Credential,
    until: Instant,
}

#[derive(Clone)]
struct PairCode {
    hub: Key,
    draft: Credential,
    addresses: Vec<Ipv4Addr>,
}

impl PairCode {
    fn encode(&self) -> String {
        let addresses = self
            .addresses
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{PAIR_HEADER}{}:{}:{}:{addresses}",
            self.hub.as_str(),
            self.draft.id.as_str(),
            self.draft.secret
        )
    }

    fn decode(code: &str) -> Result<Self> {
        let mut parts = code
            .trim()
            .strip_prefix(PAIR_HEADER)
            .unwrap_or_default()
            .splitn(4, ':');
        let invalid_code = || invalid("Scan a current pairing code from Noteon on the computer.");
        let hub = parts.next().and_then(Key::parse).ok_or_else(invalid_code)?;
        let id = parts.next().and_then(Key::parse).ok_or_else(invalid_code)?;
        let secret = parts
            .next()
            .filter(|value| value.len() == 64)
            .ok_or_else(invalid_code)?
            .to_owned();
        let draft = Credential { id, secret };
        draft.bytes()?;
        let addresses = parts
            .next()
            .unwrap_or_default()
            .split(',')
            .take(12)
            .filter_map(|part| {
                part.parse::<Ipv4Addr>()
                    .ok()
                    .filter(|address| usable(*address))
            })
            .collect();
        Ok(Self {
            hub,
            draft,
            addresses,
        })
    }
}

#[derive(Clone)]
struct Hub {
    id: Key,
    credential: Credential,
    address: Ipv4Addr,
}

struct Device {
    db: Connection,
    id: Key,
}

impl Device {
    fn open(directory: &Path) -> Result<Self> {
        let db = Connection::open(directory.join("sync-device.sqlite"))?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS identity(key TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS peers(key TEXT PRIMARY KEY,secret TEXT NOT NULL,name TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS assistant_peers(key TEXT PRIMARY KEY REFERENCES peers(key) ON DELETE CASCADE);
             CREATE TABLE IF NOT EXISTS hub(singleton INTEGER PRIMARY KEY CHECK(singleton=1),key TEXT NOT NULL,
                client TEXT NOT NULL,secret TEXT NOT NULL,address TEXT NOT NULL);",
        )?;
        let id: Option<String> = db
            .query_row("SELECT key FROM identity", [], |row| row.get(0))
            .optional()?;
        let id = if let Some(id) = id {
            Key::parse(&id).ok_or_else(|| invalid("Invalid sync device identity."))?
        } else {
            let key = Key::new()?;
            db.execute("INSERT INTO identity(key) VALUES(?1)", [key.as_str()])?;
            key
        };
        Ok(Self { db, id })
    }

    fn peers(&self) -> Result<Vec<(String, String)>> {
        let mut query = self
            .db
            .prepare("SELECT key,name FROM peers ORDER BY name,key")?;
        Ok(query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn assistant_peers(&self) -> Result<HashSet<String>> {
        let mut query = self.db.prepare("SELECT key FROM assistant_peers")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn assistant_allowed(&self, peer: &Key) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM assistant_peers WHERE key=?1)",
            [peer.as_str()],
            |row| row.get(0),
        )?)
    }

    fn allow_assistant(&self, peer: &Key, enabled: bool) -> Result<()> {
        if enabled {
            self.db.execute(
                "INSERT OR IGNORE INTO assistant_peers(key) SELECT key FROM peers WHERE key=?1",
                [peer.as_str()],
            )?;
        } else {
            self.db
                .execute("DELETE FROM assistant_peers WHERE key=?1", [peer.as_str()])?;
        }
        Ok(())
    }

    fn secret(&self, peer: &Key) -> Result<Option<[u8; 32]>> {
        let secret: Option<String> = self
            .db
            .query_row(
                "SELECT secret FROM peers WHERE key=?1",
                [peer.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        secret
            .map(|secret| {
                Credential {
                    id: peer.clone(),
                    secret,
                }
                .bytes()
            })
            .transpose()
    }

    fn add_peer(&self, credential: Credential, name: &str) -> Result<()> {
        credential.bytes()?;
        let name = name.trim().chars().take(64).collect::<String>();
        self.db.execute(
            "INSERT INTO peers(key,secret,name) VALUES(?1,?2,?3)",
            params![credential.id.as_str(), credential.secret, name],
        )?;
        Ok(())
    }

    fn hub(&self) -> Result<Option<Hub>> {
        let hub = self
            .db
            .query_row(
                "SELECT key,client,secret,address FROM hub WHERE singleton=1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        hub.map(|(key, client, secret, address)| {
            let key = Key::parse(&key).ok_or_else(|| invalid("Invalid computer identifier."))?;
            let client = Key::parse(&client).ok_or_else(|| invalid("Invalid phone identifier."))?;
            let address = address
                .parse()
                .map_err(|_| invalid("Invalid computer address."))?;
            Ok(Hub {
                id: key,
                credential: Credential { id: client, secret },
                address,
            })
        })
        .transpose()
    }

    fn set_hub(&self, hub: &Hub) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO hub(singleton,key,client,secret,address) VALUES(1,?1,?2,?3,?4)",
            params![
                hub.id.as_str(),
                hub.credential.id.as_str(),
                hub.credential.secret,
                hub.address.to_string()
            ],
        )?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
enum Request {
    Pair {
        credential: Credential,
        name: String,
    },
    Manifest,
    Pull(Key),
    GetAsset(Asset),
    Push {
        key: Key,
        expected: Option<String>,
        snapshot: Option<Box<Snapshot>>,
        new_root: bool,
    },
    Done,
    Confirm(Vec<Key>),
    Assistant(AssistantRequest),
}

#[derive(Serialize, Deserialize)]
enum Response {
    Paired,
    Manifest(Vec<Version>),
    Page(Option<Box<Snapshot>>),
    Asset(u64),
    Need(Vec<Asset>),
    Pushed { digest: Option<String>, stale: bool },
    Error(String),
    AssistantReady,
    Confirmed,
}

fn guard<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn start(
    path: &Path,
    runtime: Runtime,
    commands: mpsc::Receiver<Command>,
    role: Role,
) -> Result<()> {
    let store = SyncStore::open(path)?;
    let device = Device::open(store.directory())?;
    if role == Role::Computer {
        host_loop(store, device, runtime, commands)
    } else {
        mobile_loop(store, device, runtime, commands)
    }
}

struct Server {
    store: Mutex<SyncStore>,
    device: Mutex<Device>,
    draft: Mutex<Option<Draft>>,
    last_seen: Mutex<Option<Instant>>,
    runtime: Runtime,
    assistant: Mutex<()>,
}

fn host_loop(
    store: SyncStore,
    device: Device,
    runtime: Runtime,
    commands: mpsc::Receiver<Command>,
) -> Result<()> {
    let hub = device.id.clone();
    let server = Arc::new(Server {
        store: Mutex::new(store),
        device: Mutex::new(device),
        draft: Mutex::new(None),
        last_seen: Mutex::new(None),
        runtime,
        assistant: Mutex::new(()),
    });
    let mut sockets = None;
    let mut connected: Vec<thread::JoinHandle<()>> = Vec::new();
    let mut next_pending_update = Instant::now();
    let mut peers = guard(&server.device).peers()?;
    let permissions = guard(&server.device).assistant_peers()?;
    server.runtime.status(|status| {
        status.peers = peers.clone();
        status.assistant_peers = permissions;
        status.message = "Select the pages to sync, then pair a device.".into();
    });
    set_marks(&server.runtime, &guard(&server.store), false)?;

    loop {
        match commands.recv_timeout(Duration::from_millis(120)) {
            Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(command) => {
                let result = (|| {
                    match command {
                        Command::PairCode => {
                            if sockets.is_none() {
                                sockets = Some(listen()?);
                            }
                            let credential = Credential::new()?;
                            let code = PairCode {
                                hub: hub.clone(),
                                draft: credential.clone(),
                                addresses: local_addresses(),
                            }
                            .encode();
                            *guard(&server.draft) = Some(Draft {
                                credential,
                                until: Instant::now() + PAIR_LIFETIME,
                            });
                            server
                                .runtime
                                .status(|status| status.pairing_code = Some(code));
                        }
                        Command::Forget(peer) => {
                            guard(&server.device)
                                .db
                                .execute("DELETE FROM peers WHERE key=?1", [peer.as_str()])?;
                        }
                        Command::AllowAssistant { peer, enabled } => {
                            let device = guard(&server.device);
                            device.allow_assistant(&peer, enabled)?;
                            let permissions = device.assistant_peers()?;
                            server
                                .runtime
                                .status(|status| status.assistant_peers = permissions);
                        }
                        Command::Mark { page, enabled } => {
                            let mut store = guard(&server.store);
                            store.mark(false, page, enabled)?;
                            set_marks(&server.runtime, &store, false)?;
                        }
                        Command::Now
                        | Command::Pair(_)
                        | Command::Resolve { .. }
                        | Command::Shutdown => {}
                    }
                    Ok::<_, crate::error::Error>(())
                })();
                if let Err(error) = result {
                    server.runtime.message(error.to_string(), false);
                }
            }
        }
        {
            let mut draft = guard(&server.draft);
            if draft
                .as_ref()
                .is_some_and(|draft| draft.until <= Instant::now())
            {
                *draft = None;
                server.runtime.status(|status| status.pairing_code = None);
            }
        }
        let updated_peers = guard(&server.device).peers()?;
        if peers != updated_peers {
            peers = updated_peers;
            let permissions = guard(&server.device).assistant_peers()?;
            server.runtime.status(|status| {
                status.peers = peers.clone();
                status.assistant_peers = permissions;
            });
            set_marks(&server.runtime, &guard(&server.store), false)?;
        }
        {
            let mut last_seen = guard(&server.last_seen);
            if last_seen.is_some_and(|seen| seen.elapsed() > SYNC_INTERVAL + OFFLINE_RETRY)
                || (last_seen.is_some() && peers.is_empty())
            {
                *last_seen = None;
                server.runtime.message(
                    if peers.is_empty() {
                        "Select the pages to sync, then pair a device."
                    } else {
                        "Waiting for a paired device on the local network…"
                    },
                    false,
                );
            }
        }
        if Instant::now() >= next_pending_update
            && let Ok(store) = server.store.try_lock()
        {
            let ids: Vec<_> = peers.iter().map(|(id, _)| id.as_str()).collect();
            let _ = update_pending(&server.runtime, &store, false, &ids);
            next_pending_update = Instant::now() + Duration::from_secs(1);
        }
        let pairing = guard(&server.draft).is_some();
        if !pairing && peers.is_empty() {
            sockets = None;
        } else if sockets.is_none() {
            match listen() {
                Ok(active) => sockets = Some(active),
                Err(error) => {
                    let message = error.to_string();
                    server.runtime.status(|status| status.message = message);
                    // Keep serving UI commands if another process briefly owns the port.
                }
            }
        }
        let Some((listener, discovery)) = &sockets else {
            continue;
        };
        connected.retain(|session| !session.is_finished());
        if connected.len() < 4
            && let Ok((stream, address)) = listener.accept()
            && incoming_lan(address)
        {
            let server = server.clone();
            connected.push(thread::spawn(move || {
                if let Err(error) = serve(&server, stream) {
                    #[cfg(target_os = "android")]
                    log::debug!("Sync connection ended: {error}");
                    #[cfg(not(target_os = "android"))]
                    let _ = error;
                }
            }));
        }
        let mut request = [0_u8; 128];
        while let Ok((count, address)) = discovery.recv_from(&mut request) {
            if let Ok(message) = std::str::from_utf8(&request[..count])
                && incoming_lan(address)
                && message.strip_prefix(DISCOVERY_HEADER) == Some(hub.as_str())
            {
                let _ = discovery.send_to(
                    format!("{DISCOVERY_REPLY}{}", hub.as_str()).as_bytes(),
                    address,
                );
            }
        }
    }
    server.runtime.running.store(false, Ordering::Release);
    let deadline = Instant::now() + Duration::from_millis(1400);
    while server.assistant.try_lock().is_err() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn listen() -> Result<(TcpListener, UdpSocket)> {
    let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    tcp.set_nonblocking(true)?;
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    udp.set_nonblocking(true)?;
    Ok((tcp, udp))
}

fn serve(server: &Server, stream: TcpStream) -> Result<()> {
    let (mut channel, (peer, pairing)) = Channel::accept(stream, |id| {
        if let Some(draft) = guard(&server.draft).as_ref()
            && draft.until > Instant::now()
            && &draft.credential.id == id
        {
            return Ok((draft.credential.bytes()?, (id.clone(), true)));
        }
        guard(&server.device)
            .secret(id)?
            .map(|key| (key, (id.clone(), false)))
            .ok_or_else(|| invalid("The device is not paired."))
    })?;
    if pairing {
        let Request::Pair { credential, name } = channel.receive()? else {
            return Err(invalid("Invalid pairing request."));
        };
        let mut draft = guard(&server.draft);
        if !draft
            .as_ref()
            .is_some_and(|draft| draft.until > Instant::now() && draft.credential.id == peer)
        {
            return Err(invalid("The pairing code expired."));
        }
        guard(&server.device).add_peer(credential, &name)?;
        *draft = None;
        server.runtime.status(|status| status.pairing_code = None);
        *guard(&server.last_seen) = Some(Instant::now());
        server.runtime.message(format!("{name} paired."), true);
        return channel.send(&Response::Paired);
    }

    let directory = guard(&server.store).directory().to_path_buf();
    let mut authorized_assets = HashMap::<Asset, HashSet<Key>>::new();
    let mut offered = HashMap::new();
    let mut offered_generation = String::new();
    loop {
        let request = channel.receive()?;
        if guard(&server.device).secret(&peer)?.is_none() {
            return Err(invalid("The device was removed."));
        }
        let response = match request {
            Request::Manifest => {
                let mut store = guard(&server.store);
                let mut versions = store.manifest()?;
                let receipts = store.receipts(&peer)?;
                offered_generation = store.manifest_generation().to_owned();
                offered.clear();
                for version in &mut versions {
                    if let Some(revision) = version.revision {
                        if receipts.get(&version.key) == Some(&revision) {
                            version.revision = None;
                        } else {
                            offered.insert(version.key.clone(), revision);
                        }
                    }
                }
                channel.set_read_timeout(Some(Duration::from_secs(120)))?;
                Response::Manifest(versions)
            }
            Request::Confirm(keys) => {
                let receipts = keys.into_iter().filter_map(|key| {
                    let revision = offered.remove(&key)?;
                    Some((key, revision))
                });
                guard(&server.store).confirm(&peer, &offered_generation, receipts)?;
                Response::Confirmed
            }
            Request::Pull(key) => {
                let store = guard(&server.store);
                if store.allowed(&key)? {
                    let snapshot = store.snapshot(&key)?;
                    if let Some(snapshot) = &snapshot {
                        for asset in snapshot.assets() {
                            authorized_assets
                                .entry(asset)
                                .or_default()
                                .insert(key.clone());
                        }
                    }
                    Response::Page(snapshot.map(Box::new))
                } else {
                    Response::Error("This page is outside the sync scope.".into())
                }
            }
            Request::GetAsset(asset) => {
                let location = {
                    let store = guard(&server.store);
                    let mut allowed = false;
                    for key in authorized_assets.get(&asset).into_iter().flatten() {
                        if store.allowed(key)? {
                            allowed = true;
                            break;
                        }
                    }
                    allowed.then(|| store.locate_asset(&asset)).transpose()?
                };
                match location {
                    Some(Some(path)) => {
                        send_asset(&mut channel, &path)?;
                        continue;
                    }
                    Some(None) => Response::Error("A synced attachment is missing.".into()),
                    None => Response::Error("Attachment is outside the sync scope.".into()),
                }
            }
            Request::Push {
                key,
                expected,
                snapshot,
                new_root,
            } => {
                if let Some(snapshot) = &snapshot
                    && snapshot.key()? != key
                {
                    return Err(invalid("Sync page identifier mismatch."));
                }
                let (allowed, current) = {
                    let mut store = guard(&server.store);
                    (store.allowed(&key)?, store.local_version(&key)?)
                };
                if !allowed && (current.is_some() || snapshot.is_none()) {
                    Response::Error("This page is outside the sync scope.".into())
                } else if current != expected {
                    Response::Pushed {
                        digest: current,
                        stale: true,
                    }
                } else {
                    let mut needed = Vec::new();
                    {
                        let store = guard(&server.store);
                        for asset in snapshot
                            .as_ref()
                            .into_iter()
                            .flat_map(|snapshot| snapshot.assets())
                        {
                            if store.locate_asset(&asset)?.is_none() {
                                needed.push(asset);
                            }
                        }
                    }
                    channel.send(&Response::Need(needed.clone()))?;
                    let mut received = Vec::with_capacity(needed.len());
                    for asset in needed {
                        received.push(receive_asset(&mut channel, &directory, &asset)?);
                    }
                    if !received.is_empty() {
                        guard(&server.store).record_assets(&received)?;
                    }
                    if guard(&server.device).secret(&peer)?.is_none() {
                        return Err(invalid("The device was removed."));
                    }
                    match server.runtime.apply(Update {
                        key,
                        expected,
                        snapshot: snapshot.map(|snapshot| *snapshot),
                        host: true,
                        new_root,
                    }) {
                        Ok(result) => {
                            if new_root {
                                set_marks(&server.runtime, &guard(&server.store), false)?;
                            }
                            Response::Pushed {
                                digest: result.digest,
                                stale: result.stale,
                            }
                        }
                        Err(error) => Response::Error(error.to_string()),
                    }
                }
            }
            Request::Done => {
                *guard(&server.last_seen) = Some(Instant::now());
                server.runtime.message("Synced with a paired device.", true);
                break;
            }
            Request::Assistant(request) => {
                if !guard(&server.device).assistant_allowed(&peer)? {
                    Response::Error(
                        "Enable Codex for this phone in the computer's Sync window.".into(),
                    )
                } else if let Err(error) = request.validate() {
                    Response::Error(error.to_string())
                } else if let Ok(_running) = server.assistant.try_lock() {
                    channel.send(&Response::AssistantReady)?;
                    return assistant::host(
                        &mut channel,
                        request,
                        server.runtime.context.clone(),
                        || {
                            Ok(server.runtime.running.load(Ordering::Acquire)
                                && guard(&server.device).assistant_allowed(&peer)?)
                        },
                    );
                } else {
                    Response::Error(
                        "The computer is already running an assistant request from a phone.".into(),
                    )
                }
            }
            Request::Pair { .. } => Response::Error("Create a new pairing code.".into()),
        };
        channel.send(&response)?;
    }
    Ok(())
}

fn set_marks(runtime: &Runtime, store: &SyncStore, mobile: bool) -> Result<()> {
    let marks = store.marks(mobile)?.into_iter().collect();
    runtime.status(|status| status.marks = marks);
    Ok(())
}

fn update_pending(
    runtime: &Runtime,
    store: &SyncStore,
    mobile: bool,
    peers: &[&str],
) -> Result<()> {
    let pending = store.pending(mobile, peers)?;
    if guard(&runtime.status).pending != pending {
        runtime.status(|status| status.pending = pending);
    }
    Ok(())
}

fn mobile_loop(
    mut store: SyncStore,
    device: Device,
    runtime: Runtime,
    commands: mpsc::Receiver<Command>,
) -> Result<()> {
    let mut hub = device.hub()?;
    let mut next = Instant::now();
    let mut next_pending_update = Instant::now();
    #[cfg(target_os = "android")]
    let mut was_active = false;
    set_marks(&runtime, &store, true)?;
    update_mobile_status(&runtime, &store, hub.as_ref())?;
    loop {
        match commands.recv_timeout(Duration::from_millis(250)) {
            Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(command) => {
                let operation = (|| {
                    match command {
                        Command::Pair(code) => {
                            runtime.message("Pairing with the computer…", false);
                            let paired = pair(PairCode::decode(&code)?)?;
                            device.set_hub(&paired)?;
                            hub = Some(paired);
                            update_mobile_status(&runtime, &store, hub.as_ref())?;
                            next = Instant::now();
                        }
                        Command::Now => next = Instant::now(),
                        Command::Mark { page, enabled } => {
                            store.mark(true, page, enabled)?;
                            set_marks(&runtime, &store, true)?;
                            next = Instant::now();
                        }
                        Command::Resolve { page, use_local } => {
                            if let Some(hub) = &hub {
                                store.choose(&hub.id, &page, use_local)?;
                                next = Instant::now();
                            }
                        }
                        Command::Forget(_) => {
                            device.db.execute("DELETE FROM hub WHERE singleton=1", [])?;
                            hub = None;
                            update_mobile_status(&runtime, &store, None)?;
                        }
                        Command::PairCode | Command::AllowAssistant { .. } | Command::Shutdown => {}
                    }
                    Ok::<_, crate::error::Error>(())
                })();
                if let Err(error) = operation {
                    runtime.message(error.to_string(), false);
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            let active = crate::platform::android::is_active();
            if active && !was_active {
                next = Instant::now();
            }
            was_active = active;
            if !active {
                continue;
            }
        }
        if Instant::now() >= next_pending_update {
            let ids = hub.as_ref().map(|hub| [hub.id.as_str()]);
            let _ = update_pending(
                &runtime,
                &store,
                true,
                ids.as_ref().map_or(&[], |ids| &ids[..]),
            );
            next_pending_update = Instant::now() + Duration::from_secs(1);
        }
        if let Some(hub) = &mut hub
            && Instant::now() >= next
        {
            let original = hub.address;
            match sync_with_hub(&runtime, &mut store, hub) {
                Ok((changed, issue)) => {
                    if hub.address != original {
                        device.set_hub(hub)?;
                    }
                    let conflicts = set_conflicts(&runtime, &store, &hub.id)?;
                    runtime.message(
                        if let Some(issue) = issue {
                            issue
                        } else if conflicts > 0 {
                            format!("{conflicts} pages have changes on both devices.")
                        } else if changed > 0 {
                            format!("Synced {changed} pages.")
                        } else {
                            "Up to date.".into()
                        },
                        true,
                    );
                    next = Instant::now() + SYNC_INTERVAL;
                }
                Err(error) => {
                    if hub.address != original {
                        device.set_hub(hub)?;
                    }
                    runtime.message(error.to_string(), false);
                    next = Instant::now() + OFFLINE_RETRY;
                }
            }
        }
    }
    Ok(())
}

fn update_mobile_status(runtime: &Runtime, store: &SyncStore, hub: Option<&Hub>) -> Result<()> {
    let known = match hub {
        Some(hub) => store.known_pages(&hub.id)?.into_iter().collect(),
        None => HashSet::new(),
    };
    runtime.status(|status| {
        status.peers = hub
            .map(|hub| vec![(hub.id.as_str().into(), "Computer".into())])
            .unwrap_or_default();
        status.conflicts.clear();
        status.shared.clear();
        status.known = known;
        status.connected = false;
        status.message = if hub.is_none() {
            "Scan the pairing QR code in Noteon on your computer."
        } else {
            "Looking for your computer…"
        }
        .into();
    });
    if let Some(hub) = hub {
        set_conflicts(runtime, store, &hub.id)?;
    }
    Ok(())
}

fn set_conflicts(runtime: &Runtime, store: &SyncStore, hub: &Key) -> Result<usize> {
    let conflicts = store
        .conflicts(hub)?
        .into_iter()
        .map(|(key, title)| (key.as_str().to_owned(), title))
        .collect::<Vec<_>>();
    let count = conflicts.len();
    runtime.status(|status| status.conflicts = conflicts);
    Ok(count)
}

fn connect_to(
    hub: &Key,
    credential: &Credential,
    mut addresses: Vec<Ipv4Addr>,
) -> Result<(Channel, Ipv4Addr)> {
    let mut seen = HashSet::new();
    let key = credential.bytes()?;
    let mut auth_error = None;
    for discovery in [false, true] {
        if discovery {
            addresses = discover(hub);
        }
        for address in addresses.drain(..).filter(|address| seen.insert(*address)) {
            if let Ok(stream) = TcpStream::connect_timeout(
                &SocketAddr::V4(SocketAddrV4::new(address, PORT)),
                CONNECT_TIMEOUT,
            ) {
                match Channel::connect(stream, &credential.id, &key) {
                    Ok(channel) => return Ok((channel, address)),
                    Err(error) => auth_error = Some(error),
                }
            }
        }
    }
    Err(auth_error.unwrap_or_else(|| {
        invalid("Computer unavailable. Waiting for Noteon on the local network…")
    }))
}

fn pair(code: PairCode) -> Result<Hub> {
    let (mut channel, address) = connect_to(&code.hub, &code.draft, code.addresses)?;
    let credential = Credential::new()?;
    #[cfg(target_os = "android")]
    let name = crate::platform::android::device_name().unwrap_or_else(|| "Android".into());
    #[cfg(not(target_os = "android"))]
    let name = "Noteon mobile".into();
    channel.send(&Request::Pair {
        credential: credential.clone(),
        name,
    })?;
    match channel.receive()? {
        Response::Paired => Ok(Hub {
            id: code.hub,
            credential,
            address,
        }),
        Response::Error(message) => Err(invalid(message)),
        _ => Err(invalid("Unexpected pairing response.")),
    }
}

fn sync_with_hub(
    runtime: &Runtime,
    store: &mut SyncStore,
    hub: &mut Hub,
) -> Result<(usize, Option<String>)> {
    let (channel, address) = connect_to(&hub.id, &hub.credential, vec![hub.address])?;
    hub.address = address;
    runtime.message("Syncing…", true);
    sync_session(runtime, store, &hub.id, channel)
}

fn sync_session(
    runtime: &Runtime,
    store: &mut SyncStore,
    hub: &Key,
    mut channel: Channel,
) -> Result<(usize, Option<String>)> {
    channel.send(&Request::Manifest)?;
    channel.set_read_timeout(Some(Duration::from_secs(120)))?;
    let manifest = channel.receive()?;
    channel.reset_read_timeout()?;
    let Response::Manifest(versions) = manifest else {
        return Err(invalid("Unexpected sync manifest."));
    };
    let versions = order_versions(versions);
    let mut changed = 0;
    let mut issue = None;
    let mut confirmed = Vec::new();
    for remote in &versions {
        #[cfg(target_os = "android")]
        if !crate::platform::android::is_active() {
            return Err(invalid("Sync paused."));
        }
        let local = store.local_version(&remote.key)?;
        if local == remote.digest {
            if remote.revision.is_some() {
                confirmed.push(remote.key.clone());
            }
            if store
                .baseline(hub, &remote.key)?
                .as_ref()
                .is_none_or(|(old_local, old_remote)| {
                    old_local != &local || old_remote != &remote.digest
                })
                || local.is_some() && store.needs_receipt(hub, &remote.key)?
            {
                store.remember(hub, &remote.key, local.as_deref(), remote.digest.as_deref())?;
            }
            continue;
        }
        let (base_local, base_remote) = store.baseline(hub, &remote.key)?.unwrap_or_default();
        let use_local = match (local != base_local, remote.digest != base_remote) {
            (true, true) => {
                let title = if remote.digest.is_none() {
                    store
                        .snapshot(&remote.key)?
                        .map_or_else(|| remote.title.clone(), |page| page.title().to_owned())
                } else {
                    remote.title.clone()
                };
                let Some(choice) = store.conflict(
                    hub,
                    &remote.key,
                    &title,
                    local.as_deref(),
                    remote.digest.as_deref(),
                )?
                else {
                    continue;
                };
                choice
            }
            (true, false) => true,
            (false, true) => false,
            (false, false) => continue,
        };
        let resolution = if use_local {
            let snapshot = store.snapshot(&remote.key)?;
            if snapshot.as_ref().map(Snapshot::digest).transpose()? != local {
                continue;
            }
            push(
                &mut channel,
                store,
                &remote.key,
                remote.digest.clone(),
                snapshot,
                false,
            )?
        } else {
            pull(&mut channel, store, runtime, remote, local.clone())?
        };
        match resolution {
            Transfer::Applied(digest) => {
                let (local, remote_digest) = if use_local {
                    (local.as_deref(), digest.as_deref())
                } else {
                    (digest.as_deref(), remote.digest.as_deref())
                };
                store.remember(hub, &remote.key, local, remote_digest)?;
                if !use_local && remote.revision.is_some() {
                    confirmed.push(remote.key.clone());
                }
                changed += 1;
            }
            Transfer::Stale => {}
            Transfer::Rejected(message) => issue = Some(message),
        }
    }

    let manual_roots = store.local_roots(hub)?.into_iter().collect::<HashSet<_>>();
    let mut parents: Vec<_> = versions
        .iter()
        .filter(|version| version.digest.is_some())
        .map(|version| version.key.clone())
        .collect();
    let mut candidates_parents = parents.clone();
    candidates_parents.extend(manual_roots.iter().cloned());
    let keys = store.children_to_share(&candidates_parents, hub)?;
    let mut candidates = Vec::new();
    for key in keys {
        if let Some(snapshot) = store.snapshot(&key)? {
            candidates.push(Version {
                key,
                parent: snapshot.parent(),
                digest: Some(snapshot.digest()?),
                title: snapshot.title().to_owned(),
                revision: None,
            });
        }
    }
    for candidate in order_versions(candidates) {
        let Some(snapshot) = store.snapshot(&candidate.key)? else {
            continue;
        };
        let local = snapshot.digest()?;
        match push(
            &mut channel,
            store,
            &candidate.key,
            None,
            Some(snapshot),
            manual_roots.contains(&candidate.key),
        )? {
            Transfer::Applied(digest) => {
                store.remember(hub, &candidate.key, Some(&local), digest.as_deref())?;
                if manual_roots.contains(&candidate.key) {
                    store.clear_phone_mark(&candidate.key)?;
                }
                parents.push(candidate.key);
                changed += 1;
            }
            Transfer::Stale => {}
            Transfer::Rejected(message) => issue = Some(message),
        }
    }
    if !confirmed.is_empty() {
        channel.send(&Request::Confirm(confirmed))?;
        if !matches!(channel.receive::<Response>()?, Response::Confirmed) {
            return Err(invalid("Could not verify sync confirmation."));
        }
    }
    channel.send(&Request::Done)?;
    store.remember_mobile_scope(hub, &parents)?;
    let shared = store.local_pages(&parents)?.into_iter().collect();
    let known = store.known_pages(hub)?.into_iter().collect();
    let marks = store.marks(true)?.into_iter().collect();
    runtime.status(|status| {
        status.shared = shared;
        status.known = known;
        status.marks = marks;
    });
    Ok((changed, issue))
}

fn order_versions(versions: Vec<Version>) -> Vec<Version> {
    fn emit(key: &Key, remaining: &mut HashMap<Key, Version>, output: &mut Vec<Version>) {
        // Move the chain into a stack to avoid a recursion limit for nested pages.
        let mut chain = Vec::new();
        let mut next = Some(key.clone());
        while let Some(key) = next {
            let Some(version) = remaining.remove(&key) else {
                break;
            };
            next = version.parent.clone();
            chain.push(version);
        }
        output.extend(chain.into_iter().rev());
    }
    let keys = versions
        .iter()
        .map(|version| version.key.clone())
        .collect::<Vec<_>>();
    let mut remaining = versions
        .into_iter()
        .map(|version| (version.key.clone(), version))
        .collect::<HashMap<_, _>>();
    let mut output = Vec::with_capacity(keys.len());
    for key in keys {
        emit(&key, &mut remaining, &mut output);
    }
    output
}

enum Transfer {
    Applied(Option<String>),
    Stale,
    Rejected(String),
}

fn push(
    channel: &mut Channel,
    store: &SyncStore,
    key: &Key,
    expected: Option<String>,
    snapshot: Option<Snapshot>,
    new_root: bool,
) -> Result<Transfer> {
    let allowed_assets = snapshot
        .as_ref()
        .map_or_else(Default::default, Snapshot::assets);
    channel.send(&Request::Push {
        key: key.clone(),
        expected,
        snapshot: snapshot.map(Box::new),
        new_root,
    })?;
    let response = match channel.receive()? {
        Response::Need(assets) => {
            if !assets.iter().all(|asset| allowed_assets.contains(asset)) {
                return Err(invalid("Unexpected attachment request."));
            }
            for asset in assets {
                let path = store
                    .locate_asset(&asset)?
                    .ok_or_else(|| invalid("A synced attachment is missing."))?;
                send_asset(channel, &path)?;
            }
            channel.receive()?
        }
        other => other,
    };
    match response {
        Response::Pushed { stale: true, .. } => Ok(Transfer::Stale),
        Response::Pushed { digest, .. } => Ok(Transfer::Applied(digest)),
        Response::Error(message) => Ok(Transfer::Rejected(message)),
        _ => Err(invalid("Unexpected upload response.")),
    }
}

fn pull(
    channel: &mut Channel,
    store: &SyncStore,
    runtime: &Runtime,
    remote: &Version,
    local: Option<String>,
) -> Result<Transfer> {
    channel.send(&Request::Pull(remote.key.clone()))?;
    let snapshot = match channel.receive()? {
        Response::Page(snapshot) => snapshot.map(|page| *page),
        Response::Error(message) => return Ok(Transfer::Rejected(message)),
        _ => return Err(invalid("Unexpected download response.")),
    };
    if snapshot.as_ref().map(Snapshot::digest).transpose()? != remote.digest {
        return Ok(Transfer::Stale);
    }
    let mut received = Vec::new();
    for asset in snapshot.as_ref().into_iter().flat_map(Snapshot::assets) {
        if store.locate_asset(&asset)?.is_none() {
            channel.send(&Request::GetAsset(asset.clone()))?;
            received.push(receive_asset(channel, store.directory(), &asset)?);
        }
    }
    store.record_assets(&received)?;
    Ok(
        match runtime.apply(Update {
            key: remote.key.clone(),
            expected: local,
            snapshot,
            host: false,
            new_root: false,
        }) {
            Ok(applied) if applied.stale => Transfer::Stale,
            Ok(applied) => Transfer::Applied(applied.digest),
            Err(error) => Transfer::Rejected(error.to_string()),
        },
    )
}

fn send_asset(channel: &mut Channel, path: &Path) -> Result<()> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    if length > MAX_ASSET_BYTES {
        return Err(invalid("This attachment exceeds the sync size limit."));
    }
    channel.send(&Response::Asset(length))?;
    channel.send_file(file, length)
}

fn receive_asset(channel: &mut Channel, directory: &Path, asset: &Asset) -> Result<AssetRecord> {
    match channel.receive()? {
        Response::Asset(length) => asset.store(directory, channel.file_reader(length), length),
        Response::Error(message) => Err(invalid(message)),
        _ => Err(invalid("Unexpected attachment response.")),
    }
}

fn usable(address: Ipv4Addr) -> bool {
    !address.is_unspecified()
        && !address.is_loopback()
        && !address.is_multicast()
        && !address.is_broadcast()
}

fn local_addresses() -> Vec<Ipv4Addr> {
    let mut interfaces = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(address) if usable(address) => Some(address),
            _ => None,
        })
        .collect::<Vec<_>>();
    interfaces.sort_by_key(|address| (!address.is_private(), address.is_link_local(), *address));
    interfaces.dedup();
    interfaces.truncate(8);
    interfaces
}

fn incoming_lan(address: SocketAddr) -> bool {
    let SocketAddr::V4(address) = address else {
        return false;
    };
    if address.ip().is_loopback() {
        return true;
    }
    let ip = u32::from(*address.ip());
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .any(|interface| {
            if let if_addrs::IfAddr::V4(local) = interface.addr {
                let mask = u32::from(local.netmask);
                usable(local.ip) && ip & mask == u32::from(local.ip) & mask
            } else {
                false
            }
        })
}

fn discover(hub: &Key) -> Vec<Ipv4Addr> {
    let operation = || -> io::Result<Vec<Ipv4Addr>> {
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        udp.set_broadcast(true)?;
        udp.set_read_timeout(Some(Duration::from_millis(450)))?;
        let query = format!("{DISCOVERY_HEADER}{}", hub.as_str());
        let answer = format!("{DISCOVERY_REPLY}{}", hub.as_str());
        let mut targets = HashSet::from([Ipv4Addr::BROADCAST]);
        for interface in if_addrs::get_if_addrs().unwrap_or_default() {
            if let if_addrs::IfAddr::V4(local) = interface.addr
                && let Some(broadcast) = local.broadcast
            {
                targets.insert(broadcast);
            }
        }
        for target in targets {
            let _ = udp.send_to(query.as_bytes(), (target, PORT));
        }
        let mut result = Vec::new();
        let mut bytes = [0_u8; 128];
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            let Ok((length, SocketAddr::V4(peer))) = udp.recv_from(&mut bytes) else {
                break;
            };
            if &bytes[..length] == answer.as_bytes() && usable(*peer.ip()) {
                result.push(*peer.ip());
            }
        }
        Ok(result)
    };
    operation().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::{DatabaseView, PageEdit, SaveBatch};
    use crate::storage::Repository;

    fn runtime(path: PathBuf) -> Runtime {
        let (jobs, queue) = mpsc::channel::<ApplyJob>();
        thread::spawn(move || {
            let mut repository = Repository::open(&path).unwrap();
            for job in queue {
                let result = repository.apply_sync(path.parent().unwrap(), job.update);
                let _ = job.reply.send(result);
            }
        });
        Runtime {
            jobs,
            status: Arc::new(Mutex::new(Status::default())),
            context: egui::Context::default(),
            running: Arc::new(AtomicBool::new(true)),
        }
    }

    fn rename(repository: &mut Repository, page: PageId, title: &str) {
        let mut edit = PageEdit::from(&repository.page(page).unwrap());
        edit.title = title.into();
        repository
            .save(&SaveBatch {
                pages: vec![edit],
                blocks: Vec::new(),
            })
            .unwrap();
    }

    fn page(repository: &Repository, title: &str) -> PageId {
        repository
            .list_pages()
            .unwrap()
            .into_iter()
            .find(|page| page.title == title)
            .unwrap()
            .id
    }

    fn collect_files(directory: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        if !directory.is_dir() {
            return files;
        }
        let mut stack = vec![directory.to_path_buf()];
        while let Some(current) = stack.pop() {
            for entry in std::fs::read_dir(&current).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    files.push(path);
                }
            }
        }
        files
    }

    #[test]
    fn encrypted_sync_preserves_scope_attachments_database_and_conflicting_edits() {
        let root = tempfile::tempdir().unwrap();
        let host_dir = root.path().join("computer");
        let mobile_dir = root.path().join("phone");
        let host = host_dir.join("workspace.sqlite");
        let mobile = mobile_dir.join("workspace.sqlite");
        let mut computer = Repository::open(&host).unwrap();
        let mut phone = Repository::open(&mobile).unwrap();
        let folder = computer.create_page(None, "Shared").unwrap();
        let child = computer.create_page(Some(folder), "Child").unwrap();
        let secret = computer.create_page(None, "Private").unwrap();
        let database = computer.create_database(Some(folder)).unwrap();
        rename(&mut computer, database, "Inventory");
        let record = computer.create_database_record(database).unwrap();
        rename(&mut computer, record, "Item");
        computer
            .add_database_property(database, "Quantity", "number", &[])
            .unwrap();
        let property = computer
            .database(database)
            .unwrap()
            .properties
            .into_iter()
            .find(|property| property.name == "Quantity")
            .unwrap();
        computer
            .set_database_property(record, property.id, "42")
            .unwrap();
        computer
            .set_database_view(database, DatabaseView::Board)
            .unwrap();
        let attachment = host_dir.join("receipt.txt");
        std::fs::write(&attachment, vec![5; 180_000]).unwrap();
        let block = computer.blocks(child, 0, 1).unwrap()[0].id;
        computer
            .attach_file(child, block, &attachment, &host_dir)
            .unwrap();
        let local_only = phone.create_page(None, "Local only").unwrap();
        assert_eq!(
            folder, local_only,
            "different workspaces start with overlapping numeric IDs"
        );

        let mut host_store = SyncStore::open(&host).unwrap();
        host_store.mark(false, folder, true).unwrap();
        let device = Device::open(&host_dir).unwrap();
        let host_key = device.id.clone();
        let draft = Credential::new().unwrap();
        let server = Arc::new(Server {
            store: Mutex::new(host_store),
            device: Mutex::new(device),
            draft: Mutex::new(Some(Draft {
                credential: draft.clone(),
                until: Instant::now() + PAIR_LIFETIME,
            })),
            last_seen: Mutex::new(None),
            runtime: runtime(host.clone()),
            assistant: Mutex::new(()),
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, terminated) = mpsc::channel();
        listener.set_nonblocking(true).unwrap();
        let listener_thread = thread::spawn(move || {
            while terminated.try_recv().is_err() {
                match listener.accept() {
                    Ok((stream, _)) => serve(&server, stream).unwrap(),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(3))
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });

        let portable = PairCode::decode(
            &PairCode {
                hub: host_key.clone(),
                draft: draft.clone(),
                addresses: vec![Ipv4Addr::new(192, 168, 0, 10)],
            }
            .encode(),
        )
        .unwrap();
        assert_eq!(portable.hub, host_key);
        let mut channel = Channel::connect(
            TcpStream::connect(address).unwrap(),
            &draft.id,
            &draft.bytes().unwrap(),
        )
        .unwrap();
        let credential = Credential::new().unwrap();
        channel
            .send(&Request::Pair {
                credential: credential.clone(),
                name: "Phone".into(),
            })
            .unwrap();
        assert!(matches!(
            channel.receive::<Response>().unwrap(),
            Response::Paired
        ));
        drop(channel);

        let phone_runtime = runtime(mobile.clone());
        let mut phone_store = SyncStore::open(&mobile).unwrap();
        let synchronize = |store: &mut SyncStore| {
            let channel = Channel::connect(
                TcpStream::connect(address).unwrap(),
                &credential.id,
                &credential.bytes().unwrap(),
            )
            .unwrap();
            sync_session(&phone_runtime, store, &host_key, channel).unwrap()
        };
        assert_eq!(synchronize(&mut phone_store), (4, None));
        assert_eq!(synchronize(&mut phone_store), (0, None));
        let host_view = SyncStore::open(&host).unwrap();
        assert!(
            host_view
                .pending(false, &[credential.id.as_str()])
                .unwrap()
                .is_empty()
        );
        assert!(
            phone_store
                .pending(true, &[host_key.as_str()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(phone.page(local_only).unwrap().title, "Local only");
        assert!(
            phone
                .list_pages()
                .unwrap()
                .iter()
                .all(|page| page.title != "Private")
        );
        let phone_folder = page(&phone, "Shared");
        let phone_child = page(&phone, "Child");
        assert_ne!(folder, phone_folder);
        assert_eq!(
            phone.page(phone_child).unwrap().parent_id,
            Some(phone_folder)
        );
        let content = phone.blocks(phone_child, 0, 1).unwrap().remove(0).content;
        let (_, copied) = content.rsplit_once(" — ").unwrap();
        assert_eq!(std::fs::read(copied).unwrap(), vec![5; 180_000]);
        assert!(!host_dir.join("attachments").join(".noteon-sync").exists());
        assert!(!mobile_dir.join("attachments").join(".noteon-sync").exists());
        assert_eq!(collect_files(&host_dir.join("attachments")).len(), 1);
        assert_eq!(collect_files(&mobile_dir.join("attachments")).len(), 1);
        let original_computer_content = computer.blocks(child, 0, 1).unwrap().remove(0).content;
        let database_data = phone.database(page(&phone, "Inventory")).unwrap();
        assert_eq!(database_data.view, DatabaseView::Board);
        let quantity = database_data
            .properties
            .iter()
            .find(|property| property.name == "Quantity")
            .unwrap();
        assert_eq!(
            database_data.rows[0].values.get(&quantity.id).unwrap(),
            "42"
        );

        computer
            .rename_database_record(record, "Renamed on the computer")
            .unwrap();
        assert_eq!(
            host_view.pending(false, &[credential.id.as_str()]).unwrap(),
            HashSet::from([record])
        );
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(
            phone.database(page(&phone, "Inventory")).unwrap().rows[0]
                .page
                .title,
            "Renamed on the computer"
        );
        assert_eq!(synchronize(&mut phone_store), (0, None));
        assert!(
            host_view
                .pending(false, &[credential.id.as_str()])
                .unwrap()
                .is_empty()
        );

        rename(&mut phone, phone_child, "Edited on phone");
        rename(&mut computer, secret, "Edited privately");
        assert_eq!(synchronize(&mut phone_store), (2, None)); // Child and the parent link label.
        assert_eq!(computer.page(child).unwrap().title, "Edited on phone");
        assert_eq!(
            computer.blocks(child, 0, 1).unwrap().remove(0).content,
            original_computer_content
        );
        assert!(!host_dir.join("attachments").join(".noteon-sync").exists());
        assert_eq!(collect_files(&host_dir.join("attachments")).len(), 1);
        assert_eq!(synchronize(&mut phone_store), (0, None));

        rename(&mut phone, phone_child, "Phone version");
        rename(&mut computer, child, "Computer version");
        assert_eq!(synchronize(&mut phone_store), (0, None));
        assert_eq!(phone.page(phone_child).unwrap().title, "Phone version");
        assert_eq!(computer.page(child).unwrap().title, "Computer version");
        assert!(
            host_view
                .pending(false, &[credential.id.as_str()])
                .unwrap()
                .contains(&child)
        );
        let conflicts = phone_store.conflicts(&host_key).unwrap();
        assert_eq!(conflicts.len(), 2);
        for (key, _) in conflicts {
            phone_store.choose(&host_key, &key, false).unwrap();
        }
        assert_eq!(synchronize(&mut phone_store), (2, None));
        assert_eq!(phone.page(phone_child).unwrap().title, "Computer version");

        let new_child = phone.create_page(Some(phone_folder), "On phone").unwrap();
        assert_eq!(synchronize(&mut phone_store), (2, None));
        assert_eq!(
            computer
                .page(page(&computer, "On phone"))
                .unwrap()
                .parent_id,
            Some(folder)
        );
        assert_eq!(phone.page(new_child).unwrap().parent_id, Some(phone_folder));

        let cover_source = host_dir.join("cover.png");
        std::fs::write(&cover_source, b"cover-bytes").unwrap();
        let cover_path = computer
            .import_cover_image(record, &cover_source, &host_dir)
            .unwrap();
        let mut record_edit = PageEdit::from(&computer.page(record).unwrap());
        record_edit.cover_image = Some(cover_path);
        computer
            .save(&SaveBatch {
                pages: vec![record_edit],
                blocks: Vec::new(),
            })
            .unwrap();
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(synchronize(&mut phone_store), (0, None));
        assert!(
            host_view
                .pending(false, &[credential.id.as_str()])
                .unwrap()
                .is_empty()
        );
        assert!(
            phone_store
                .pending(true, &[host_key.as_str()])
                .unwrap()
                .is_empty()
        );
        let phone_db_id = page(&phone, "Inventory");
        let phone_record_id = phone.database(phone_db_id).unwrap().rows[0].page.id;
        let phone_cover = phone.page(phone_record_id).unwrap().cover_image.unwrap();
        let expected_record_dir = phone
            .attachment_directory(phone_record_id, &mobile_dir)
            .unwrap();
        assert!(Path::new(&phone_cover).starts_with(&expected_record_dir));
        assert_eq!(std::fs::read(&phone_cover).unwrap(), b"cover-bytes");
        assert!(!host_dir.join("attachments").join(".noteon-sync").exists());
        assert!(!mobile_dir.join("attachments").join(".noteon-sync").exists());
        assert_eq!(collect_files(&host_dir.join("attachments")).len(), 2);
        assert_eq!(collect_files(&mobile_dir.join("attachments")).len(), 2);

        computer.trash_page(child).unwrap();
        assert!(synchronize(&mut phone_store).0 > 0);
        assert!(phone.page(phone_child).unwrap().trashed_by.is_some());
        computer.empty_trash().unwrap();
        assert!(synchronize(&mut phone_store).0 > 0);
        assert!(phone.page(phone_child).is_err());

        stop.send(()).unwrap();
        listener_thread.join().unwrap();
    }
}
