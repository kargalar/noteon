use std::collections::HashSet;
use std::time::Duration;

use eframe::egui;

use super::NoteonApp;
use crate::domain::model::{Page, PageId};
use crate::sync::{Controller, Role};
use crate::worker::Request;

impl NoteonApp {
    pub(super) fn page_waiting_for_sync(&self, page: PageId) -> bool {
        self.sync.as_ref().is_some_and(|sync| {
            let pages = || {
                std::iter::once(page).chain(
                    self.databases
                        .get(&page)
                        .into_iter()
                        .flat_map(|database| database.rows.iter().map(|row| row.page.id)),
                )
            };
            sync.has_pending_pages(pages())
                || !self.saves.is_idle()
                    && pages().any(|id| {
                        self.saves.has_edit_for(id)
                            && sync.includes_page(
                                id,
                                self.sidebar
                                    .ancestors(id)
                                    .into_iter()
                                    .map(|ancestor| ancestor.id),
                            )
                    })
        })
    }

    pub(super) fn start_sync(&mut self, context: &egui::Context) {
        let path = self.data_directory.join(crate::config::DATABASE_FILE);
        match Controller::start(path, context.clone(), Role::current()) {
            Ok(controller) => self.sync = Some(controller),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn poll_sync(&mut self) {
        if self.busy || self.closing || self.saves.failed {
            return;
        }
        #[cfg(target_os = "android")]
        if let Some(code) = crate::platform::android::scan_result() {
            if let Some(sync) = &self.sync {
                sync.pair(code);
            }
        }
        if !self.saves.is_idle() || self.assistant.is_running() || self.assistant_pending {
            return;
        }
        if let Some(job) = self.sync.as_ref().and_then(Controller::next_job) {
            self.busy = self.send(Request::Sync(Box::new(job)));
        }
    }

    pub(super) fn refresh_synced_page(&mut self, changed: PageId, pages: Vec<Page>) {
        let old_parent = self.sidebar.page(changed).and_then(|page| page.parent_id);
        let new_parent = pages
            .iter()
            .find(|page| page.id == changed)
            .and_then(|page| page.parent_id);
        self.sidebar.set_pages(pages);
        self.editors.remove(&changed);
        self.pending_documents
            .retain(|_, (page, _)| *page != changed);
        self.editor_lru.retain(|page| *page != changed);
        for page in [Some(changed), old_parent, new_parent]
            .into_iter()
            .flatten()
        {
            if self.databases.contains_key(&page) {
                self.refresh_database(page);
            }
        }
        let valid: HashSet<_> = self
            .sidebar
            .pages
            .iter()
            .filter(|page| page.trashed_by.is_none())
            .map(|page| page.id)
            .collect();
        self.dock = self
            .dock
            .filter_map_tabs(|tab| valid.contains(&tab.page_id).then_some(*tab));
        if self.page_dialog == Some(changed) {
            self.page_dialog = None;
        }
        if self.selected == Some(changed) {
            self.selected = None;
            self.loading = false;
            if valid.contains(&changed) {
                self.open_page(changed, None, false);
            }
        }
    }

    pub(super) fn show_sync(&mut self, context: &egui::Context) {
        if !self.sync_open {
            return;
        }
        let Some(sync) = &self.sync else {
            return;
        };
        let status = sync.status();
        let mobile = Role::current() == Role::Mobile;
        let width = (context.screen_rect().width() - 32.0).clamp(180.0, 520.0);
        let height = (context.screen_rect().height() - 90.0).max(120.0);
        egui::Window::new("Local network sync")
            .open(&mut self.sync_open)
            .collapsible(false)
            .resizable(!mobile)
            .default_size([width, height.min(if mobile { 415.0 } else { 520.0 })])
            .max_width(width)
            .max_height(height)
            .vscroll(true)
            .show(context, |ui| {
                ui.label(&status.message);
                if !status.pending.is_empty() {
                    let count = status.pending.len();
                    ui.label(if count == 1 {
                        "1 page waiting to sync.".to_owned()
                    } else {
                        format!("{count} pages waiting to sync.")
                    });
                }
                if mobile {
                    ui.horizontal_wrapped(|ui| {
                        #[cfg(target_os = "android")]
                        if ui.button("Scan QR code").clicked() {
                            crate::platform::android::scan();
                        }
                        if !status.peers.is_empty() && ui.button("Sync now").clicked() {
                            sync.sync_now();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let input = ui.add(
                            egui::TextEdit::singleline(&mut self.sync_code)
                                .desired_width((width - 100.0).max(85.0))
                                .hint_text("Paste a pairing code"),
                        );
                        if ui
                            .add_enabled(
                                !self.sync_code.trim().is_empty(),
                                egui::Button::new("Pair"),
                            )
                            .clicked()
                            || input.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            sync.pair(std::mem::take(&mut self.sync_code));
                        }
                    });
                } else {
                    if ui
                        .button(if status.pairing_code.is_some() {
                            "New QR code"
                        } else {
                            "Pair a device"
                        })
                        .clicked()
                    {
                        sync.create_pair_code();
                    }
                    if let Some(code) = &status.pairing_code {
                        qr(ui, code, width.min(240.0));
                        ui.label(
                            "Scan this code in Noteon on your phone. It expires after two minutes.",
                        );
                        if ui.small_button("Copy pairing code").clicked() {
                            ui.ctx().copy_text(code.clone());
                        }
                        context.request_repaint_after(Duration::from_secs(1));
                    }
                }
                for (id, name) in &status.peers {
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(name);
                            if ui.small_button("Unpair").clicked() {
                                sync.forget(id);
                            }
                        })
                    });
                    if !mobile {
                        ui.push_id((id, "assistant"), |ui| {
                            let mut enabled = status.assistant_peers.contains(id);
                            if ui.checkbox(&mut enabled, "Allow this phone to use Codex")
                                .on_hover_text("Requests use this computer's Codex account. Note tools run on the phone's workspace.")
                                .changed()
                            {
                                sync.allow_assistant(id, enabled);
                            }
                        });
                    }
                }
                if !status.conflicts.is_empty() {
                    ui.separator();
                    ui.strong("Changes on both devices");
                    for (id, title) in &status.conflicts {
                        ui.push_id(id, |ui| {
                            ui.label(title);
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Keep phone version").clicked() {
                                    sync.resolve(id, true);
                                }
                                if ui.button("Keep computer version").clicked() {
                                    sync.resolve(id, false);
                                }
                            });
                        });
                    }
                }
                ui.separator();
                ui.strong(if mobile {
                    "Share phone pages"
                } else {
                    "Pages to sync"
                });
                ui.label(if mobile {
                    "Mark a local page to add it and its subpages to the computer."
                } else {
                    "Marked pages include their subpages."
                });
                ui.add(egui::TextEdit::singleline(&mut self.sync_query).hint_text("Find a page"));
                let query = self.sync_query.trim().to_lowercase();
                let pages = self
                    .sidebar
                    .pages
                    .iter()
                    .filter(|page| {
                        page.trashed_by.is_none()
                            && (query.is_empty()
                                || page.display_title().to_lowercase().contains(&query))
                    })
                    .collect::<Vec<_>>();
                egui::ScrollArea::vertical()
                    .id_salt("sync-page-roots")
                    .max_height(height.min(250.0))
                    .show_rows(
                        ui,
                        ui.spacing().interact_size.y.max(28.0),
                        pages.len(),
                        |ui, range| {
                            for page in &pages[range] {
                                let mut marked = status.marks.contains(&page.id);
                                let ancestors = self.sidebar.ancestors(page.id);
                                let covered = ancestors.iter().any(|ancestor| {
                                    ancestor.id != page.id && status.marks.contains(&ancestor.id)
                                });
                                ui.horizontal(|ui| {
                                    ui.add_space(ancestors.len().min(4) as f32 * 10.0);
                                    let shared = mobile && status.shared.contains(&page.id);
                                    let managed = mobile && status.known.contains(&page.id);
                                    if shared {
                                        marked = true;
                                    }
                                    if ui
                                        .add_enabled(
                                            !shared && !managed,
                                            egui::Checkbox::new(&mut marked, page.display_title()),
                                        )
                                        .changed()
                                    {
                                        sync.mark(page.id, marked);
                                    }
                                    if covered || shared {
                                        ui.weak("Included");
                                    } else if managed {
                                        ui.weak("Select on computer");
                                    }
                                });
                            }
                        },
                    );
            });
    }
}

fn qr(ui: &mut egui::Ui, value: &str, width: f32) {
    let Ok(code) = qrcode::QrCode::new(value.as_bytes()) else {
        return;
    };
    let count = code.width();
    let step = (width / (count + 8) as f32).floor().max(1.0);
    let size = step * (count + 8) as f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, egui::Color32::WHITE);
    for row in 0..count {
        for column in 0..count {
            if code[(column, row)] == qrcode::Color::Dark {
                let position = rect.min + egui::vec2((column + 4) as f32, (row + 4) as f32) * step;
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(position, egui::Vec2::splat(step)),
                    0.0,
                    egui::Color32::BLACK,
                );
            }
        }
    }
}
