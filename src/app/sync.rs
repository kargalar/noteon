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

    pub(super) fn refresh_synced_pages(&mut self, changed: Vec<PageId>, pages: Vec<Page>) {
        let mut old_parents = Vec::with_capacity(changed.len());
        for &id in &changed {
            if let Some(parent) = self.sidebar.page(id).and_then(|page| page.parent_id) {
                old_parents.push(parent);
            }
        }
        let changed_set: HashSet<_> = changed.iter().copied().collect();
        let mut new_parents = Vec::with_capacity(changed.len());
        for page in &pages {
            if changed_set.contains(&page.id)
                && let Some(parent) = page.parent_id
            {
                new_parents.push(parent);
            }
        }
        self.sidebar.set_pages(pages);
        for &id in &changed {
            self.editors.remove(&id);
        }
        self.pending_documents
            .retain(|_, (page, _)| !changed_set.contains(page));
        self.editor_lru.retain(|page| !changed_set.contains(page));
        let mut affected_databases = HashSet::new();
        for page in changed
            .iter()
            .copied()
            .chain(old_parents)
            .chain(new_parents)
        {
            if self.databases.contains_key(&page) && affected_databases.insert(page) {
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
        if self
            .page_dialog
            .is_some_and(|dialog| changed_set.contains(&dialog))
        {
            self.page_dialog = None;
        }
        if let Some(selected) = self.selected
            && changed_set.contains(&selected)
        {
            self.selected = None;
            self.loading = false;
            if valid.contains(&selected) {
                self.open_page(selected, None, false);
            }
        }
    }

    pub(super) fn show_sync(&mut self, context: &egui::Context) {
        if !self.sync_open {
            return;
        }
        let mobile = crate::ui::mobile::is_mobile(context);
        let width = (context.screen_rect().width() - 32.0).clamp(180.0, 520.0);
        let height = (context.screen_rect().height() - 90.0).max(120.0);
        let mut sync_open = self.sync_open;
        egui::Window::new("Local network sync")
            .open(&mut sync_open)
            .collapsible(false)
            .resizable(!mobile)
            .default_size([width, height.min(if mobile { 415.0 } else { 520.0 })])
            .max_width(width)
            .max_height(height)
            .vscroll(true)
            .show(context, |ui| {
                self.show_sync_content(ui, mobile);
            });
        self.sync_open = sync_open;
    }

    pub(super) fn show_sync_content(&mut self, ui: &mut egui::Ui, mobile: bool) {
        let Some(sync) = &self.sync else {
            ui.label("Sync service is unavailable.");
            return;
        };
        let status = sync.status();
        let role_mobile = mobile || Role::current() == Role::Mobile;
        let width = ui.available_width().max(180.0);
        let height = ui.ctx().screen_rect().height().max(200.0);

        ui.label(&status.message);
        if !status.pending.is_empty() {
            let count = status.pending.len();
            ui.label(if count == 1 {
                "1 page waiting to sync.".to_owned()
            } else {
                format!("{count} pages waiting to sync.")
            });
        }
        if role_mobile {
            ui.add_space(6.0);
            #[cfg(target_os = "android")]
            if ui
                .add_sized(
                    [width, crate::ui::mobile::TOUCH_HEIGHT],
                    egui::Button::new("📷 Scan QR code"),
                )
                .clicked()
            {
                crate::platform::android::scan();
            }
            if !status.peers.is_empty()
                && ui
                    .add_sized(
                        [width, crate::ui::mobile::TOUCH_HEIGHT],
                        egui::Button::new("⇄ Sync now"),
                    )
                    .clicked()
            {
                sync.sync_now();
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let pair_w = 76.0;
                let input_w = (ui.available_width() - pair_w - 8.0).max(85.0);
                let input = ui.add_sized(
                    [input_w, crate::ui::mobile::TOUCH_HEIGHT],
                    egui::TextEdit::singleline(&mut self.sync_code)
                        .hint_text("Paste a pairing code"),
                );
                if ui
                    .add_enabled_ui(!self.sync_code.trim().is_empty(), |ui| {
                        ui.add_sized(
                            [pair_w, crate::ui::mobile::TOUCH_HEIGHT],
                            egui::Button::new("Pair"),
                        )
                    })
                    .inner
                    .clicked()
                    || input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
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
                ui.label("Scan this code in Noteon on your phone. It expires after two minutes.");
                if ui.small_button("Copy pairing code").clicked() {
                    ui.ctx().copy_text(code.clone());
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        }
        for (id, name) in &status.peers {
            ui.push_id(id, |ui| {
                if role_mobile {
                    ui.horizontal(|ui| {
                        let unpair_w = 82.0;
                        let name_w = (ui.available_width() - unpair_w - 8.0).max(80.0);
                        ui.add_sized(
                            [name_w, crate::ui::mobile::TOUCH_COMPACT],
                            egui::Label::new(name).truncate(),
                        );
                        if ui
                            .add_sized(
                                [unpair_w, crate::ui::mobile::TOUCH_COMPACT],
                                egui::Button::new("Unpair"),
                            )
                            .clicked()
                        {
                            sync.forget(id);
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        if ui.small_button("Unpair").clicked() {
                            sync.forget(id);
                        }
                    });
                }
            });
            if !role_mobile {
                ui.push_id((id, "assistant"), |ui| {
                    let mut enabled = status.assistant_peers.contains(id);
                    if ui
                        .checkbox(&mut enabled, "Allow this phone to use Codex")
                        .on_hover_text(
                            "Requests use this computer's Codex account. Note tools run on the phone's workspace.",
                        )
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
        ui.strong(if role_mobile {
            "Share phone pages"
        } else {
            "Pages to sync"
        });
        ui.label(if role_mobile {
            "Mark a local page to add it and its subpages to the computer."
        } else {
            "Marked pages include their subpages."
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.sync_query)
                .desired_width(f32::INFINITY)
                .hint_text("Find a page"),
        );
        let query = self.sync_query.trim().to_lowercase();
        let pages = self
            .sidebar
            .pages
            .iter()
            .filter(|page| {
                page.trashed_by.is_none()
                    && (query.is_empty() || page.display_title().to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let render_page_rows = |ui: &mut egui::Ui, range: std::ops::Range<usize>| {
            for page in &pages[range] {
                let mut marked = status.marks.contains(&page.id);
                let ancestors = self.sidebar.ancestors(page.id);
                let covered = ancestors
                    .iter()
                    .any(|ancestor| ancestor.id != page.id && status.marks.contains(&ancestor.id));
                ui.horizontal(|ui| {
                    let indent = if role_mobile {
                        ancestors.len().min(3) as f32 * 10.0
                    } else {
                        ancestors.len().min(4) as f32 * 10.0
                    };
                    ui.add_space(indent);
                    let shared = role_mobile && status.shared.contains(&page.id);
                    let managed = role_mobile && status.known.contains(&page.id);
                    if shared {
                        marked = true;
                    }
                    let title = if role_mobile {
                        let avail = (ui.available_width() - 95.0).max(100.0);
                        ui.allocate_ui(egui::vec2(avail, crate::ui::mobile::TOUCH_HEIGHT), |ui| {
                            ui.add_enabled(
                                !shared && !managed,
                                egui::Checkbox::new(&mut marked, page.display_title()),
                            )
                        })
                        .inner
                    } else {
                        ui.add_enabled(
                            !shared && !managed,
                            egui::Checkbox::new(&mut marked, page.display_title()),
                        )
                    };
                    if title.changed() {
                        sync.mark(page.id, marked);
                    }
                    if covered || shared {
                        ui.weak("Included");
                    } else if managed {
                        ui.weak("On computer");
                    }
                });
            }
        };
        if mobile {
            ui.add_space(4.0);
            render_page_rows(ui, 0..pages.len());
        } else {
            egui::ScrollArea::vertical()
                .id_salt("sync-page-roots")
                .max_height(height.min(250.0))
                .show_rows(
                    ui,
                    ui.spacing().interact_size.y.max(28.0),
                    pages.len(),
                    |ui, range| {
                        render_page_rows(ui, range);
                    },
                );
        }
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
