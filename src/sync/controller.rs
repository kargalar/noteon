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
#[cfg(not(target_os = "android"))]
use crate::storage::Repository;
use crate::storage::sync_data::{Applied, Snapshot, SnapshotPatch, SyncStore, Update, Version};

use super::assets::{Asset, AssetRecord, MAX_ASSET_BYTES};
use super::assistant::{self, AssistantRequest};
use super::wire::Channel;
use super::{Key, invalid, random};

const PORT: u16 = 42739;
const SYNC_INTERVAL: Duration = Duration::from_secs(15);
const OFFLINE_RETRY: Duration = Duration::from_secs(3);
const PAIR_LIFETIME: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(900);
const BLOCK_DIFF_THRESHOLD: usize = 16;
const PULL_BATCH_LIMIT: usize = 32;
const LOCAL_EDIT_SYNC_DELAY: Duration = Duration::from_millis(400);
const PAIR_HEADER: &str = "noteon-pair-v1:";
const DISCOVERY_HEADER: &str = "noteon-find-v1:";
const DISCOVERY_REPLY: &str = "noteon-here-v1:";
#[cfg(target_os = "android")]
static MOBILE_SESSION: Mutex<()> = Mutex::new(());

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
    LocalChange,
    Mark { page: PageId, enabled: bool },
    Forget(Key),
    AllowAssistant { peer: Key, enabled: bool },
    Shutdown,
}

pub struct ApplyJob {
    pub(crate) updates: Vec<Update>,
    pub(crate) reply: mpsc::SyncSender<Result<Vec<Applied>>>,
    pub(crate) expires: Instant,
    #[cfg(target_os = "android")]
    pub(crate) background_token: Option<i64>,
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
            context: Some(context),
            running: running.clone(),
            background: None,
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

    #[cfg(windows)]
    pub fn has_background_peer(workspace: &Path) -> Result<bool> {
        let directory = workspace
            .parent()
            .ok_or(crate::error::Error::DataDirectory)?;
        if !directory.join("sync-device.sqlite").is_file() {
            return Ok(false);
        }
        Ok(!Device::open(directory)?.peers()?.is_empty())
    }

