use eframe::egui;

use crate::assistant::{PageContext, UndoTarget, runner};
use crate::ui::assistant_panel::AssistantAction;
use crate::worker::{Action, Request};

use super::NoteonApp;

impl NoteonApp {
    pub(super) fn poll_assistant(&mut self, context: &egui::Context) {
        if self.assistant.poll() {
            self.reload_workspace();
        }
        if self.assistant.is_running()
            || !(self.assistant.has_queued() || self.assistant.undo_pending())
            || !self.ready
            || self.busy
            || self.closing
            || self.allow_close
            || context.input(|input| input.viewport().close_requested())
            || self.saves.failed
            || !self.pending_gallery_columns.is_empty()
        {
            return;
        }
        self.flush(true);
        if self.saves.is_idle() {
            if self.assistant.undo_pending() {
                if let Some(path) = self.assistant.start_undo() {
                    self.busy = self.send(Request::Action(Action::RestoreSnapshot(path)));
                    if !self.busy {
                        self.assistant.finish_undo(false);
                    }
                }
                return;
            }
            self.assistant
                .start_next(context, &self.data_directory, |request| {
                    if cfg!(target_os = "android")
                        && request.provider == crate::assistant::AssistantProvider::Codex
                    {
                        crate::sync::Controller::start_assistant(request)
                    } else {
                        runner::start(request)
                    }
                });
        }
    }

    pub(super) fn handle_assistant_actions(&mut self, actions: Vec<AssistantAction>) {
        for action in actions {
            match action {
                AssistantAction::Send => self.send_assistant_request(),
                AssistantAction::Stop => self.assistant.cancel(),
                AssistantAction::Undo(target) => self.undo_assistant_changes(target),
                AssistantAction::Clear => self.assistant.clear(),
                AssistantAction::Close => self.assistant.open = false,
                AssistantAction::ToggleSettings => {
                    self.assistant.settings_open = !self.assistant.settings_open;
                }
                AssistantAction::SettingsChanged => {
                    self.assistant.save_settings(&self.data_directory);
                }
            }
        }
    }

    fn send_assistant_request(&mut self) {
        if !self.ready || self.closing || self.allow_close {
            return;
        }
        self.assistant.enqueue(self.active_page_context());
    }

    fn active_page_context(&self) -> Option<PageContext> {
        let page = self.sidebar.page(self.page_dialog.or(self.selected)?)?;
        Some(PageContext {
            id: page.id,
            title: page.title.clone(),
            is_database: page.is_database,
        })
    }

    fn undo_assistant_changes(&mut self, target: UndoTarget) {
        if !self.ready || self.closing || self.allow_close {
            return;
        }
        if let Err(error) = self.assistant.queue_undo(target, &self.data_directory) {
            self.error = Some(error.to_string());
        }
    }

    pub(super) fn reload_workspace(&mut self) {
        self.flush(true);
        self.clear_loaded_views();
        self.action_in_batch(Action::Reload, true);
    }

    pub(super) fn clear_loaded_views(&mut self) {
        self.editors.clear();
        self.editor_lru.clear();
        self.pending_documents.clear();
        let databases: Vec<_> = self.databases.keys().copied().collect();
        for database in databases {
            self.invalidate_database(database);
        }
    }
}
