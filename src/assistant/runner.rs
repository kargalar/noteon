use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use eframe::egui;
use serde_json::Value;

use crate::config;
use crate::error::{Error, Result};
use crate::storage::Repository;

const CODEX_OVERRIDE_ENV: &str = "NOTEON_CODEX_PATH";
const MCP_SERVER_NAME: &str = "noteon";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub enum RunEvent {
    SnapshotReady(PathBuf),
    Thinking,
    ToolCall(String),
    Message(String),
    Quota(super::CodexQuota),
    Finished(std::result::Result<(), String>),
}

#[derive(Clone, Debug)]
pub struct ConversationMessage {
    pub role: &'static str,
    pub text: String,
}

pub struct RunRequest {
    pub provider: super::AssistantProvider,
    pub prompt: String,
    pub system_prompt: String,
    pub history: Vec<ConversationMessage>,
    pub user_message: String,
    pub images: Vec<Vec<u8>>,
    pub data_directory: PathBuf,
    pub model: String,
    pub effort: String,
    pub api_base_url: String,
    pub api_key: String,
    pub context: Option<egui::Context>,
}

pub struct RunHandle {
    pub events: Receiver<RunEvent>,
    cancellation: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl RunHandle {
    pub(super) fn is_canceled(&self) -> bool {
        self.cancellation.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancellation.store(true, Ordering::Release);
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn repaint(context: Option<&egui::Context>) {
    if let Some(context) = context {
        context.request_repaint();
    }
}

pub(crate) fn start_remote_task(
    context: Option<egui::Context>,
    task: impl FnOnce(&Sender<RunEvent>, &AtomicBool) -> Result<()> + Send + 'static,
) -> RunHandle {
    start_task(context, move |sender, _, cancellation| {
        task(sender, cancellation)
    })
}

fn start_task(
    context: Option<egui::Context>,
    task: impl FnOnce(&Sender<RunEvent>, &Arc<Mutex<Option<Child>>>, &AtomicBool) -> Result<()>
    + Send
    + 'static,
) -> RunHandle {
    let (sender, events) = mpsc::channel();
    let child = Arc::new(Mutex::new(None));
    let shared = Arc::clone(&child);
    let cancellation = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancellation.clone();
    let builder = std::thread::Builder::new()
        .name("noteon-assistant".into())
        .spawn({
            let sender = sender.clone();
            let context = context.clone();
            move || {
                let result = task(&sender, &shared, &worker_cancel);
                let _ = sender.send(RunEvent::Finished(
                    result.map_err(|error| error.to_string()),
                ));
                repaint(context.as_ref());
            }
        });
    if let Err(error) = builder {
        let _ = sender.send(RunEvent::Finished(Err(error.to_string())));
        repaint(context.as_ref());
    }
    RunHandle {
        events,
        child,
        cancellation,
    }
}

pub fn start(request: RunRequest) -> RunHandle {
    start_task(
        request.context.clone(),
        move |sender, shared, cancellation| match request.provider {
            super::AssistantProvider::Codex => run(&request, sender, shared, cancellation, None),
            super::AssistantProvider::OpenAiApi => {
                super::openai::run(&request, sender, cancellation)
            }
        },
    )
}

pub(crate) fn start_relay(
    request: RunRequest,
    address: String,
    key: String,
    secret: String,
) -> RunHandle {
    start_task(
        request.context.clone(),
        move |sender, shared, cancellation| {
            run(
                &request,
                sender,
                shared,
                cancellation,
                Some((&address, &key, &secret)),
            )
        },
    )
}

fn run(
    request: &RunRequest,
    sender: &Sender<RunEvent>,
    shared: &Arc<Mutex<Option<Child>>>,
    cancellation: &AtomicBool,
    relay: Option<(&str, &str, &str)>,
) -> Result<()> {
    if relay.is_none() {
        let snapshot = create_snapshot(&request.data_directory)?;
        let _ = sender.send(RunEvent::SnapshotReady(snapshot));
        repaint(request.context.as_ref());
    }
    if cancellation.load(Ordering::Acquire) {
        return Err(Error::Invalid("Codex stopped.".into()));
    }
    let image_directory = stage_images(&request.images)?;
    let mut child = spawn_codex(
        request,
        relay,
        image_directory.as_ref().map(tempfile::TempDir::path),
    )?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::Invalid("Could not read Codex output.".into()))?;
    let stdin = child.stdin.take();
    {
        let mut slot = shared.lock().map_err(|_| Error::WorkerUnavailable)?;
        if cancellation.load(Ordering::Acquire) {
            let _ = child.kill();
        }
        *slot = Some(child);
    }
    if let Some(mut stdin) = stdin
        && let Err(error) = stdin.write_all(request.prompt.as_bytes())
    {
        if let Ok(mut slot) = shared.lock()
            && let Some(mut child) = slot.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        return Err(error.into());
    }
    let outcome = read_events(stdout, sender, request.context.as_ref());
    let status = wait_for_exit(shared)?;
    if let Some(quota) = outcome.thread_id.as_deref().and_then(consume_thread_quota) {
        let _ = sender.send(RunEvent::Quota(quota));
        repaint(request.context.as_ref());
    }
    match (outcome.failure, status) {
        (Some(message), _) => Err(Error::Invalid(message)),
        (None, false) => Err(Error::Invalid("Codex stopped before finishing.".into())),
        (None, true) => Ok(()),
    }
}

fn wait_for_exit(shared: &Arc<Mutex<Option<Child>>>) -> Result<bool> {
    loop {
        {
            let mut guard = shared.lock().map_err(|_| Error::WorkerUnavailable)?;
            let Some(child) = guard.as_mut() else {
                return Ok(false);
            };
            if let Some(status) = child.try_wait()? {
                *guard = None;
                return Ok(status.success());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

pub(crate) fn create_snapshot(data_directory: &Path) -> Result<PathBuf> {
    let directory = data_directory.join("ai-snapshots");
    std::fs::create_dir_all(&directory)?;
    let key = hex::encode(crate::sync::random::<8>()?);
    let path = directory.join(format!("before-{key}.sqlite"));
    Repository::open(&data_directory.join(config::DATABASE_FILE))?
        .backup_assistant_snapshot(&path, data_directory)?;
    Ok(path)
}

pub(super) fn snapshot_path(directory: &Path, file: &str) -> Option<PathBuf> {
    let key = file.strip_prefix("before-")?.strip_suffix(".sqlite")?;
    (key.len() == 16 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| directory.join("ai-snapshots").join(file))
}

pub(super) fn discard_snapshot(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(path.with_extension("media"));
}

fn stage_images(images: &[Vec<u8>]) -> Result<Option<tempfile::TempDir>> {
    if images.is_empty() {
        return Ok(None);
    }
    let directory = tempfile::Builder::new()
        .prefix("noteon-images-")
        .tempdir()?;
    for (index, image) in images.iter().enumerate() {
        std::fs::write(image_path(directory.path(), index), image)?;
    }
    Ok(Some(directory))
}

fn image_path(directory: &Path, index: usize) -> PathBuf {
    directory.join(format!("image-{index}.jpg"))
}

fn spawn_codex(
    request: &RunRequest,
    relay: Option<(&str, &str, &str)>,
    image_directory: Option<&Path>,
) -> Result<Child> {
    let executable = std::env::current_exe()?;
    let mut command = Command::new(locate_codex());
    command
        .args([
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--ignore-user-config",
        ])
        .args(["--ignore-rules", "-s", "read-only"])
        .args(["--disable", "apps", "--disable", "plugins"])
        .arg("-C")
        .arg(&request.data_directory)
        .args(config_overrides(
            &executable,
            &request.data_directory,
            relay,
        ));
    if relay.is_some() {
        command.args([
            "--disable",
            "shell_tool",
            "--disable",
            "unified_exec",
            "--disable",
            "in_app_browser",
            "--disable",
            "in_app_local_automation",
            "-c",
            "web_search=\"disabled\"",
        ]);
    }
    let model = if request.model.trim().is_empty() {
        super::DEFAULT_MODEL
    } else {
        request.model.trim()
    };
    let effort = if request.effort.trim().is_empty() {
        super::DEFAULT_EFFORT
    } else {
        request.effort.trim()
    };
    command
        .args(["-m", model])
        .args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
    if let Some(directory) = image_directory {
        for index in 0..request.images.len() {
            command.arg("--image").arg(image_path(directory, index));
        }
        // --image accepts multiple values. End its options before the stdin prompt.
        command.arg("--");
    }
    command
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().map_err(|error| {
        Error::Invalid(format!(
            "Could not start Codex ({error}). Install it with `npm i -g @openai/codex` and run `codex login`."
        ))
    })
}

fn config_overrides(
    executable: &Path,
    data_directory: &Path,
    relay: Option<(&str, &str, &str)>,
) -> Vec<String> {
    let server = format!("mcp_servers.{MCP_SERVER_NAME}");
    let (argument, environment) = match relay {
        Some((address, key, secret)) => (
            crate::sync::ASSISTANT_RELAY_FLAG,
            format!(
                "{{ NOTEON_RELAY_ADDRESS = '{address}', NOTEON_RELAY_KEY = '{key}', NOTEON_RELAY_SECRET = '{secret}' }}"
            ),
        ),
        None => (
            super::MCP_FLAG,
            format!("{{ NOTEON_DATA_DIR = {} }}", toml_literal(data_directory)),
        ),
    };
    let settings: Vec<(String, String)> = vec![
        ("approval_policy".into(), "\"never\"".into()),
        (format!("{server}.command"), toml_literal(executable)),
        (format!("{server}.args"), format!("[\"{argument}\"]")),
        (format!("{server}.env"), environment),
        (format!("{server}.startup_timeout_sec"), "30".into()),
        (
            format!("{server}.default_tools_approval_mode"),
            "\"approve\"".into(),
        ),
    ];
    settings
        .into_iter()
        .flat_map(|(key, value)| ["-c".to_string(), format!("{key}={value}")])
        .collect()
}
fn toml_literal(path: &Path) -> String {
    format!("'{}'", path.display())
}

pub fn locate_codex() -> PathBuf {
    if let Some(path) = std::env::var_os(CODEX_OVERRIDE_ENV) {
        return PathBuf::from(path);
    }
    if let Some(desktop) = find_desktop_codex() {
        return desktop;
    }
    let directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    for directory in &directories {
        let direct = directory.join("codex.exe");
        if direct.is_file() {
            return direct;
        }
        if let Some(native) = find_npm_native(directory) {
            return native;
        }
    }
    PathBuf::from("codex")
}

fn find_desktop_codex() -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    let bin_root = PathBuf::from(local_app_data).join("OpenAI/Codex/bin");
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(bin_root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let binary = entry.path().join("codex.exe");
            let modified = binary.metadata().ok()?.modified().ok()?;
            Some((modified, binary))
        })
        .collect();
    candidates.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    candidates.into_iter().map(|(_, path)| path).next()
}

fn find_npm_native(npm_directory: &Path) -> Option<PathBuf> {
    let scoped = npm_directory.join("node_modules/@openai/codex/node_modules/@openai");
    std::fs::read_dir(scoped)
        .ok()?
        .flatten()
        .find_map(|package| {
            let vendor = package.path().join("vendor");
            std::fs::read_dir(vendor)
                .ok()?
                .flatten()
                .find_map(|target| {
                    let binary = target.path().join("bin/codex.exe");
                    binary.is_file().then_some(binary)
                })
        })
}

struct StreamOutcome {
    failure: Option<String>,
    thread_id: Option<String>,
}

fn read_events(
    stdout: impl std::io::Read,
    sender: &Sender<RunEvent>,
    context: Option<&egui::Context>,
) -> StreamOutcome {
    let mut outcome = StreamOutcome {
        failure: None,
        thread_id: None,
    };
    for line in BufReader::new(stdout)
        .lines()
        .map_while(std::result::Result::ok)
    {
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if event.get("type").and_then(Value::as_str) == Some("thread.started")
            && let Some(id) = event.get("thread_id").and_then(Value::as_str)
        {
            outcome.thread_id = Some(id.to_string());
        }
        if let Some(message) = failure_message(&event) {
            outcome.failure = Some(message);
        }
        if let Some(run_event) = translate_event(&event) {
            let _ = sender.send(run_event);
            repaint(context);
        }
    }
    outcome
}

pub fn read_latest_quota() -> Option<super::CodexQuota> {
    let sessions = codex_sessions_dir()?;
    let mut files = collect_jsonl_files(&sessions);
    files.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    files
        .into_iter()
        .take(5)
        .find_map(|(_, path)| parse_quota_from_file(&path))
}

fn consume_thread_quota(thread_id: &str) -> Option<super::CodexQuota> {
    let sessions = codex_sessions_dir()?;
    let path = collect_jsonl_files(&sessions)
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(thread_id))
        })?;
    let quota = parse_quota_from_file(&path);
    let _ = std::fs::remove_file(path);
    quota
}

fn codex_sessions_dir() -> Option<PathBuf> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|dir| PathBuf::from(dir).join(".codex"))
        })?;
    Some(home.join("sessions"))
}