    #[cfg(windows)]
    pub fn start_background_host(workspace: PathBuf) -> Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let (jobs, unused) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let running = Arc::new(AtomicBool::new(true));
        let runtime = Runtime {
            jobs,
            status: status.clone(),
            context: None,
            running: running.clone(),
            background: Some((workspace.clone(), 0)),
        };
        let thread = thread::Builder::new()
            .name("noteon-lan-background".into())
            .spawn(move || {
                if let Err(error) = start(&workspace, runtime.clone(), receiver, Role::Computer) {
                    runtime.message(error.to_string(), false);
                }
            })?;
        Ok(Self {
            commands,
            jobs: unused,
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
    pub fn notify_local_change(&self) {
        let _ = self.commands.send(Command::LocalChange);
    }

    pub fn mark(&self, page: PageId, enabled: bool) {
        let _ = self.commands.send(Command::Mark { page, enabled });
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
                image_sizes: request.images.iter().map(Vec::len).collect(),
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
            let message = if request.images.is_empty() {
                Request::Assistant(request_data)
            } else {
                Request::AssistantWithImages(request_data)
            };
            channel.send(&message)?;
            let response = channel.receive().map_err(|error| {
                if request.images.is_empty() {
                    error
                } else {
                    invalid(format!(
                        "Could not start a session with images. Check that Noteon is up to date on the paired computer. {error}"
                    ))
                }
            })?;
            match response {
                Response::AssistantReady => {
                    for bytes in request.images {
                        if cancel.load(Ordering::Acquire) {
                            channel.finish_sending()?;
                            channel.wait_for_peer_close();
                            return Ok(());
                        }
                        channel.send_file(bytes.as_slice(), bytes.len() as u64)?;
                    }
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
    context: Option<egui::Context>,
    running: Arc<AtomicBool>,
    background: Option<(PathBuf, i64)>,
}

impl Runtime {
    fn request_repaint(&self) {
        if let Some(context) = &self.context {
            context.request_repaint();
        }
    }

    fn can_sync(&self) -> bool {
        if !self.running.load(Ordering::Acquire) {
            return false;
        }
        #[cfg(target_os = "android")]
        return match &self.background {
            Some((_, token)) => crate::platform::android::background_sync_allowed(*token),
            None => crate::platform::android::is_active(),
        };
        #[cfg(not(target_os = "android"))]
        true
    }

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
        self.request_repaint();
    }

    fn message(&self, message: impl Into<String>, connected: bool) {
        let message = message.into();
        {
            let mut status = self
                .status
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if status.message == message && status.connected == connected {
                return;
            }
            status.message = message;
            status.connected = connected;
        }
        #[cfg(target_os = "android")]
        if !crate::platform::android::is_active() {
            return;
        }
        self.request_repaint();
    }

    fn apply(&self, update: Update) -> Result<Applied> {
        self.apply_batch(vec![update])?
            .into_iter()
            .next()
            .ok_or_else(|| invalid("Missing sync apply result."))
    }

    fn apply_batch(&self, updates: Vec<Update>) -> Result<Vec<Applied>> {
        if let Some((path, _token)) = &self.background {
            if !self.can_sync() {
                return Err(invalid("Sync paused."));
            }
            #[cfg(target_os = "android")]
            return crate::platform::android::background_apply(path, updates, *_token);
            #[cfg(not(target_os = "android"))]
            return Repository::open_fast(path)?
                .apply_sync_batch(path.parent().unwrap_or(Path::new(".")), updates)
                .map(|batch| batch.results);
        }
        let (reply, receiver) = mpsc::sync_channel(1);
        let timeout = Duration::from_secs(15);
        self.jobs
            .send(ApplyJob {
                updates,
                reply,
                expires: Instant::now() + timeout,
                #[cfg(target_os = "android")]
                background_token: None,
            })
            .map_err(|_| invalid("The workspace closed."))?;
        #[cfg(target_os = "android")]
        let should_repaint = crate::platform::android::is_active();
        #[cfg(not(target_os = "android"))]
        let should_repaint = true;
        if should_repaint {
            self.request_repaint();
        }
        receiver
            .recv_timeout(timeout)
            .map_err(|_| invalid("The workspace is busy. Sync will retry."))?
    }
}

#[cfg(target_os = "android")]
pub(crate) fn run_background_mobile(workspace: &Path, token: i64) -> Result<()> {
    let Ok(_session) = MOBILE_SESSION.try_lock() else {
        return Ok(());
    };
    if !crate::platform::android::background_sync_allowed(token) || !workspace.is_file() {
        return Ok(());
    }
    let device = Device::open(
        workspace
            .parent()
            .ok_or(crate::error::Error::DataDirectory)?,
    )?;
    let Some(mut hub) = device.hub()? else {
        return Ok(());
    };
    let mut store = SyncStore::open(workspace)?;
    let (jobs, _unused) = mpsc::channel();
    let runtime = Runtime {
        jobs,
        status: Arc::new(Mutex::new(Status::default())),
        context: None,
        running: Arc::new(AtomicBool::new(true)),
        background: Some((workspace.to_path_buf(), token)),
    };
    let original = hub.address;
    sync_with_hub(&runtime, &mut store, &mut hub)?;
    if hub.address != original && runtime.can_sync() {
        device.set_hub(&hub)?;
    }
    Ok(())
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
    SyncDelta {
        state_hash: Option<String>,
        scope_hash: Option<String>,
    },
    Pull(Key),
    PullPatch {
        key: Key,
        known_blocks: Vec<(Key, u64)>,
    },
    BlockFingerprints(Key),
    GetAsset(Asset),
    Push {
        key: Key,
        expected: Option<String>,
        snapshot: Option<Box<Snapshot>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_at: Option<i64>,
        new_root: bool,
    },
    PushPatch {
        key: Key,
        expected: Option<String>,
        patch: Box<SnapshotPatch>,
        target_digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_at: Option<i64>,
        new_root: bool,
    },
    Done,
    Finish,
    Confirm(Vec<Key>),
    Assistant(AssistantRequest),
    AssistantWithImages(AssistantRequest),
}

#[derive(Serialize, Deserialize)]
enum Response {
    Paired,
    Manifest(Vec<Version>),
    SyncDelta {
        state_hash: String,
        scope_hash: String,
        versions: Vec<Version>,
        scope_keys: Option<Vec<Key>>,
        #[serde(default)]
        page_comments: bool,
    },
    Page(Option<Box<Snapshot>>),
    PagePatch(Option<Box<SnapshotPatch>>),
    BlockFingerprints(Vec<(Key, u64)>),
    Asset(u64),
    Need(Vec<Asset>),
    Pushed {
        digest: Option<String>,
        stale: bool,
    },
    Error(String),
    AssistantReady,
    Confirmed,
    Finished(Option<(String, String)>),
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
    let mut last_pending_stamp: Option<(i64, u64, Vec<String>)> = None;
    let mut peers = guard(&server.device).peers()?;
    let foreground = server.runtime.background.is_none();
    let wait = if foreground { 120 } else { 350 };
    let permissions = guard(&server.device).assistant_peers()?;
    server.runtime.status(|status| {
        status.peers = peers.clone();
        status.assistant_peers = permissions;
        status.message = "Select the pages to sync, then pair a device.".into();
    });
    if foreground {
        set_marks(&server.runtime, &guard(&server.store), false)?;
    }

    loop {
        match commands.recv_timeout(Duration::from_millis(wait)) {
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
                            let remaining = guard(&server.device).peers()?;
                            let remaining_ids: Vec<_> =
                                remaining.iter().map(|(id, _)| id.as_str()).collect();
                            let mut store = guard(&server.store);
                            store.forget_peer(&peer)?;
                            store.prune_tombstones(&remaining_ids)?;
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
                            next_pending_update = Instant::now();
                        }
                        Command::LocalChange => {
                            next_pending_update = Instant::now();
                        }
                        Command::Now | Command::Pair(_) | Command::Shutdown => {}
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
        if foreground {
            let updated_peers = guard(&server.device).peers()?;
            if peers != updated_peers {
                peers = updated_peers;
                let permissions = guard(&server.device).assistant_peers()?;
                server.runtime.status(|status| {
                    status.peers = peers.clone();
                    status.assistant_peers = permissions;
                });
                set_marks(&server.runtime, &guard(&server.store), false)?;
                next_pending_update = Instant::now();
            }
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
        if foreground
            && Instant::now() >= next_pending_update
            && let Ok(store) = server.store.try_lock()
        {
            let ids: Vec<_> = peers.iter().map(|(id, _)| id.as_str()).collect();
            if let Ok((data_version, write_seq)) = store.change_stamp() {
                let changed_stamp =
                    last_pending_stamp
                        .as_ref()
                        .is_none_or(|(old_dv, old_ws, old_peers)| {
                            *old_dv != data_version
                                || *old_ws != write_seq
                                || old_peers.len() != ids.len()
                                || old_peers.iter().zip(&ids).any(|(a, b)| a != b)
                        });
                if changed_stamp && update_pending(&server.runtime, &store, false, &ids).is_ok() {
                    last_pending_stamp = Some((
                        data_version,
                        write_seq,
                        ids.iter().map(|id| (*id).to_owned()).collect(),
                    ));
                }
            }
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
    let mut session_mutated = false;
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
            Request::SyncDelta {
                state_hash,
                scope_hash,
            } => {
                let mut store = guard(&server.store);
                let delta =
                    store.sync_delta(&peer, state_hash.as_deref(), scope_hash.as_deref())?;
                offered_generation = delta.generation;
                offered = delta.offered;
                channel.set_read_timeout(Some(Duration::from_secs(120)))?;
                Response::SyncDelta {
                    state_hash: delta.state_hash,
                    scope_hash: delta.scope_hash,
                    versions: delta.versions,
                    scope_keys: delta.scope_keys,
                    page_comments: true,
                }
            }
            Request::Confirm(keys) => {
                let receipts = keys.into_iter().filter_map(|key| {
                    let revision = offered.remove(&key)?;
                    Some((key, revision))
                });
                let peer_list = guard(&server.device).peers()?;
                let peer_ids: Vec<_> = peer_list.iter().map(|(id, _)| id.as_str()).collect();
                let mut store = guard(&server.store);
                store.confirm(&peer, &offered_generation, receipts)?;
                if store.prune_tombstones(&peer_ids)? > 0 {
                    session_mutated = true;
                }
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
            Request::PullPatch { key, known_blocks } => {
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
                    let known: HashMap<_, _> = known_blocks.into_iter().collect();
                    let patch = snapshot
                        .map(|snapshot| snapshot.to_patch(&known))
                        .transpose()?;
                    Response::PagePatch(patch.map(Box::new))
                } else {
                    Response::Error("This page is outside the sync scope.".into())
                }
            }
            Request::BlockFingerprints(key) => {
                let store = guard(&server.store);
                if store.allowed(&key)? {
                    let fingerprints = store
                        .snapshot(&key)?
                        .map(|snapshot| snapshot.block_fingerprints())
                        .transpose()?
                        .unwrap_or_default();
                    Response::BlockFingerprints(fingerprints)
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
                modified_at,
                new_root,
            } => {
                if let Some(snapshot) = &snapshot
                    && snapshot.key()? != key
                {
                    return Err(invalid("Sync page identifier mismatch."));
                }
                handle_push(
                    server,
                    &mut channel,
                    &directory,
                    &peer,
                    PushArgs {
                        key,
                        expected,
                        payload: PushPayload::Full(snapshot.map(|s| *s)),
                        modified_at,
                        new_root,
                    },
                    &mut session_mutated,
                )?
            }
            Request::PushPatch {
                key,
                expected,
                patch,
                target_digest,
                modified_at,
                new_root,
            } => handle_push(
                server,
                &mut channel,
                &directory,
                &peer,
                PushArgs {
                    key,
                    expected,
                    payload: PushPayload::Patch {
                        patch: *patch,
                        target_digest,
                    },
                    modified_at,
                    new_root,
                },
                &mut session_mutated,
            )?,
            Request::Done => {
                *guard(&server.last_seen) = Some(Instant::now());
                server.runtime.message("Synced with a paired device.", true);
                break;
            }
            Request::Finish => {
                *guard(&server.last_seen) = Some(Instant::now());
                server.runtime.message("Synced with a paired device.", true);
                let hashes = if session_mutated {
                    Some(guard(&server.store).scope_hashes()?)
                } else {
                    None
                };
                channel.send(&Response::Finished(hashes))?;
                break;
            }
            Request::Assistant(request) | Request::AssistantWithImages(request) => {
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

enum PushPayload {
    Full(Option<Snapshot>),
    Patch {
        patch: SnapshotPatch,
        target_digest: String,
    },
}

struct PushArgs {
    key: Key,
    expected: Option<String>,
    payload: PushPayload,
    modified_at: Option<i64>,
    new_root: bool,
}

fn handle_push(
    server: &Server,
    channel: &mut Channel,
    directory: &Path,
    peer: &Key,
    args: PushArgs,
    session_mutated: &mut bool,
) -> Result<Response> {
    let is_delete = matches!(args.payload, PushPayload::Full(None));
    let (allowed, current) = {
        let mut store = guard(&server.store);
        (store.allowed(&args.key)?, store.local_version(&args.key)?)
    };
    if !allowed && (current.is_some() || is_delete) {
        return Ok(Response::Error(
            "This page is outside the sync scope.".into(),
        ));
    }
    if current != args.expected {
        return Ok(Response::Pushed {
            digest: current,
            stale: true,
        });
    }
    let snapshot = match args.payload {
        PushPayload::Full(snapshot) => snapshot,
        PushPayload::Patch {
            patch,
            target_digest,
        } => {
            let base = guard(&server.store).snapshot(&args.key)?;
            let Some(base) = base else {
                return Ok(Response::Pushed {
                    digest: current,
                    stale: true,
                });
            };
            let Ok(reconstructed) = patch.into_snapshot(&base) else {
                return Ok(Response::Pushed {
                    digest: current,
                    stale: true,
                });
            };
            if reconstructed.digest()? != target_digest {
                return Ok(Response::Pushed {
                    digest: current,
                    stale: true,
                });
            }
            Some(reconstructed)
        }
    };
    let mut needed = Vec::new();
    {
        let store = guard(&server.store);
        for asset in snapshot.as_ref().into_iter().flat_map(Snapshot::assets) {
            if store.locate_asset(&asset)?.is_none() {
                needed.push(asset);
            }
        }
    }
    channel.send(&Response::Need(needed.clone()))?;
    let mut received = Vec::with_capacity(needed.len());
    for asset in needed {
        received.push(receive_asset(channel, directory, &asset)?);
    }
    if !received.is_empty() {
        guard(&server.store).record_assets(&received)?;
    }
    if guard(&server.device).secret(peer)?.is_none() {
        return Err(invalid("The device was removed."));
    }
    let uploaded_digest = snapshot.as_ref().map(Snapshot::digest).transpose()?;
    match server.runtime.apply(Update {
        key: args.key.clone(),
        expected: args.expected,
        snapshot,
        modified_at: args.modified_at,
        host: true,
        new_root: args.new_root,
    }) {
        Ok(result) => {
            if let Some(error) = result.error {
                return Ok(Response::Error(error));
            }
            if !result.stale {
                guard(&server.store).confirm_if_digest(
                    peer,
                    &args.key,
                    uploaded_digest.as_deref(),
                )?;
                *session_mutated = true;
                if args.new_root {
                    set_marks(&server.runtime, &guard(&server.store), false)?;
                }
            }
            Ok(Response::Pushed {
                digest: result.digest,
                stale: result.stale,
            })
        }
        Err(error) => Ok(Response::Error(error.to_string())),
    }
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
    let mut last_pending_stamp: Option<(i64, u64, Vec<String>)> = None;
    let mut online = false;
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
                            online = false;
                            update_mobile_status(&runtime, &store, hub.as_ref())?;
                            next = Instant::now();
                            next_pending_update = Instant::now();
                        }
                        Command::Now => next = Instant::now(),
                        Command::LocalChange => {
                            next_pending_update = Instant::now();
                            if online
                                && let Some(hub) = &hub
                                && store.has_local_sync_work(&hub.id)?
                            {
                                next = next.min(Instant::now() + LOCAL_EDIT_SYNC_DELAY);
                            }
                        }
                        Command::Mark { page, enabled } => {
                            store.mark(true, page, enabled)?;
                            set_marks(&runtime, &store, true)?;
                            next_pending_update = Instant::now();
                            next = Instant::now();
                        }
                        Command::Forget(_) => {
                            if let Some(old) = &hub {
                                store.clear_peer_state(&old.id)?;
                            }
                            device.db.execute("DELETE FROM hub WHERE singleton=1", [])?;
                            hub = None;
                            online = false;
                            update_mobile_status(&runtime, &store, None)?;
                            next_pending_update = Instant::now();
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
            let peers: &[&str] = ids.as_ref().map_or(&[], |ids| &ids[..]);
            if let Ok((data_version, write_seq)) = store.change_stamp() {
                let changed_stamp =
                    last_pending_stamp
                        .as_ref()
                        .is_none_or(|(old_dv, old_ws, old_peers)| {
                            *old_dv != data_version
                                || *old_ws != write_seq
                                || old_peers.len() != peers.len()
                                || old_peers.iter().zip(peers).any(|(a, b)| a != b)
                        });
                if changed_stamp && update_pending(&runtime, &store, true, peers).is_ok() {
                    last_pending_stamp = Some((
                        data_version,
                        write_seq,
                        peers.iter().map(|id| (*id).to_owned()).collect(),
                    ));
                }
            }
            next_pending_update = Instant::now() + Duration::from_secs(1);
        }
        if let Some(hub) = &mut hub
            && Instant::now() >= next
        {
            #[cfg(target_os = "android")]
            let Ok(_session) = MOBILE_SESSION.try_lock() else {
                next = Instant::now() + OFFLINE_RETRY;
                continue;
            };
            let original = hub.address;
            match sync_with_hub(&runtime, &mut store, hub) {
                Ok((changed, issue)) => {
                    online = true;
                    if hub.address != original {
                        device.set_hub(hub)?;
                    }
                    runtime.message(
                        if let Some(issue) = issue {
                            issue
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
                    online = false;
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
    let (known, shared) = match hub {
        Some(hub) => (
            store.known_pages(&hub.id)?.into_iter().collect(),
            store
                .local_pages(&store.mobile_scope(&hub.id)?)?
                .into_iter()
                .collect(),
        ),
        None => (HashSet::new(), HashSet::new()),
    };
    runtime.status(|status| {
        status.peers = hub
            .map(|hub| vec![(hub.id.as_str().into(), "Computer".into())])
            .unwrap_or_default();
        status.shared = shared;
        status.known = known;
        status.connected = false;
        status.message = if hub.is_none() {
            "Scan the pairing QR code in Noteon on your computer."
        } else {
            "Looking for your computer…"
        }
        .into();
    });
    #[cfg(target_os = "android")]
    crate::platform::android::schedule_background_sync(hub.is_some());
    Ok(())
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

struct SessionTotals {
    changed: usize,
    issue: Option<String>,
    clean: bool,
    confirmed: Vec<Key>,
    page_comments: bool,
}

fn remember_push(
    store: &mut SyncStore,
    hub: &Key,
    key: &Key,
    local: Option<&str>,
    remote: Option<&str>,
    totals: &mut SessionTotals,
) -> Result<()> {
    if totals.page_comments && remote != local {
        // The computer merged comments from both sides. Pull the merged page next pass.
        store.remember(hub, key, local, local)?;
        totals.clean = false;
    } else {
        store.remember(hub, key, local, remote)?;
    }
    Ok(())
}

fn flush_pulls(
    store: &mut SyncStore,
    runtime: &Runtime,
    hub: &Key,
    pending: &mut Vec<(Version, Update)>,
    totals: &mut SessionTotals,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let batch = std::mem::take(pending);
    let (remotes, updates): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
    let results = runtime.apply_batch(updates)?;
    for (remote, applied) in remotes.into_iter().zip(results) {
        if let Some(error) = applied.error {
            totals.issue = Some(error);
            totals.clean = false;
        } else if applied.stale {
            totals.clean = false;
        } else if totals.page_comments && applied.digest != remote.digest {
            // The phone contributed comments; leave its merged snapshot pending for upload.
            store.remember(
                hub,
                &remote.key,
                remote.digest.as_deref(),
                remote.digest.as_deref(),
            )?;
            totals.clean = false;
            totals.changed += 1;
        } else {
            store.remember(
                hub,
                &remote.key,
                applied.digest.as_deref(),
                remote.digest.as_deref(),
            )?;
            if remote.revision.is_some() {
                totals.confirmed.push(remote.key);
            }
            totals.changed += 1;
        }
    }
    Ok(())
}

fn prefer_local(local_modified_at: Option<i64>, remote_modified_at: Option<i64>) -> bool {
    matches!(
        (local_modified_at, remote_modified_at),
        (Some(local), Some(remote)) if local > remote
    )
}

fn sync_session(
    runtime: &Runtime,
    store: &mut SyncStore,
    hub: &Key,
    mut channel: Channel,
) -> Result<(usize, Option<String>)> {
    let saved = store.peer_state(hub)?;
    let (saved_state_hash, saved_scope_hash) = match saved {
        Some((state_hash, scope_hash)) => (Some(state_hash), Some(scope_hash)),
        None => (None, None),
    };
    channel.send(&Request::SyncDelta {
        state_hash: saved_state_hash.clone(),
        scope_hash: saved_scope_hash.clone(),
    })?;
    let timeout = if runtime.background.is_some() {
        20
    } else {
        120
    };
    channel.set_read_timeout(Some(Duration::from_secs(timeout)))?;
    let manifest = channel.receive()?;
    channel.reset_read_timeout()?;
    let Response::SyncDelta {
        state_hash,
        scope_hash,
        versions,
        scope_keys,
        page_comments,
    } = manifest
    else {
        return Err(invalid("Unexpected sync manifest."));
    };
    if !runtime.can_sync() {
        return Err(invalid("Sync paused."));
    }
    if versions.is_empty()
        && scope_keys.is_none()
        && saved_state_hash.as_deref() == Some(&state_hash)
        && saved_scope_hash.as_deref() == Some(&scope_hash)
        && !store.has_local_sync_work(hub)?
    {
        channel.send(&Request::Finish)?;
        return match channel.receive()? {
            Response::Finished(None) => Ok((0, None)),
            _ => Err(invalid("Unexpected sync completion response.")),
        };
    }
    let mut scope_updated = scope_keys.is_some();
    let mut all_scope_keys = match scope_keys {
        Some(keys) => keys,
        None => store.mobile_scope(hub)?,
    };
    let versions = order_versions(versions);
    let mut totals = SessionTotals {
        changed: 0,
        issue: None,
        clean: true,
        confirmed: Vec::new(),
        page_comments,
    };
    let mut handled_keys = HashSet::with_capacity(versions.len());
    let mut pending_pulls = Vec::new();
    for remote in &versions {
        #[cfg(target_os = "android")]
        if !runtime.can_sync() {
            return Err(invalid("Sync paused."));
        }
        handled_keys.insert(remote.key.clone());
        let local = store.local_version(&remote.key)?;
        if local == remote.digest {
            if remote.revision.is_some() {
                totals.confirmed.push(remote.key.clone());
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
                let local_modified = store.local_modified_at(&remote.key)?;
                prefer_local(local_modified, remote.modified_at)
            }
            (true, false) => true,
            (false, true) => false,
            (false, false) => continue,
        };
        if use_local {
            flush_pulls(store, runtime, hub, &mut pending_pulls, &mut totals)?;
            let snapshot = store.snapshot(&remote.key)?;
            if snapshot.as_ref().map(Snapshot::digest).transpose()? != local {
                totals.clean = false;
                continue;
            }
            let modified_at = store.local_modified_at(&remote.key)?;
            match push_smart(
                &mut channel,
                store,
                &remote.key,
                remote.digest.clone(),
                snapshot,
                modified_at,
                false,
            )? {
                Transfer::Applied(digest) => {
                    remember_push(
                        store,
                        hub,
                        &remote.key,
                        local.as_deref(),
                        digest.as_deref(),
                        &mut totals,
                    )?;
                    totals.changed += 1;
                }
                Transfer::Stale => totals.clean = false,
                Transfer::Rejected(message) => {
                    totals.issue = Some(message);
                    totals.clean = false;
                }
            }
        } else {
            match download_pull(&mut channel, store, remote, local.clone())? {
                PullDownload::Ready(update) => {
                    pending_pulls.push((remote.clone(), *update));
                    if pending_pulls.len() >= PULL_BATCH_LIMIT {
                        flush_pulls(store, runtime, hub, &mut pending_pulls, &mut totals)?;
                    }
                }
                PullDownload::Stale => totals.clean = false,
                PullDownload::Rejected(message) => {
                    totals.issue = Some(message);
                    totals.clean = false;
                }
            }
        }
    }
    flush_pulls(store, runtime, hub, &mut pending_pulls, &mut totals)?;

    let dirty_keys = store.dirty_synced_keys(hub, &all_scope_keys)?;
    for key in dirty_keys {
        #[cfg(target_os = "android")]
        if !runtime.can_sync() {
            return Err(invalid("Sync paused."));
        }
        if handled_keys.contains(&key) {
            continue;
        }
        let local = store.local_version(&key)?;
        let (base_local, base_remote) = store.baseline(hub, &key)?.unwrap_or_default();
        if local == base_local {
            store.remember(hub, &key, local.as_deref(), base_remote.as_deref())?;
            continue;
        }
        let snapshot = store.snapshot(&key)?;
        if snapshot.as_ref().map(Snapshot::digest).transpose()? != local {
            totals.clean = false;
            continue;
        }
        let modified_at = store.local_modified_at(&key)?;
        match push_smart(
            &mut channel,
            store,
            &key,
            base_remote,
            snapshot,
            modified_at,
            false,
        )? {
            Transfer::Applied(digest) => {
                remember_push(
                    store,
                    hub,
                    &key,
                    local.as_deref(),
                    digest.as_deref(),
                    &mut totals,
                )?;
                totals.changed += 1;
            }
            Transfer::Stale => totals.clean = false,
            Transfer::Rejected(message) => {
                totals.issue = Some(message);
                totals.clean = false;
            }
        }
    }

    let manual_roots = store.local_roots(hub)?.into_iter().collect::<HashSet<_>>();
    let mut candidates_parents = all_scope_keys.clone();
    candidates_parents.extend(manual_roots.iter().cloned());
    let keys = store.children_to_share(&candidates_parents, hub)?;
    let mut candidates = Vec::with_capacity(keys.len());
    let mut candidate_snapshots = HashMap::with_capacity(keys.len());
    for key in keys {
        if let Some(snapshot) = store.snapshot(&key)? {
            let digest = snapshot.digest()?;
            let modified_at = store.local_modified_at(&key)?;
            candidates.push(Version {
                key: key.clone(),
                parent: snapshot.parent(),
                digest: Some(digest.clone()),
                title: snapshot.title().to_owned(),
                revision: None,
                modified_at,
            });
            candidate_snapshots.insert(key, (snapshot, digest));
        }
    }
    for candidate in order_versions(candidates) {
        if !runtime.can_sync() {
            return Err(invalid("Sync paused."));
        }
        let Some((snapshot, local)) = candidate_snapshots.remove(&candidate.key) else {
            continue;
        };
        match push(
            &mut channel,
            store,
            &candidate.key,
            None,
            Some(snapshot),
            candidate.modified_at,
            manual_roots.contains(&candidate.key),
        )? {
            Transfer::Applied(digest) => {
                remember_push(
                    store,
                    hub,
                    &candidate.key,
                    Some(&local),
                    digest.as_deref(),
                    &mut totals,
                )?;
                if manual_roots.contains(&candidate.key) {
                    store.clear_phone_mark(&candidate.key)?;
                }
                all_scope_keys.push(candidate.key);
                scope_updated = true;
                totals.changed += 1;
            }
            Transfer::Stale => totals.clean = false,
            Transfer::Rejected(message) => {
                totals.issue = Some(message);
                totals.clean = false;
            }
        }
    }
    if !totals.confirmed.is_empty() {
        channel.send(&Request::Confirm(totals.confirmed))?;
        if !matches!(channel.receive::<Response>()?, Response::Confirmed) {
            return Err(invalid("Could not verify sync confirmation."));
        }
    }
    channel.send(&Request::Finish)?;
    let updated_hashes = match channel.receive()? {
        Response::Finished(hashes) => hashes,
        _ => return Err(invalid("Unexpected sync completion response.")),
    };
    let (final_state_hash, final_scope_hash) = updated_hashes.unwrap_or((state_hash, scope_hash));
    if scope_updated {
        store.remember_mobile_scope(hub, &all_scope_keys)?;
    }
    if totals.clean {
        store.save_peer_state(hub, &final_state_hash, &final_scope_hash)?;
    } else {
        store.save_peer_state(hub, "", &final_scope_hash)?;
    }
    if scope_updated || totals.changed > 0 || guard(&runtime.status).shared.is_empty() {
        let shared: HashSet<_> = store.local_pages(&all_scope_keys)?.into_iter().collect();
        let known: HashSet<_> = store.known_pages(hub)?.into_iter().collect();
        let marks: HashSet<_> = store.marks(true)?.into_iter().collect();
        let mut status = guard(&runtime.status);
        if status.shared != shared || status.known != known || status.marks != marks {
            status.shared = shared;
            status.known = known;
            status.marks = marks;
            drop(status);
            #[cfg(target_os = "android")]
            if crate::platform::android::is_active() {
                runtime.request_repaint();
            }
            #[cfg(not(target_os = "android"))]
            runtime.request_repaint();
        }
    }
    Ok((totals.changed, totals.issue))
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

fn push_smart(
    channel: &mut Channel,
    store: &SyncStore,
    key: &Key,
    expected: Option<String>,
    snapshot: Option<Snapshot>,
    modified_at: Option<i64>,
    new_root: bool,
) -> Result<Transfer> {
    if let Some(snap) = &snapshot
        && expected.is_some()
        && snap.block_count() >= BLOCK_DIFF_THRESHOLD
    {
        channel.send(&Request::BlockFingerprints(key.clone()))?;
        let remote_fps = match channel.receive()? {
            Response::BlockFingerprints(fps) => fps,
            Response::Error(message) => return Ok(Transfer::Rejected(message)),
            _ => return Err(invalid("Unexpected block fingerprint response.")),
        };
        if !remote_fps.is_empty() {
            let known: HashMap<_, _> = remote_fps.into_iter().collect();
            let target_digest = snap.digest()?;
            let patch = snap.to_patch(&known)?;
            let allowed_assets = snap.assets();
            channel.send(&Request::PushPatch {
                key: key.clone(),
                expected: expected.clone(),
                patch: Box::new(patch),
                target_digest,
                modified_at,
                new_root,
            })?;
            match receive_push_response(channel, store, &allowed_assets)? {
                Response::Pushed {
                    stale: true,
                    digest,
                } if digest == expected => {
                    return push(
                        channel,
                        store,
                        key,
                        expected,
                        snapshot,
                        modified_at,
                        new_root,
                    );
                }
                Response::Pushed { stale: true, .. } => return Ok(Transfer::Stale),
                Response::Pushed { digest, .. } => return Ok(Transfer::Applied(digest)),
                Response::Error(message) => return Ok(Transfer::Rejected(message)),
                _ => return Err(invalid("Unexpected upload response.")),
            }
        }
    }
    push(
        channel,
        store,
        key,
        expected,
        snapshot,
        modified_at,
        new_root,
    )
}

fn receive_push_response(
    channel: &mut Channel,
    store: &SyncStore,
    allowed_assets: &std::collections::BTreeSet<Asset>,
) -> Result<Response> {
    match channel.receive()? {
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
            channel.receive()
        }
        other => Ok(other),
    }
}

fn push(
    channel: &mut Channel,
    store: &SyncStore,
    key: &Key,
    expected: Option<String>,
    snapshot: Option<Snapshot>,
    modified_at: Option<i64>,
    new_root: bool,
) -> Result<Transfer> {
    let allowed_assets = snapshot
        .as_ref()
        .map_or_else(Default::default, Snapshot::assets);
    channel.send(&Request::Push {
        key: key.clone(),
        expected,
        snapshot: snapshot.map(Box::new),
        modified_at,
        new_root,
    })?;
    let response = receive_push_response(channel, store, &allowed_assets)?;
    match response {
        Response::Pushed { stale: true, .. } => Ok(Transfer::Stale),
        Response::Pushed { digest, .. } => Ok(Transfer::Applied(digest)),
        Response::Error(message) => Ok(Transfer::Rejected(message)),
        _ => Err(invalid("Unexpected upload response.")),
    }
}

enum PullDownload {
    Ready(Box<Update>),
    Stale,
    Rejected(String),
}

fn download_pull(
    channel: &mut Channel,
    store: &SyncStore,
    remote: &Version,
    local: Option<String>,
) -> Result<PullDownload> {
    let mut snapshot = None;
    let mut resolved = false;
    if local.is_some()
        && remote.digest.is_some()
        && store.block_count_by_key(&remote.key)? >= BLOCK_DIFF_THRESHOLD
        && let Some(base) = store.snapshot(&remote.key)?
    {
        let known_blocks = base.block_fingerprints()?;
        channel.send(&Request::PullPatch {
            key: remote.key.clone(),
            known_blocks,
        })?;
        match channel.receive()? {
            Response::PagePatch(patch_opt) => {
                if let Some(patch) = patch_opt
                    && let Ok(reconstructed) = patch.into_snapshot(&base)
                    && reconstructed.digest().ok().as_ref() == remote.digest.as_ref()
                {
                    snapshot = Some(reconstructed);
                    resolved = true;
                }
            }
            Response::Error(message) => return Ok(PullDownload::Rejected(message)),
            _ => return Err(invalid("Unexpected download response.")),
        }
    }
    if !resolved {
        channel.send(&Request::Pull(remote.key.clone()))?;
        snapshot = match channel.receive()? {
            Response::Page(snapshot) => snapshot.map(|page| *page),
            Response::Error(message) => return Ok(PullDownload::Rejected(message)),
            _ => return Err(invalid("Unexpected download response.")),
        };
        if snapshot.as_ref().map(Snapshot::digest).transpose()? != remote.digest {
            return Ok(PullDownload::Stale);
        }
    }
    let mut received = Vec::new();
    for asset in snapshot.as_ref().into_iter().flat_map(Snapshot::assets) {
        if store.locate_asset(&asset)?.is_none() {
            channel.send(&Request::GetAsset(asset.clone()))?;
            received.push(receive_asset(channel, store.directory(), &asset)?);
        }
    }
    store.record_assets(&received)?;
    Ok(PullDownload::Ready(Box::new(Update {
        key: remote.key.clone(),
        expected: local,
        snapshot,
        modified_at: remote.modified_at,
        host: false,
        new_root: false,
    })))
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
                let result = repository
                    .apply_sync_batch(path.parent().unwrap(), job.updates)
                    .map(|batch| batch.results);
                let _ = job.reply.send(result);
            }
        });
        Runtime {
            jobs,
            status: Arc::new(Mutex::new(Status::default())),
            context: None,
            running: Arc::new(AtomicBool::new(true)),
            background: None,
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
        use crate::domain::model::TableColumn;
        let mut settings = computer.database(database).unwrap().view_settings;
        settings.table_show_created_at = false;
        settings.table_column_order = vec![
            TableColumn::Property(property.id),
            TableColumn::Created,
            TableColumn::Name,
        ];
        computer
            .set_database_view_settings(database, &settings)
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
        assert!(!database_data.table_column_visible(TableColumn::Created));
        assert_eq!(
            database_data.view_settings.table_column_order,
            [
                TableColumn::Property(quantity.id),
                TableColumn::Created,
                TableColumn::Name
            ]
        );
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
        thread::sleep(Duration::from_millis(25));
        rename(&mut computer, child, "Computer version");
        assert_eq!(synchronize(&mut phone_store), (2, None));
        assert_eq!(phone.page(phone_child).unwrap().title, "Computer version");
        assert_eq!(computer.page(child).unwrap().title, "Computer version");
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

        rename(&mut computer, child, "Computer older version");
        thread::sleep(Duration::from_millis(25));
        rename(&mut phone, phone_child, "Phone newer version");
        assert_eq!(synchronize(&mut phone_store), (2, None));
        assert_eq!(
            phone.page(phone_child).unwrap().title,
            "Phone newer version"
        );
        assert_eq!(computer.page(child).unwrap().title, "Phone newer version");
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

        let phone_note = phone
            .save_page_comment(phone_child, None, "Phone comment")
            .unwrap();
        thread::sleep(Duration::from_millis(25));
        computer
            .save_page_comment(child, None, "Computer comment")
            .unwrap();
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(synchronize(&mut phone_store), (0, None));
        assert_eq!(phone.page_comments(phone_child).unwrap().len(), 2);
        assert_eq!(computer.page_comments(child).unwrap().len(), 2);
        phone
            .save_page_comment(phone_child, Some(phone_note[0].id), "Edited phone comment")
            .unwrap();
        assert_eq!(synchronize(&mut phone_store), (1, None));
        let edited = computer
            .page_comments(child)
            .unwrap()
            .into_iter()
            .find(|comment| comment.body == "Edited phone comment")
            .unwrap();
        assert_eq!(edited.created_at, phone_note[0].created_at);
        assert!(edited.edited_at.is_some());
        computer
            .save_page_comment(child, None, "Second computer comment")
            .unwrap();
        thread::sleep(Duration::from_millis(25));
        phone
            .save_page_comment(phone_child, None, "Second phone comment")
            .unwrap();
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(synchronize(&mut phone_store), (1, None));
        assert_eq!(synchronize(&mut phone_store), (0, None));
        assert_eq!(phone.page_comments(phone_child).unwrap().len(), 4);
        assert_eq!(computer.page_comments(child).unwrap().len(), 4);

        computer.trash_page(child).unwrap();
        assert!(synchronize(&mut phone_store).0 > 0);
        assert!(phone.page(phone_child).unwrap().trashed_by.is_some());
        computer.empty_trash().unwrap();
        assert!(synchronize(&mut phone_store).0 > 0);
        assert!(phone.page(phone_child).is_err());

        stop.send(()).unwrap();
        listener_thread.join().unwrap();
    }

    struct TestSyncRig {
        _root: tempfile::TempDir,
        computer: Repository,
        phone: Repository,
        host_store: SyncStore,
        phone_store: SyncStore,
        server: Arc<Server>,
        phone_runtime: Runtime,
        address: SocketAddr,
        host_key: Key,
        credential: Credential,
        stop: mpsc::Sender<()>,
        listener_thread: Option<thread::JoinHandle<()>>,
    }

    impl TestSyncRig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let host_dir = root.path().join("computer");
            let mobile_dir = root.path().join("phone");
            let host = host_dir.join("workspace.sqlite");
            let mobile = mobile_dir.join("workspace.sqlite");
            let computer = Repository::open(&host).unwrap();
            let phone = Repository::open(&mobile).unwrap();
            let host_store = SyncStore::open(&host).unwrap();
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
            let server_clone = server.clone();
            let listener_thread = thread::spawn(move || {
                while terminated.try_recv().is_err() {
                    match listener.accept() {
                        Ok((stream, _)) => serve(&server_clone, stream).unwrap(),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(3))
                        }
                        Err(error) => panic!("{error}"),
                    }
                }
            });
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
            Self {
                _root: root,
                computer,
                phone,
                host_store: SyncStore::open(&host).unwrap(),
                phone_store: SyncStore::open(&mobile).unwrap(),
                server,
                phone_runtime: runtime(mobile),
                address,
                host_key,
                credential,
                stop,
                listener_thread: Some(listener_thread),
            }
        }

        fn connect(&self) -> Channel {
            Channel::connect(
                TcpStream::connect(self.address).unwrap(),
                &self.credential.id,
                &self.credential.bytes().unwrap(),
            )
            .unwrap()
        }

        fn sync(&mut self) -> (usize, Option<String>) {
            let channel = self.connect();
            sync_session(
                &self.phone_runtime,
                &mut self.phone_store,
                &self.host_key,
                channel,
            )
            .unwrap()
        }
    }

    impl Drop for TestSyncRig {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(thread) = self.listener_thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[test]
    fn delta_sync_unmark_remark_and_tombstone_pruning() {
        let mut rig = TestSyncRig::new();
        let folder = rig.computer.create_page(None, "Folder").unwrap();
        let p1 = rig.computer.create_page(Some(folder), "Page 1").unwrap();
        let p2 = rig.computer.create_page(Some(folder), "Page 2").unwrap();
        let standalone = rig.computer.create_page(None, "Standalone").unwrap();
        {
            let mut host = guard(&rig.server.store);
            host.mark(false, folder, true).unwrap();
            host.mark(false, standalone, true).unwrap();
        }
        assert_eq!(rig.sync(), (4, None));

        // Idle sync returns an empty delta manifest with no scope update.
        let (state_hash, scope_hash) = rig.phone_store.peer_state(&rig.host_key).unwrap().unwrap();
        let idle_delta = guard(&rig.server.store)
            .sync_delta(&rig.credential.id, Some(&state_hash), Some(&scope_hash))
            .unwrap();
        assert!(idle_delta.versions.is_empty());
        assert!(idle_delta.scope_keys.is_none());

        // Editing a standalone page on computer produces a 1-page delta.
        rename(&mut rig.computer, standalone, "Standalone Edited");
        let one_delta = guard(&rig.server.store)
            .sync_delta(&rig.credential.id, Some(&state_hash), Some(&scope_hash))
            .unwrap();
        assert_eq!(one_delta.versions.len(), 1);
        assert_eq!(rig.sync(), (1, None));
        assert_eq!(rig.sync(), (0, None));
        let _ = p1;

        // Editing one page on phone pushes it and host immediately confirms receipt.
        let phone_p2 = page(&rig.phone, "Page 2");
        let phone_folder = page(&rig.phone, "Folder");
        rename(&mut rig.phone, phone_p2, "Page 2 From Phone");
        let pushed = rig.sync();
        assert!(pushed.0 >= 1 && pushed.1.is_none());
        assert_eq!(rig.computer.page(p2).unwrap().title, "Page 2 From Phone");
        assert!(
            rig.host_store
                .pending(false, &[rig.credential.id.as_str()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(rig.sync(), (0, None));
        let _ = phone_folder;

        // Unmark standalone -> dropped from mobile scope; re-mark without editing -> re-included.
        guard(&rig.server.store)
            .mark(false, standalone, false)
            .unwrap();
        assert_eq!(rig.sync(), (0, None));
        assert_eq!(
            rig.phone_store.mobile_scope(&rig.host_key).unwrap().len(),
            3
        );
        guard(&rig.server.store)
            .mark(false, standalone, true)
            .unwrap();
        let (state_after_unmark, scope_after_unmark) =
            rig.phone_store.peer_state(&rig.host_key).unwrap().unwrap();
        let remark_delta = guard(&rig.server.store)
            .sync_delta(
                &rig.credential.id,
                Some(&state_after_unmark),
                Some(&scope_after_unmark),
            )
            .unwrap();
        assert_eq!(remark_delta.versions.len(), 1);
        // Phone still has the identical local copy, so re-marking confirms receipt and restores
        // scope without re-transferring the snapshot; subsequent edits sync immediately.
        assert_eq!(rig.sync(), (0, None));
        assert_eq!(
            rig.phone_store.mobile_scope(&rig.host_key).unwrap().len(),
            4
        );
        rename(&mut rig.computer, standalone, "Standalone After Remark");
        assert_eq!(rig.sync(), (1, None));

        // Permanent delete on computer propagates and prunes sync_seen tombstone once confirmed.
        rig.computer.trash_page(p2).unwrap();
        rig.computer.empty_trash().unwrap();
        assert!(rig.sync().0 > 0);
        let seen_deleted: i64 = rig.host_store.connection_for_test_count_orphaned_seen();
        assert_eq!(seen_deleted, 0);
    }

    #[test]
    fn block_level_delta_patch_and_batched_multi_page_sync() {
        use crate::domain::model::{BlockKind, SaveBatch};

        let mut rig = TestSyncRig::new();
        let root = rig.computer.create_page(None, "Big Doc").unwrap();
        for i in 1..25 {
            rig.computer.insert_block(root, i, BlockKind::Text).unwrap();
        }
        let mut initial_blocks = rig.computer.blocks(root, 0, 30).unwrap();
        for (i, block) in initial_blocks.iter_mut().enumerate() {
            block.content = format!("Line {i}");
        }
        rig.computer
            .save(&SaveBatch {
                pages: Vec::new(),
                blocks: initial_blocks,
            })
            .unwrap();
        for i in 0..10 {
            rig.computer
                .create_page(Some(root), &format!("Child {i}"))
                .unwrap();
        }
        guard(&rig.server.store).mark(false, root, true).unwrap();

        // Batch pull of 11 pages in one session.
        assert_eq!(rig.sync(), (11, None));
        assert_eq!(rig.sync(), (0, None));
        let phone_root = page(&rig.phone, "Big Doc");
        assert_eq!(rig.phone.blocks(phone_root, 0, 50).unwrap().len(), 35);

        // Modify 1 of 35 blocks on computer -> verify SnapshotPatch keeps 34 blocks and updates phone.
        let mut comp_block = rig.computer.blocks(root, 0, 50).unwrap().remove(10);
        comp_block.content = "Edited line 10 on computer".into();
        rig.computer
            .save(&SaveBatch {
                pages: Vec::new(),
                blocks: vec![comp_block],
            })
            .unwrap();
        let root_key = rig.phone_store.mobile_scope(&rig.host_key).unwrap();
        let phone_big_key = root_key
            .into_iter()
            .find(|k| {
                rig.phone_store
                    .snapshot(k)
                    .unwrap()
                    .is_some_and(|s| s.title() == "Big Doc")
            })
            .unwrap();
        let phone_fps: HashMap<_, _> = rig
            .phone_store
            .snapshot(&phone_big_key)
            .unwrap()
            .unwrap()
            .block_fingerprints()
            .unwrap()
            .into_iter()
            .collect();
        let host_snap = guard(&rig.server.store)
            .snapshot(&phone_big_key)
            .unwrap()
            .unwrap();
        let patch = host_snap.to_patch(&phone_fps).unwrap();
        assert_eq!(patch.kept_and_full_counts(), (34, 1));
        assert_eq!(rig.sync(), (1, None));
        assert_eq!(
            rig.phone.blocks(phone_root, 0, 50).unwrap()[10].content,
            "Edited line 10 on computer"
        );

        // Modify 1 of 35 blocks on phone -> PushPatch updates computer cleanly.
        let mut phone_block = rig.phone.blocks(phone_root, 0, 50).unwrap().remove(15);
        phone_block.content = "Edited line 15 on phone".into();
        rig.phone
            .save(&SaveBatch {
                pages: Vec::new(),
                blocks: vec![phone_block],
            })
            .unwrap();
        assert_eq!(rig.sync(), (1, None));
        assert_eq!(
            rig.computer.blocks(root, 0, 50).unwrap()[15].content,
            "Edited line 15 on phone"
        );
        assert_eq!(rig.sync(), (0, None));
    }

    #[test]
    fn concurrent_edit_and_delete_follow_last_write_wins() {
        let mut rig = TestSyncRig::new();
        let folder = rig.computer.create_page(None, "Folder").unwrap();
        let doomed = rig.computer.create_page(Some(folder), "Doomed").unwrap();
        let kept = rig.computer.create_page(Some(folder), "Kept").unwrap();
        guard(&rig.server.store).mark(false, folder, true).unwrap();
        assert_eq!(rig.sync(), (3, None));

        // Phone edits first, computer permanently deletes second -> deletion wins.
        let phone_doomed = page(&rig.phone, "Doomed");
        rename(&mut rig.phone, phone_doomed, "Phone older edit");
        thread::sleep(Duration::from_millis(25));
        rig.computer.trash_page(doomed).unwrap();
        rig.computer.empty_trash().unwrap();
        assert!(rig.sync().0 > 0);
        assert!(rig.phone.page(phone_doomed).is_err());
        assert!(rig.computer.page(doomed).is_err());
        assert_eq!(rig.sync(), (0, None));

        // Computer permanently deletes first, phone edits second -> phone edit wins and restores.
        let phone_kept = page(&rig.phone, "Kept");
        rig.computer.trash_page(kept).unwrap();
        rig.computer.empty_trash().unwrap();
        thread::sleep(Duration::from_millis(25));
        rename(&mut rig.phone, phone_kept, "Phone newer edit");
        assert!(rig.sync().0 > 0);
        let restored = page(&rig.computer, "Phone newer edit");
        assert_eq!(rig.computer.page(restored).unwrap().parent_id, Some(folder));
        assert_eq!(
            rig.phone.page(phone_kept).unwrap().title,
            "Phone newer edit"
        );
        assert_eq!(rig.sync(), (0, None));
    }
}
