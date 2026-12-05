use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;

use super::{Attachments, ChatMessage, Role, TaskOutcome};

const HISTORY_FILE: &str = "assistant-chats.json";

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Chat {
    pub messages: Vec<ChatMessage>,
    pub unread: bool,
    #[serde(skip)]
    pub input: String,
    #[serde(skip)]
    pub attachments: Attachments,
}

impl Chat {
    pub fn latest_outcome(&self) -> Option<TaskOutcome> {
        self.messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User && !message.reverted)?
            .outcome
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct Checkpoint {
    pub turn: u64,
    pub file: String,
    pub changed: bool,
}

#[derive(Deserialize, Serialize)]
pub(super) struct ChatHistory {
    pub chats: Vec<Chat>,
    pub selected: usize,
    #[serde(default)]
    pub last_turn: u64,
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
}

impl Default for ChatHistory {
    fn default() -> Self {
        Self {
            chats: vec![Chat::default()],
            selected: 0,
            last_turn: 0,
            checkpoints: Vec::new(),
        }
    }
}

impl ChatHistory {
    pub fn load(directory: &Path) -> Self {
        let mut history: Self = File::open(directory.join(HISTORY_FILE))
            .ok()
            .and_then(|file| serde_json::from_reader(BufReader::new(file)).ok())
            .filter(|history: &Self| !history.chats.is_empty())
            .unwrap_or_default();
        history.selected = history.selected.min(history.chats.len() - 1);
        history
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        {
            let mut writer = BufWriter::new(temp.as_file_mut());
            serde_json::to_writer(&mut writer, self).map_err(io::Error::from)?;
            writer.flush()?;
        }
        temp.as_file().sync_all()?;
        temp.persist(directory.join(HISTORY_FILE))
            .map_err(|error| error.error)?;
        Ok(())
    }
}