fn collect_jsonl_files(root: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                && let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
            {
                out.push((modified, path));
            }
        }
    }
    out
}

fn parse_quota_from_file(path: &Path) -> Option<super::CodexQuota> {
    let content = std::fs::read_to_string(path).ok()?;
    content
        .lines()
        .rev()
        .find(|line| line.contains("\"rate_limits\""))
        .and_then(parse_quota_line)
}

fn parse_quota_line(line: &str) -> Option<super::CodexQuota> {
    let value: Value = serde_json::from_str(line).ok()?;
    let limits = value.pointer("/payload/rate_limits")?;
    let primary = limits.get("primary")?;
    let used = primary.get("used_percent")?.as_f64()? as f32;
    let resets_at = primary.get("resets_at").and_then(Value::as_i64);
    let plan_type = limits
        .get("plan_type")
        .and_then(Value::as_str)
        .map(String::from);
    Some(super::CodexQuota {
        remaining_percent: (100.0 - used).clamp(0.0, 100.0),
        resets_at,
        plan_type,
    })
}

fn failure_message(event: &Value) -> Option<String> {
    if event.get("type")?.as_str()? != "turn.failed" {
        return None;
    }
    let raw = event.pointer("/error/message")?.as_str()?;
    let readable = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| value.pointer("/error/message")?.as_str().map(String::from));
    Some(readable.unwrap_or_else(|| raw.to_string()))
}

