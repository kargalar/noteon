use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TryRecvError},
};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::assistant::attachments::{MAX_IMAGES, valid_image_size, validate_jpeg};
use crate::assistant::runner::{self, RunEvent, RunHandle, RunRequest};
use crate::assistant::{CodexQuota, EFFORT_LEVELS, mcp, tools::ToolHost};
use crate::error::Result;

use super::wire::Channel;
use super::{Key, invalid, random};

pub const FLAG: &str = "--mcp-relay";
const ADDRESS: &str = "NOTEON_RELAY_ADDRESS";
const KEY: &str = "NOTEON_RELAY_KEY";
const SECRET: &str = "NOTEON_RELAY_SECRET";
const MAX_PROMPT_BYTES: usize = 256 * 1024;
const HEARTBEAT: Duration = Duration::from_millis(400);
const RUN_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Serialize, Deserialize)]
pub(super) struct AssistantRequest {
    pub prompt: String,
    pub model: String,
    pub effort: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_sizes: Vec<usize>,
}

impl AssistantRequest {
    pub fn validate(&self) -> Result<()> {
        if self.prompt.is_empty() || self.prompt.len() > MAX_PROMPT_BYTES {
            return Err(invalid(
                "The assistant request is too large. Start a new chat or shorten the message.",
            ));
        }
        if self.model.is_empty()
            || self.model.len() > 96
            || !self.model.bytes().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, b'-' | b'_' | b'.')
            })
            || !EFFORT_LEVELS.contains(&self.effort.as_str())
        {
            return Err(invalid(
                "Choose a supported Codex model and reasoning effort.",
            ));
        }
        if self.image_sizes.len() > MAX_IMAGES
            || !self.image_sizes.iter().copied().all(valid_image_size)
        {
            return Err(invalid("Invalid assistant image attachments."));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
enum Packet {
    Message(String),
    Quota(CodexQuota),
    Tool(Value),
    Heartbeat,
    Finished(std::result::Result<(), String>),
}

#[derive(Serialize, Deserialize)]
struct Reply {
    canceled: bool,
    tool: Option<Value>,
}

struct ToolCall {
    message: Value,
    answer: SyncSender<Option<Value>>,
}

struct Broker {
    address: String,
    key: Key,
    secret: [u8; 32],
    active: Arc<AtomicBool>,
    calls: Receiver<ToolCall>,
}

impl Broker {
    fn start() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?.to_string();
        let key = Key::new()?;
        let secret = random::<32>()?;
        let (sender, calls) = mpsc::sync_channel(1);
        let active = Arc::new(AtomicBool::new(true));
        let worker_active = active.clone();
        let expected = key.clone();
        std::thread::Builder::new()
            .name("noteon-assistant-mcp".into())
            .spawn(move || {
                let _ = broker_loop(listener, &expected, &secret, &worker_active, &sender);
            })?;
        Ok(Self {
            address,
            key,
            secret,
            active,
            calls,
        })
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn broker_loop(
    listener: TcpListener,
    expected: &Key,
    secret: &[u8; 32],
    active: &AtomicBool,
    sender: &SyncSender<ToolCall>,
) -> Result<()> {
    while active.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let channel = Channel::accept(stream, |key| {
            (key == expected)
                .then_some((*secret, ()))
                .ok_or_else(|| invalid("Invalid Noteon relay identity."))
        });
        let Ok((mut channel, ())) = channel else {
            continue;
        };
        while active.load(Ordering::Acquire) {
            match channel.wait_for_message(HEARTBEAT) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(_) => break,
            }
            let message: Value = match channel.receive() {
                Ok(message) => message,
                Err(_) => break,
            };
            let (answer, response) = mpsc::sync_channel(1);
            if sender.send(ToolCall { message, answer }).is_err() {
                return Ok(());
            }
            match response.recv_timeout(Duration::from_secs(20)) {
                Ok(message) => {
                    if channel.send(&message).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
    Ok(())
}

pub fn serve_stdio() -> Result<()> {
    let env = |name| {
        std::env::var(name).map_err(|_| invalid("The assistant relay configuration is missing."))
    };
    let address: std::net::SocketAddr = env(ADDRESS)?
        .parse()
        .map_err(|_| invalid("Invalid assistant relay address."))?;
    if !address.ip().is_loopback() {
        return Err(invalid("The assistant MCP relay must use a local address."));
    }
    let key = Key::parse(&env(KEY)?).ok_or_else(|| invalid("Invalid assistant relay key."))?;
    let mut secret = [0; 32];
    hex::decode_to_slice(env(SECRET)?, &mut secret)
        .map_err(|_| invalid("Invalid assistant relay secret."))?;
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    let mut channel = Channel::connect(stream, &key, &secret)?;
    // The local proxy can sit idle while a model is thinking. The LAN session
    // runs an independent heartbeat and terminates on cancellation or disconnect.
    channel.set_read_timeout(Some(Duration::from_secs(20)))?;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        channel.send(&message)?;
        if let Some(response) = channel.receive::<Option<Value>>()? {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

pub(super) fn host(
    channel: &mut Channel,
    request: AssistantRequest,
    context: Option<egui::Context>,
    allowed: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let mut images = Vec::with_capacity(request.image_sizes.len());
    for size in request.image_sizes {
        let mut bytes = vec![0; size];
        channel.file_reader(size as u64).read_exact(&mut bytes)?;
        images.push(bytes);
    }
    if let Err(error) = images.iter().try_for_each(|bytes| validate_jpeg(bytes)) {
        return channel.send(&Packet::Finished(Err(error.to_string())));
    }
    let workspace = tempfile::Builder::new().prefix("noteon-codex-").tempdir()?;
    let broker = Broker::start()?;
    let run = runner::start_relay(
        RunRequest {
            provider: crate::assistant::AssistantProvider::Codex,
            prompt: request.prompt,
            system_prompt: String::new(),
            history: Vec::new(),
            user_message: String::new(),
            images,
            model: request.model,
            effort: request.effort,
            api_base_url: String::new(),
            api_key: String::new(),
            data_directory: workspace.path().to_owned(),
            context,
        },
        broker.address.clone(),
        broker.key.as_str().to_owned(),
        hex::encode(broker.secret),
    );
    relay_stream(channel, &broker.calls, &run, allowed)
}

fn relay_stream(
    channel: &mut Channel,
    calls: &Receiver<ToolCall>,
    run: &RunHandle,
    mut allowed: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let deadline = Instant::now() + RUN_LIMIT;
    loop {
        if !allowed()? || Instant::now() >= deadline {
            return channel.send(&Packet::Finished(Err(
                "The computer closed the Codex session.".into(),
            )));
        }
        match calls.try_recv() {
            Ok(call) => {
                channel.send(&Packet::Tool(call.message))?;
                let reply: Reply = channel.receive()?;
                if reply.canceled {
                    return Ok(());
                }
                let _ = call.answer.send(reply.tool);
                continue;
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
        let packet = match run.events.recv_timeout(HEARTBEAT) {
            Ok(RunEvent::Message(text)) => Packet::Message(text),
            Ok(RunEvent::Quota(quota)) => Packet::Quota(quota),
            Ok(RunEvent::Finished(result)) => return channel.send(&Packet::Finished(result)),
            Ok(RunEvent::Thinking | RunEvent::ToolCall(_) | RunEvent::SnapshotReady(_)) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => Packet::Heartbeat,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(invalid("Codex stopped before finishing."));
            }
        };
        channel.send(&packet)?;
        if channel.receive::<Reply>()?.canceled {
            return Ok(());
        }
    }
}

pub(super) fn mobile(
    channel: &mut Channel,
    tool_host: &mut ToolHost,
    sender: &mpsc::Sender<RunEvent>,
    cancel: &AtomicBool,
    context: &Option<egui::Context>,
) -> Result<()> {
    let result = loop {
        let packet = channel.receive()?;
        let canceled = cancel.load(Ordering::Acquire);
        let mut response = None;
        if !canceled {
            match packet {
                Packet::Tool(message) => {
                    if message["method"] == "tools/call"
                        && let Some(name) = message["params"]["name"].as_str()
                    {
                        let _ = sender.send(RunEvent::ToolCall(name.to_owned()));
                    }
                    response = mcp::handle_message(tool_host, &message);
                }
                Packet::Message(text) => {
                    let _ = sender.send(RunEvent::Message(text));
                }
                Packet::Quota(quota) => {
                    let _ = sender.send(RunEvent::Quota(quota));
                }
                Packet::Heartbeat => {}
                Packet::Finished(result) => break result.map_err(invalid),
            }
        } else if matches!(packet, Packet::Finished(_)) {
            break Ok(());
        }
        if let Some(context) = context {
            context.request_repaint();
        }
        channel.send(&Reply {
            canceled,
            tool: response,
        })?;
        if canceled {
            break Ok(());
        }
    };
    // The computer releases its assistant session when it closes this connection.
    channel.wait_for_peer_close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Repository;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;

    #[test]
    fn assistant_reads_images_and_edits_the_phone_workspace_over_the_relay() {
        let computer = tempfile::tempdir().unwrap();
        let phone = tempfile::tempdir().unwrap();
        let pc_path = computer.path().join(crate::config::DATABASE_FILE);
        let phone_path = phone.path().join(crate::config::DATABASE_FILE);
        let mut pc_repository = Repository::open(&pc_path).unwrap();
        let pc_page = pc_repository
            .create_page(None, "Windows private notes")
            .unwrap();
        let mut phone_repository = Repository::open(&phone_path).unwrap();
        let phone_page = phone_repository.create_page(None, "Phone notes").unwrap();
        assert_eq!(pc_page, phone_page);
        let photo = phone.path().join("phone-photo.png");
        image::RgbImage::new(27, 18).save(&photo).unwrap();
        phone_repository
            .import_media_block(phone_page, 0, &photo, phone.path())
            .unwrap();
        let block = phone_repository.blocks(phone_page, 0, 1).unwrap()[0].id;
        let context = egui::Context::default();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let id = Key::new().unwrap();
        let secret = random::<32>().unwrap();
        let server = {
            let id = id.clone();
            let context = context.clone();
            std::thread::spawn(move || {
                let stream = listener.accept().unwrap().0;
                let (mut channel, ()) = Channel::accept(stream, |remote| {
                    assert_eq!(remote, &id);
                    Ok((secret, ()))
                })
                .unwrap();
                let broker = Broker::start().unwrap();
                let loopback: std::net::SocketAddr = broker.address.parse().unwrap();
                let local_key = broker.key.clone();
                let local_secret = broker.secret;
                let run = runner::start_remote_task(Some(context), move |events, _| {
                    let mut codex_mcp =
                        Channel::connect(TcpStream::connect(loopback)?, &local_key, &local_secret)?;
                    codex_mcp.send(&json!({
                        "id":1, "jsonrpc":"2.0", "method":"tools/call", "params": {
                            "name":"view_page_image", "arguments": {"page_id":phone_page, "block_id":block}
                        }
                    }))?;
                    let response = codex_mcp.receive::<Value>()?;
                    let image = &response["result"]["content"][1];
                    assert_eq!(image["type"], "image");
                    let data = STANDARD.decode(image["data"].as_str().unwrap()).unwrap();
                    let decoded = image::load_from_memory(&data).unwrap();
                    assert_eq!((decoded.width(), decoded.height()), (27, 18));
                    codex_mcp.send(&json!({
                        "id":2, "jsonrpc":"2.0", "method":"tools/call", "params": {
                            "name":"update_page", "arguments": {"page_id":phone_page, "title":"Updated by assistant"}
                        }
                    }))?;
                    let response = codex_mcp.receive::<Value>()?;
                    assert_eq!(response["result"]["isError"], false);
                    let _ = events.send(RunEvent::Message("Edited the phone note.".into()));
                    Ok(())
                });
                relay_stream(&mut channel, &broker.calls, &run, || Ok(true)).unwrap();
            })
        };
        let mut channel =
            Channel::connect(TcpStream::connect(address).unwrap(), &id, &secret).unwrap();
        let mut tools = ToolHost::open(&phone_path).unwrap();
        let (sender, events) = mpsc::channel();
        mobile(
            &mut channel,
            &mut tools,
            &sender,
            &AtomicBool::new(false),
            &Some(context),
        )
        .unwrap();
        server.join().unwrap();

        assert!(
            matches!(events.try_recv().unwrap(), RunEvent::ToolCall(name) if name == "view_page_image")
        );
        assert!(
            matches!(events.try_recv().unwrap(), RunEvent::ToolCall(name) if name == "update_page")
        );
        assert!(
            matches!(events.try_recv().unwrap(), RunEvent::Message(text) if text == "Edited the phone note.")
        );
        assert_eq!(
            phone_repository.page(phone_page).unwrap().title,
            "Updated by assistant"
        );
        assert_eq!(
            pc_repository.page(pc_page).unwrap().title,
            "Windows private notes"
        );
    }

    #[test]
    fn invalid_remote_model_configuration_is_rejected() {
        let mut request = AssistantRequest {
            prompt: "Summarize.".into(),
            model: "gpt-6-luna".into(),
            effort: "high".into(),
            image_sizes: Vec::new(),
        };
        assert!(request.validate().is_ok());
        request.effort = "high\nfoo=\"bar\"".into();
        assert!(request.validate().is_err());
        request.effort = "medium".into();
        request.model = "-c=mcp_servers.noteon.command".into();
        assert!(request.validate().is_err());
    }

    #[test]
    fn relay_rejects_invalid_image_data_before_starting_codex() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let id = Key::new().unwrap();
        let secret = random::<32>().unwrap();
        let bytes = vec![0; 70 * 1024];
        let request = AssistantRequest {
            prompt: "Describe the image.".into(),
            model: "gpt-6-luna".into(),
            effort: "high".into(),
            image_sizes: vec![bytes.len()],
        };
        assert!(request.validate().is_ok());
        let server = std::thread::spawn(move || {
            let stream = listener.accept().unwrap().0;
            let (mut channel, ()) = Channel::accept(stream, |_| Ok((secret, ()))).unwrap();
            host(&mut channel, request, None, || Ok(true)).unwrap();
        });
        let mut client =
            Channel::connect(TcpStream::connect(address).unwrap(), &id, &secret).unwrap();
        client
            .send_file(bytes.as_slice(), bytes.len() as u64)
            .unwrap();
        assert!(matches!(
            client.receive::<Packet>().unwrap(),
            Packet::Finished(Err(error)) if error.contains("Invalid assistant image attachment")
        ));
        server.join().unwrap();
    }
}
