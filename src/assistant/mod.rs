pub(crate) mod attachments;
mod history;
pub mod mcp;
pub mod openai;
pub mod runner;
mod schema;
pub mod tools;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::domain::model::PageId;
use attachments::{Attachments, ImagePreview};
use history::{Chat, ChatHistory, Checkpoint};
use runner::{RunEvent, RunHandle, RunRequest};

pub const MCP_FLAG: &str = "--mcp";
const SETTINGS_FILE: &str = "assistant.json";
const HISTORY_LIMIT: usize = 12;
const LIVE_REFRESH_INTERVAL: Duration = Duration::from_millis(2000);
const READ_ONLY_TOOLS: [&str; 6] = [
    "list_pages",
    "search_notes",
    "read_page",
    "get_database",
    "list_page_images",
    "view_page_image",
];
pub const DEFAULT_MODEL: &str = "gpt-6-luna";
pub const DEFAULT_EFFORT: &str = "high";
pub const EFFORT_LEVELS: [&str; 3] = ["low", "medium", "high"];
pub const DEFAULT_API_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_API_MODEL: &str = "gpt-4o";
pub const API_MODEL_PRESETS: [&str; 4] = ["gpt-4o", "gpt-4o-mini", "gpt-4.1", "o4-mini"];

const SYSTEM_PREAMBLE: &str = "You are the Noteon Assistant, built into the user's local notes app Noteon. \
Use ONLY the `noteon` MCP tools to read and change the workspace (pages, blocks, tables/databases). \
Do not run shell commands and do not touch files directly. \
Reply in the user's language (Turkish if unsure) and keep answers short. \
Workflow: look things up first (list_pages / search_notes / read_page / get_database), then act with bulk tools \
(add_rows, update_rows, insert_content, update_blocks) instead of many single calls, and finally say briefly what you changed. \
Use list_page_images and view_page_image to inspect actual page images and covers whenever they are relevant to the request. \
Blocks of kind `subpage_link` represent subpages: never delete them unless the user asks. \
'This page' / 'bu sayfa' means the active page given below. A 'table' means a database: \
use create_database with inline_in_page_id to put one inside the active page. \
Act directly on workspace changes the user explicitly requests. Ask for clarification when the request is ambiguous.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Role {
    User,
    Assistant,
    Activity,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum TaskOutcome {
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ChatMessage {
    pub role: Role,
    pub text: String,
    pub(crate) images: Vec<ImagePreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<u64>,
    #[serde(default)]
    pub(crate) reverted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<TaskOutcome>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantProvider {
    #[default]
    Codex,
    OpenAiApi,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AssistantSettings {
    pub provider: AssistantProvider,
    pub model: String,
    pub effort: String,
    pub api_base_url: String,
    pub api_key: String,
    pub api_model: String,
}

impl Default for AssistantSettings {
    fn default() -> Self {
        Self {
            provider: AssistantProvider::Codex,
            model: DEFAULT_MODEL.to_string(),
            effort: DEFAULT_EFFORT.to_string(),
            api_base_url: DEFAULT_API_BASE_URL.to_string(),
            api_key: String::new(),
            api_model: DEFAULT_API_MODEL.to_string(),
        }
    }
}

impl AssistantSettings {
    pub fn effective_api_base_url(&self) -> &str {
        let trimmed = self.api_base_url.trim();
        if trimmed.is_empty() {
            DEFAULT_API_BASE_URL
        } else {
            trimmed
        }
    }

    pub fn effective_api_model(&self) -> &str {
        let trimmed = self.api_model.trim();
        if trimmed.is_empty() {
            DEFAULT_API_MODEL
        } else {
            trimmed
        }
    }

    pub fn requires_api_key(&self) -> bool {
        self.provider == AssistantProvider::OpenAiApi
            && self.api_key.trim().is_empty()
            && self
                .effective_api_base_url()
                .to_ascii_lowercase()
                .contains("api.openai.com")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodexQuota {
    pub remaining_percent: f32,
    pub resets_at: Option<i64>,
    pub plan_type: Option<String>,
}

impl CodexQuota {
    pub fn compact_label(&self) -> String {
        let remaining = self.remaining_percent.round().clamp(0.0, 100.0) as u32;
        match self.reset_countdown() {
            Some(countdown) => format!("Codex {remaining}% left · resets in {countdown}"),
            None => format!("Codex {remaining}% left"),
        }
    }

    fn reset_countdown(&self) -> Option<String> {
        let resets_at = self.resets_at?;
        let now = chrono::Utc::now().timestamp();
        let remaining_secs = (resets_at - now).max(0);
        let days = remaining_secs / 86_400;
        let hours = (remaining_secs % 86_400) / 3600;
        let minutes = (remaining_secs % 3600) / 60;
        if days > 0 {
            Some(format!("{days}d {hours}h"))
        } else if hours > 0 {
            Some(format!("{hours}h {minutes}m"))
        } else {
            Some(format!("{minutes}m"))
        }
    }
}

#[derive(Clone, Debug)]
pub struct PageContext {
    pub id: PageId,
    pub title: String,
    pub is_database: bool,
}

struct QueuedRequest {
    chat: usize,
    message: ChatMessage,
    images: Vec<Vec<u8>>,
    page: Option<PageContext>,
    settings: AssistantSettings,
}

struct RunningChat {
    chat: usize,
    turn: u64,
    handle: RunHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoTarget {
    Latest,
    Message { chat: usize, index: usize },
}

struct PendingUndo {
    target: UndoTarget,
    turn: u64,
    path: PathBuf,
    started: bool,
}

#[derive(Default)]
pub struct Assistant {
    pub open: bool,
    pub settings_open: bool,
    pub focus_input: bool,
    pub(crate) show_api_key: bool,
    pub(crate) chats_open: bool,
    pub settings: AssistantSettings,
    pub quota: Option<CodexQuota>,
    history: ChatHistory,
    history_dirty: bool,
    history_retry_at: Option<Instant>,
    queue: VecDeque<QueuedRequest>,
    running: Option<RunningChat>,
    undo: Option<PendingUndo>,
    retired_snapshots: Vec<String>,
    changed_data: bool,
    pending_refresh: bool,
    last_refresh: Option<Instant>,
}

impl Assistant {
    pub fn load(data_directory: &Path) -> Self {
        let mut settings: AssistantSettings =
            std::fs::read_to_string(data_directory.join(SETTINGS_FILE))
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
        if settings.model.trim().is_empty() {
            settings.model = DEFAULT_MODEL.to_string();
        }
        if settings.effort.trim().is_empty() {
            settings.effort = DEFAULT_EFFORT.to_string();
        }
        if settings.api_base_url.trim().is_empty() {
            settings.api_base_url = DEFAULT_API_BASE_URL.to_string();
        }
        if settings.api_model.trim().is_empty() {
            settings.api_model = DEFAULT_API_MODEL.to_string();
        }
        Self {
            settings,
            quota: runner::read_latest_quota(),
            history: ChatHistory::load(data_directory),
            ..Self::default()
        }
    }

    pub fn save_settings(&self, data_directory: &Path) {
        if let Ok(raw) = serde_json::to_string_pretty(&self.settings) {
            let _ = std::fs::write(data_directory.join(SETTINGS_FILE), raw);
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub(crate) fn current(&self) -> usize {
        self.history.selected
    }

    pub(crate) fn chat(&self) -> &Chat {
        &self.history.chats[self.current()]
    }

    pub(crate) fn chat_mut(&mut self) -> &mut Chat {
        &mut self.history.chats[self.history.selected]
    }

    pub(crate) fn chats(&self) -> &[Chat] {
        &self.history.chats
    }

    pub(crate) fn chat_title(&self, index: usize) -> &str {
        let first_message = self.history.chats[index]
            .messages
            .iter()
            .find(|message| message.role == Role::User)
            .or_else(|| {
                self.queue
                    .iter()
                    .find(|request| request.chat == index)
                    .map(|request| &request.message)
            });
        match first_message {
            Some(message) if message.text.is_empty() => "Image chat",
            Some(message) => message.text.lines().next().unwrap_or("New chat"),
            None => "New chat",
        }
    }

    pub(crate) fn select_chat(&mut self, index: usize) {
        if self.current() != index && index < self.history.chats.len() {
            self.history.selected = index;
            self.focus_input = false;
            self.history_dirty = true;
        }
    }

    pub(crate) fn new_chat(&mut self) {
        let chat = self.chat();
        if !chat.messages.is_empty()
            || !chat.input.trim().is_empty()
            || !chat.attachments.is_empty()
            || chat.attachments.is_loading()
            || self.chat_is_queued(self.current())
        {
            let index = self.history.chats.len();
            self.history.chats.push(Chat::default());
            self.select_chat(index);
        }
        self.focus_input = true;
    }

    pub(crate) fn mark_current_read(&mut self) {
        if std::mem::take(&mut self.chat_mut().unread) {
            self.history_dirty = true;
        }
    }

    pub(crate) fn has_unread(&self) -> bool {
        self.history.chats.iter().any(|chat| chat.unread)
    }

    pub(crate) fn chat_is_running(&self, index: usize) -> bool {
        self.running.as_ref().is_some_and(|run| run.chat == index)
    }

    pub(crate) fn chat_is_queued(&self, index: usize) -> bool {
        self.queue.iter().any(|request| request.chat == index)
    }

    pub(crate) fn save_history(&mut self, directory: &Path) -> crate::error::Result<()> {
        if !self.history_dirty
            || self
                .history_retry_at
                .is_some_and(|retry| Instant::now() < retry)
        {
            return Ok(());
        }
        let result = self.history.save(directory);
        self.history_dirty = result.is_err();
        self.history_retry_at = self
            .history_dirty
            .then(|| Instant::now() + Duration::from_secs(2));
        if result.is_ok() {
            for file in self.retired_snapshots.drain(..) {
                if let Some(path) = runner::snapshot_path(directory, &file) {
                    runner::discard_snapshot(&path);
                }
            }
        }
        result
    }

    pub fn can_submit(&self) -> bool {
        let chat = self.chat();
        self.undo.is_none()
            && !chat.attachments.is_loading()
            && (!chat.input.trim().is_empty() || !chat.attachments.is_empty())
    }

    pub(crate) fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(crate) fn queued_messages(&self) -> impl Iterator<Item = &ChatMessage> {
        self.queue
            .iter()
            .filter(|request| request.chat == self.current())
            .map(|request| &request.message)
    }

    pub(crate) fn remove_queued(&mut self, index: usize) {
        if let Some((index, _)) = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, request)| request.chat == self.current())
            .nth(index)
        {
            self.queue.remove(index);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.can_undo_target(UndoTarget::Latest)
    }

    pub(crate) fn can_undo_target(&self, target: UndoTarget) -> bool {
        self.undo.is_none() && !self.is_running() && self.checkpoint(target).is_some()
    }

    pub(crate) fn has_checkpoint(&self, target: UndoTarget) -> bool {
        self.checkpoint(target).is_some()
    }

    fn checkpoint(&self, target: UndoTarget) -> Option<&Checkpoint> {
        match target {
            UndoTarget::Latest => self
                .history
                .checkpoints
                .iter()
                .rev()
                .find(|entry| entry.changed),
            UndoTarget::Message { chat, index } => {
                let turn = self.history.chats.get(chat)?.messages.get(index)?.turn?;
                self.history
                    .checkpoints
                    .binary_search_by_key(&turn, |entry| entry.turn)
                    .ok()
                    .map(|index| &self.history.checkpoints[index])
            }
        }
    }

    pub(crate) fn queue_undo(
        &mut self,
        target: UndoTarget,
        directory: &Path,
    ) -> crate::error::Result<()> {
        let checkpoint = self
            .checkpoint(target)
            .filter(|_| !self.is_running() && self.undo.is_none());
        let pending = checkpoint
            .and_then(|entry| {
                let path = runner::snapshot_path(directory, &entry.file)?;
                path.is_file().then_some(PendingUndo {
                    target,
                    turn: entry.turn,
                    path,
                    started: false,
                })
            })
            .ok_or_else(|| {
                crate::error::Error::Invalid("This assistant restore point is unavailable.".into())
            })?;
        self.undo = Some(pending);
        Ok(())
    }

    pub(crate) fn undo_pending(&self) -> bool {
        self.undo.is_some()
    }

    pub(crate) fn start_undo(&mut self) -> Option<PathBuf> {
        let undo = self.undo.as_mut().filter(|undo| !undo.started)?;
        undo.started = true;
        Some(undo.path.clone())
    }

    pub(crate) fn finish_undo(&mut self, succeeded: bool) {
        let Some(undo) = self.undo.take().filter(|_| succeeded) else {
            return;
        };
        if let UndoTarget::Message { chat, index } = undo.target {
            self.history.chats[chat].messages.truncate(index + 1);
            self.history.chats[chat].messages[index].reverted = true;
            self.history.chats[chat].unread = false;
            self.queue.retain(|request| request.chat != chat);
        }
        self.history.checkpoints.retain_mut(|checkpoint| {
            if checkpoint.turn > undo.turn {
                self.retired_snapshots.push(checkpoint.file.clone());
                return false;
            }
            if checkpoint.turn == undo.turn {
                checkpoint.changed = false;
            }
            true
        });
        self.history_dirty = true;
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.focus_input = self.open;
    }

    pub fn clear(&mut self) {
        let selected = self.current();
        if self.undo.is_none() && !self.chat_is_running(selected) {
            self.chat_mut().messages.clear();
            self.chat_mut().unread = false;
            self.queue.retain(|request| request.chat != selected);
            self.history_dirty = true;
        }
    }

    pub fn cancel(&self) {
        if let Some(run) = &self.running
            && run.chat == self.current()
        {
            run.handle.cancel();
        }
    }

    pub(crate) fn enqueue(&mut self, page: Option<PageContext>) {
        if !self.can_submit() {
            return;
        }
        let index = self.current();
        let chat = self.chat_mut();
        let (previews, images) = chat.attachments.take();
        let text = std::mem::take(&mut chat.input).trim().to_owned();
        self.queue.push_back(QueuedRequest {
            chat: index,
            message: ChatMessage {
                role: Role::User,
                text,
                images: previews,
                turn: None,
                reverted: false,
                outcome: None,
            },
            images,
            page,
            settings: self.settings.clone(),
        });
    }

    pub(crate) fn start_next(
        &mut self,
        context: &egui::Context,
        data_directory: &Path,
        start: impl FnOnce(RunRequest) -> RunHandle,
    ) {
        if self.is_running() || self.undo_pending() {
            return;
        }
        let Some(QueuedRequest {
            chat,
            mut message,
            images,
            page,
            settings,
        }) = self.queue.pop_front()
        else {
            return;
        };
        let request_text = if message.text.is_empty() {
            "Please describe the attached images."
        } else {
            &message.text
        };
        let system_prompt = build_system_prompt(page.as_ref());
        let conversation = build_conversation(&self.history.chats[chat].messages);
        let user_message = request_text.to_owned();
        let mut prompt = build_prompt(
            &self.history.chats[chat].messages,
            request_text,
            page.as_ref(),
        );
        if !images.is_empty() {
            prompt.push_str("The attached images belong to the latest user message.\n");
        }
        self.history.last_turn += 1;
        let turn = self.history.last_turn;
        message.turn = Some(turn);
        self.history.chats[chat].messages.push(message);
        self.history_dirty = true;
        self.changed_data = false;
        let model = match settings.provider {
            AssistantProvider::Codex => settings.model,
            AssistantProvider::OpenAiApi => settings.effective_api_model().to_owned(),
        };
        let handle = start(RunRequest {
            provider: settings.provider,
            prompt,
            system_prompt,
            history: conversation,
            user_message,
            images,
            data_directory: data_directory.to_path_buf(),
            model,
            effort: settings.effort,
            api_base_url: settings.api_base_url,
            api_key: settings.api_key,
            context: Some(context.clone()),
        });
        self.running = Some(RunningChat { chat, turn, handle });
    }

    pub fn note(&mut self, role: Role, text: impl Into<String>) {
        self.note_in(self.current(), role, text.into());
    }

    fn note_in(&mut self, index: usize, role: Role, text: String) {
        let chat = &mut self.history.chats[index];
        chat.messages.push(ChatMessage {
            role,
            text,
            images: Vec::new(),
            turn: None,
            reverted: false,
            outcome: None,
        });
        if matches!(role, Role::Assistant | Role::Error) {
            chat.unread = true;
            self.history_dirty = true;
        }
    }

    /// Drains runner events; returns true when the app should reload workspace data.
    pub fn poll(&mut self) -> bool {
        for chat in &mut self.history.chats {
            chat.attachments.poll();
        }
        let Some(run) = &self.running else {
            return false;
        };
        let chat = run.chat;
        let turn = run.turn;
        let mut events = Vec::new();
        loop {
            match run.handle.events.try_recv() {
                Ok(event) => events.push(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !matches!(events.last(), Some(RunEvent::Finished(_))) {
                        events.push(RunEvent::Finished(Err(
                            "The assistant stopped before replying.".into(),
                        )));
                    }
                    break;
                }
            }
        }
        let mut finished = false;
        for event in events {
            finished |= self.apply_event(chat, turn, event);
        }
        if finished {
            self.running = None;
            self.pending_refresh = false;
            self.history_dirty = true;
            return true;
        }
        self.live_refresh_due()
    }

    fn live_refresh_due(&mut self) -> bool {
        let due = self.pending_refresh
            && self
                .last_refresh
                .is_none_or(|time| time.elapsed() >= LIVE_REFRESH_INTERVAL);
        if due {
            self.pending_refresh = false;
            self.last_refresh = Some(Instant::now());
        }
        due
    }

    fn apply_event(&mut self, chat: usize, turn: u64, event: RunEvent) -> bool {
        match event {
            RunEvent::SnapshotReady(path) => {
                if let Some(file) = path.file_name().and_then(|name| name.to_str()) {
                    self.history.checkpoints.push(Checkpoint {
                        turn,
                        file: file.to_owned(),
                        changed: false,
                    });
                    self.history_dirty = true;
                }
            }
            RunEvent::Thinking => {}
            RunEvent::ToolCall(name) => self.record_tool_call(chat, &name),
            RunEvent::Message(text) => self.note_in(chat, Role::Assistant, text),
            RunEvent::Quota(quota) => self.quota = Some(quota),
            RunEvent::Finished(result) => {
                self.finish_run(chat, turn, result);
                if self.quota.is_none()
                    && let Some(quota) = runner::read_latest_quota()
                {
                    self.quota = Some(quota);
                }
                return true;
            }
        }
        false
    }

    fn record_tool_call(&mut self, chat: usize, name: &str) {
        if !READ_ONLY_TOOLS.contains(&name) {
            self.changed_data = true;
            self.pending_refresh = true;
        }
        self.note_in(chat, Role::Activity, describe_tool(name));
    }

    fn finish_run(&mut self, chat: usize, turn: u64, result: Result<(), String>) {
        let outcome = if self
            .running
            .as_ref()
            .is_some_and(|run| run.handle.is_canceled())
        {
            TaskOutcome::Stopped
        } else {
            match result {
                Ok(()) => TaskOutcome::Completed,
                Err(message) => {
                    self.note_in(chat, Role::Error, message);
                    TaskOutcome::Failed
                }
            }
        };
        let chat = &mut self.history.chats[chat];
        if let Some(message) = chat
            .messages
            .iter_mut()
            .rev()
            .find(|message| message.turn == Some(turn))
        {
            message.outcome = Some(outcome);
            chat.unread = true;
        }
        if let Some(checkpoint) = self
            .history
            .checkpoints
            .last_mut()
            .filter(|entry| entry.turn == turn)
        {
            checkpoint.changed = self.changed_data;
        }
    }
}

fn build_system_prompt(page: Option<&PageContext>) -> String {
    let mut prompt = String::from(SYSTEM_PREAMBLE);
    prompt.push_str("\n\n");
    match page {
        Some(page) => prompt.push_str(&format!(
            "Active page: id={} title={:?} is_database={}\n",
            page.id, page.title, page.is_database
        )),
        None => prompt.push_str("Active page: none\n"),
    }
    prompt
}

fn build_conversation(history: &[ChatMessage]) -> Vec<runner::ConversationMessage> {
    let recent: Vec<&ChatMessage> = history
        .iter()
        .filter(|message| !message.reverted && matches!(message.role, Role::User | Role::Assistant))
        .collect();
    let skip = recent.len().saturating_sub(HISTORY_LIMIT);
    recent
        .into_iter()
        .skip(skip)
        .map(|message| {
            let role = if message.role == Role::User {
                "user"
            } else {
                "assistant"
            };
            let mut text = message.text.clone();
            if !message.images.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&format!("[{} image attachment(s)]", message.images.len()));
            }
            runner::ConversationMessage { role, text }
        })
        .collect()
}

fn build_prompt(history: &[ChatMessage], request: &str, page: Option<&PageContext>) -> String {
    let mut prompt = build_system_prompt(page);
    let recent: Vec<&ChatMessage> = history
        .iter()
        .filter(|message| !message.reverted && matches!(message.role, Role::User | Role::Assistant))
        .collect();
    let skip = recent.len().saturating_sub(HISTORY_LIMIT);
    for message in recent.into_iter().skip(skip) {
        let speaker = if message.role == Role::User {
            "User"
        } else {
            "Assistant"
        };
        prompt.push_str(&format!("\n{speaker}: {}", message.text));
        if !message.images.is_empty() {
            prompt.push_str(&format!(" [{} image attachment(s)]", message.images.len()));
        }
        prompt.push('\n');
    }
    prompt.push_str(&format!("\nUser: {request}\n"));
    prompt
}

fn describe_tool(name: &str) -> String {
    let label = match name {
        "list_pages" => "Browsing pages",
        "search_notes" => "Searching notes",
        "read_page" => "Reading a page",
        "list_page_images" => "Finding page images",
        "view_page_image" => "Viewing a page image",
        "get_database" => "Reading a table",
        "create_page" => "Creating a page",
        "update_page" => "Updating a page",
        "set_page_cover_image" => "Updating a page cover",
        "move_page" => "Moving a page",
        "trash_pages" => "Moving pages to trash",
        "restore_pages" => "Restoring pages",
        "duplicate_page" => "Duplicating a page",
        "insert_content" => "Writing content",
        "replace_page_content" => "Rewriting a page",
        "update_blocks" => "Editing blocks",
        "delete_blocks" => "Deleting blocks",
        "move_block" => "Moving a block",
        "set_page_property" => "Setting a page property",
        "create_database" => "Creating a table",
        "add_property" | "update_property" | "delete_property" => "Editing table columns",
        "add_rows" => "Adding rows",
        "update_rows" => "Updating rows",
        "set_database_view" => "Changing table view",
        other => other,
    };
    label.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_chats_keeps_work_separate_and_saves_unread_replies() {
        let directory = tempfile::tempdir().unwrap();
        let context = egui::Context::default();
        let mut assistant = Assistant {
            quota: Some(CodexQuota {
                remaining_percent: 100.0,
                resets_at: None,
                plan_type: None,
            }),
            ..Assistant::default()
        };
        assistant.chat_mut().input = "First chat request".into();
        assistant.enqueue(None);
        let (release, wait) = std::sync::mpsc::channel();
        assistant.start_next(&context, directory.path(), |request| {
            runner::start_remote_task(request.context, move |events, _| {
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let _ = events.send(RunEvent::Message("First chat reply".into()));
                Ok(())
            })
        });
        assistant.chat_mut().input = "First chat unsent draft".into();
        assistant.new_chat();
        assert_eq!(assistant.current(), 1);
        assert!(assistant.chat_is_running(0));
        assert!(!assistant.chat_is_running(1));
        assert!(assistant.chat().input.is_empty());
        assistant.chat_mut().input = "Second chat request".into();
        assistant.enqueue(None);
        assert!(assistant.chat_is_queued(1));
        assert_eq!(assistant.chat_title(1), "Second chat request");

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while assistant.is_running() {
            assert!(Instant::now() < deadline, "Assistant did not finish");
            assistant.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(assistant.chats()[0].unread);
        assert!(assistant.chat().messages.is_empty());
        assistant.save_history(directory.path()).unwrap();
        let saved = ChatHistory::load(directory.path());
        assert_eq!(saved.selected, 1);
        assert_eq!(saved.chats[0].messages[1].text, "First chat reply");
        assert_eq!(
            saved.chats[0].latest_outcome(),
            Some(TaskOutcome::Completed)
        );
        assert!(saved.chats[0].unread);

        assistant.select_chat(0);
        assistant.mark_current_read();
        assert_eq!(assistant.chat().input, "First chat unsent draft");
        assert!(!assistant.has_unread());
        assistant.start_next(&context, directory.path(), |request| {
            assert!(request.prompt.ends_with("User: Second chat request\n"));
            assert!(!request.prompt.contains("First chat"));
            runner::start_remote_task(request.context, |_, _| Ok(()))
        });
        assert!(assistant.chat_is_running(1));
        assert_eq!(assistant.chats()[1].messages[0].text, "Second chat request");
        assistant.save_history(directory.path()).unwrap();
        assert!(!ChatHistory::load(directory.path()).chats[0].unread);
    }

    #[test]
    fn intermediate_reply_stays_active_and_a_canceled_run_is_stopped() {
        let context = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        let mut assistant = Assistant {
            quota: Some(CodexQuota {
                remaining_percent: 100.0,
                resets_at: None,
                plan_type: None,
            }),
            ..Assistant::default()
        };
        assistant.chat_mut().input = "Check my notes".into();
        assistant.enqueue(None);
        let (release, wait) = std::sync::mpsc::channel();
        assistant.start_next(&context, directory.path(), |request| {
            runner::start_remote_task(request.context, move |events, _| {
                let _ = events.send(RunEvent::Message("Still checking…".into()));
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(())
            })
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while assistant.chat().messages.len() < 2 {
            assert!(Instant::now() < deadline);
            assistant.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(assistant.chat_is_running(0));
        assert_eq!(assistant.chat().latest_outcome(), None);
        assistant.cancel();
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while assistant.is_running() {
            assert!(Instant::now() < deadline);
            assistant.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            assistant.chat().latest_outcome(),
            Some(TaskOutcome::Stopped)
        );
    }

    #[test]
    fn prompt_contains_active_page_and_recent_history() {
        let history = vec![
            ChatMessage {
                role: Role::User,
                text: "selam".into(),
                images: Vec::new(),
                turn: None,
                reverted: false,
                outcome: None,
            },
            ChatMessage {
                role: Role::Activity,
                text: "Reading a page".into(),
                images: Vec::new(),
                turn: None,
                reverted: false,
                outcome: None,
            },
            ChatMessage {
                role: Role::Assistant,
                text: "merhaba".into(),
                images: Vec::new(),
                turn: None,
                reverted: false,
                outcome: None,
            },
        ];
        let page = PageContext {
            id: 7,
            title: "Plan".into(),
            is_database: false,
        };
        let prompt = build_prompt(&history, "tablo ekle", Some(&page));
        assert!(prompt.contains("id=7"));
        assert!(prompt.contains("User: selam"));
        assert!(!prompt.contains("Reading a page"));
        assert!(prompt.ends_with("User: tablo ekle\n"));
    }

    #[test]
    fn message_undo_restores_workspace_and_only_trims_the_selected_chat_on_success() {
        use crate::storage::Repository;

        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join(crate::config::DATABASE_FILE);
        let mut repository = Repository::open(&database).unwrap();
        let before = repository.create_page(None, "Before").unwrap();
        let source = directory.path().join("image.png");
        image::RgbImage::new(4, 6).save(&source).unwrap();
        repository
            .import_media_block(before, 0, &source, directory.path())
            .unwrap();
        let attachment = PathBuf::from(&repository.blocks(before, 0, 1).unwrap()[0].content);
        let context = egui::Context::default();
        let mut assistant = Assistant {
            quota: Some(CodexQuota {
                remaining_percent: 100.0,
                resets_at: None,
                plan_type: None,
            }),
            ..Default::default()
        };
        let run_turn =
            |assistant: &mut Assistant, text: &'static str, effect: Option<&'static str>| {
                assistant.chat_mut().input = text.into();
                assistant.enqueue(None);
                assistant.start_next(&context, directory.path(), |request| {
                    runner::start_remote_task(request.context, move |events, _| {
                        let snapshot = runner::create_snapshot(&request.data_directory)?;
                        let _ = events.send(RunEvent::SnapshotReady(snapshot));
                        if let Some(title) = effect {
                            let mut repo = Repository::open_fast(
                                &request.data_directory.join(crate::config::DATABASE_FILE),
                            )?;
                            repo.create_page(None, title)?;
                            let _ = events.send(RunEvent::ToolCall("create_page".into()));
                        }
                        let _ = events.send(RunEvent::Message("Answered".into()));
                        Ok(())
                    })
                });
                let deadline = Instant::now() + Duration::from_secs(3);
                while assistant.is_running() {
                    assert!(Instant::now() < deadline, "Assistant did not finish");
                    assistant.poll();
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
        run_turn(
            &mut assistant,
            "Keep this earlier request",
            Some("Early effect"),
        );
        run_turn(&mut assistant, "Rewind point", None);
        let target = UndoTarget::Message { chat: 0, index: 3 };
        assert!(assistant.can_undo_target(target));
        run_turn(
            &mut assistant,
            "Remove this later request",
            Some("Later effect"),
        );
        assistant.new_chat();
        run_turn(
            &mut assistant,
            "Other chat request",
            Some("Other chat effect"),
        );
        let other = UndoTarget::Message { chat: 1, index: 0 };
        assert!(assistant.can_undo_target(other));
        assistant.save_history(directory.path()).unwrap();
        let mut assistant = Assistant::load(directory.path());
        assistant.select_chat(0);
        assistant.chat_mut().input = "Queued in the selected chat".into();
        assistant.enqueue(None);
        std::fs::remove_file(&attachment).unwrap();

        assistant.queue_undo(target, directory.path()).unwrap();
        assistant.start_undo().unwrap();
        assistant.finish_undo(false);
        assert!(
            assistant
                .chat()
                .messages
                .iter()
                .any(|message| message.text == "Remove this later request")
        );
        assistant.queue_undo(target, directory.path()).unwrap();
        let snapshot = assistant.start_undo().unwrap();
        let recovery = repository.restore_assistant_snapshot(&snapshot).unwrap();
        assistant.finish_undo(true);
        assistant.save_history(directory.path()).unwrap();

        assert!(recovery.is_file());
        assert!(attachment.is_file());
        let titles: Vec<_> = repository
            .list_pages()
            .unwrap()
            .into_iter()
            .map(|page| page.title)
            .collect();
        assert!(titles.iter().any(|title| title == "Early effect"));
        assert!(
            !titles
                .iter()
                .any(|title| title == "Later effect" || title == "Other chat effect")
        );
        assert!(!assistant.has_queued());
        assert!(!assistant.has_checkpoint(other));
        let saved = ChatHistory::load(directory.path());
        assert_eq!(saved.chats[0].messages.len(), 4);
        assert_eq!(saved.chats[0].messages[3].text, "Rewind point");
        assert!(saved.chats[0].messages[3].reverted);
        assert_eq!(saved.chats[1].messages[0].text, "Other chat request");
        assert!(
            !build_prompt(&saved.chats[0].messages, "Next task", None).contains("Rewind point")
        );
    }

    #[test]
    fn settings_preserve_both_codex_and_openai_api_options() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(SETTINGS_FILE),
            r#"{"model":"gpt-6.1-terra","effort":"medium"}"#,
        )
        .unwrap();
        let mut assistant = Assistant::load(directory.path());
        assert_eq!(assistant.settings.provider, AssistantProvider::Codex);
        assert_eq!(assistant.settings.model, "gpt-6.1-terra");
        assert_eq!(assistant.settings.api_base_url, DEFAULT_API_BASE_URL);
        assert_eq!(assistant.settings.api_model, DEFAULT_API_MODEL);

        assistant.settings.provider = AssistantProvider::OpenAiApi;
        assistant.settings.api_base_url = "https://openrouter.ai/api/v1".into();
        assistant.settings.api_key = "sk-or-test".into();
        assistant.settings.api_model = "openai/gpt-4o-mini".into();
        assistant.save_settings(directory.path());

        let reloaded = Assistant::load(directory.path());
        assert_eq!(reloaded.settings.provider, AssistantProvider::OpenAiApi);
        assert_eq!(reloaded.settings.model, "gpt-6.1-terra");
        assert_eq!(
            reloaded.settings.api_base_url,
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(reloaded.settings.api_key, "sk-or-test");
        assert_eq!(reloaded.settings.api_model, "openai/gpt-4o-mini");
        assert!(!reloaded.settings.requires_api_key());
    }
}