fn translate_event(event: &Value) -> Option<RunEvent> {
    let kind = event.get("type")?.as_str()?;
    let item = event.get("item")?;
    let item_kind = item.get("type")?.as_str()?;
    match (kind, item_kind) {
        ("item.completed", "agent_message") => {
            Some(RunEvent::Message(item.get("text")?.as_str()?.to_string()))
        }
        ("item.started", "mcp_tool_call") => {
            if item.get("server").and_then(Value::as_str) == Some(MCP_SERVER_NAME) {
                Some(RunEvent::ToolCall(item.get("tool")?.as_str()?.to_string()))
            } else {
                None
            }
        }
        ("item.started" | "item.completed", "reasoning") => Some(RunEvent::Thinking),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_agent_messages_and_tool_calls() {
        let message = json!({ "type": "item.completed", "item": { "type": "agent_message", "text": "Tamam" } });
        assert!(
            matches!(translate_event(&message), Some(RunEvent::Message(text)) if text == "Tamam")
        );
        let call = json!({ "type": "item.started", "item": { "type": "mcp_tool_call", "server": "noteon", "tool": "add_rows" } });
        assert!(
            matches!(translate_event(&call), Some(RunEvent::ToolCall(name)) if name == "add_rows")
        );
    }

    #[test]
    fn extracts_readable_failure() {
        let event = json!({ "type": "turn.failed", "error": { "message": "{\"error\":{\"message\":\"nope\"}}" } });
        assert_eq!(failure_message(&event).as_deref(), Some("nope"));
    }

    #[test]
    fn parses_quota_from_rollout_event() {
        let line = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"plus","primary":{"used_percent":94.0,"resets_at":1793603402}}}}"#;
        let quota = parse_quota_line(line).unwrap();
        assert_eq!(quota.remaining_percent, 6.0);
        assert_eq!(quota.resets_at, Some(1793603402));
        assert_eq!(quota.plan_type.as_deref(), Some("plus"));
    }
}
