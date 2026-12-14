use std::time::Instant;

use eframe::egui::{self, RichText, vec2};

use crate::config::SEARCH_DELAY;
use crate::domain::{model::SearchHit, page_link};

use super::text;
use super::{Intent, palette::Palette, small_label};

#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub generation: u64,
    pub hits: Vec<SearchHit>,
    pub loading: bool,
    failed: bool,
    query: String,
    changed_at: Option<Instant>,
    focus: bool,
}

impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn fail(&mut self) {
        self.loading = false;
        self.failed = true;
    }

    pub fn take_request(&mut self) -> Option<(String, u64)> {
        if self
            .changed_at
            .is_some_and(|time| time.elapsed() >= SEARCH_DELAY)
        {
            self.changed_at = None;
            return Some((self.query.clone(), self.generation));
        }
        None
    }

    pub fn show(&mut self, context: &egui::Context, palette: Palette) -> Vec<Intent> {
        let mut intents = Vec::new();
        if !self.open {
            return intents;
        }
        let mut open = true;
        let screen = context.screen_rect();
        let width = (screen.width() - 30.0).clamp(180.0, 590.0);
        let offset = if cfg!(target_os = "android") {
            45.0
        } else {
            95.0
        };
        egui::Window::new(text::SEARCH_TITLE)
            .frame(egui::Frame::window(&context.style()))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(width)
            .max_width(width)
            .anchor(egui::Align2::CENTER_TOP, [0.0, offset])
            .show(context, |ui| {
                let input = ui.add_sized(
                    [ui.available_width(), 36.0],
                    egui::TextEdit::singleline(&mut self.query)
                        .return_key(None)
                        .hint_text(RichText::new(text::SEARCH_PLACEHOLDER).color(palette.muted))
                        .font(egui::FontId::proportional(14.0))
                        .margin(egui::Margin::symmetric(12, 8)),
                );
                crate::platform::ime::report_focused_text(
                    ui.ctx(),
                    input.id,
                    &self.query,
                    crate::platform::ime::EDITOR_FLAG_AUTO_CORRECT,
                );
                if self.focus {
                    input.request_focus();
                    self.focus = false;
                }
                let linked_page = page_link::parse(&self.query);
                if input.changed() {
                    self.generation += 1;
                    self.hits.clear();
                    self.failed = false;
                    self.loading = linked_page.is_none() && !self.query.trim().is_empty();
                    self.changed_at = self.loading.then(Instant::now);
                }
                ui.add_space(9.0);
                ui.separator();
                if let Some(page) = linked_page {
                    let enter = input.has_focus()
                        && context.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Open page link").clicked() || enter {
                        intents.push(Intent::OpenPageLink(page));
                    }
                    return;
                }
                if self.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        small_label(ui, "Searching your notes…", palette.muted);
                    });
                } else if self.failed {
                    ui.label(RichText::new("Search failed.").color(palette.danger));
                } else if self.query.trim().is_empty() {
                    ui.add_space(20.0);
                    small_label(
                        ui,
                        "Search page titles and all page content.",
                        palette.muted,
                    );
                    ui.add_space(20.0);
                } else if self.hits.is_empty() {
                    ui.add_space(20.0);
                    ui.label("No notes match these words.");
                    ui.add_space(20.0);
                } else {
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() - offset - 110.0).clamp(80.0, 360.0))
                        .show_rows(ui, 62.0, self.hits.len(), |ui, range| {
                            for index in range {
                                let hit = &self.hits[index];
                                let mut label = egui::text::LayoutJob::default();
                                label.append(
                                    &format!(
                                        "{}  {}\n",
                                        crate::ui::page_icon_text(&hit.icon),
                                        hit.title
                                    ),
                                    0.0,
                                    egui::TextFormat::simple(
                                        egui::FontId::proportional(14.0),
                                        palette.text,
                                    ),
                                );
                                label.append(
                                    &hit.preview,
                                    0.0,
                                    egui::TextFormat::simple(
                                        egui::FontId::proportional(12.0),
                                        palette.muted,
                                    ),
                                );
                                label.wrap.max_rows = 2;
                                let button = egui::Button::new(label)
                                    .min_size(vec2(ui.available_width(), 58.0))
                                    .wrap();
                                if ui.add(button).clicked() {
                                    intents.push(Intent::Open(hit.page_id, hit.position));
                                }
                            }
                        });
                }
                ui.separator();
                small_label(
                    ui,
                    "Enter  Open first result    ·    Esc  Close",
                    palette.muted,
                );
                if input.has_focus()
                    && context.input(|input| input.key_pressed(egui::Key::Enter))
                    && let Some(hit) = self.hits.first()
                {
                    intents.push(Intent::Open(hit.page_id, hit.position));
                }
            });
        if context.input(|input| input.key_pressed(egui::Key::Escape)) || !intents.is_empty() {
            open = false;
        }
        self.open = open;
        intents
    }

    pub fn show_mobile(&mut self, ui: &mut egui::Ui, palette: Palette) -> Vec<Intent> {
        let mut intents = Vec::new();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let clear_w = if self.query.is_empty() { 0.0 } else { 44.0 };
            let input_w = (ui.available_width() - clear_w).max(120.0);
            let input = ui.add_sized(
                [input_w, super::mobile::TOUCH_HEIGHT],
                egui::TextEdit::singleline(&mut self.query)
                    .return_key(None)
                    .hint_text(RichText::new(text::SEARCH_PLACEHOLDER).color(palette.muted))
                    .font(egui::FontId::proportional(15.0))
                    .margin(egui::Margin::symmetric(12, 10)),
            );
            crate::platform::ime::report_focused_text(
                ui.ctx(),
                input.id,
                &self.query,
                crate::platform::ime::EDITOR_FLAG_AUTO_CORRECT,
            );
            if self.focus {
                input.request_focus();
                self.focus = false;
            }
            if input.changed() {
                self.generation += 1;
                self.hits.clear();
                self.failed = false;
                self.loading = !self.query.trim().is_empty();
                self.changed_at = self.loading.then(Instant::now);
            }
            if !self.query.is_empty()
                && super::mobile::touch_icon_button(ui, "✕", palette.muted).clicked()
            {
                self.query.clear();
                self.hits.clear();
                self.loading = false;
                self.failed = false;
                self.changed_at = None;
            }
        });
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        if self.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                small_label(ui, "Searching your notes…", palette.muted);
            });
        } else if self.failed {
            ui.label(RichText::new("Search failed.").color(palette.danger));
        } else if self.query.trim().is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Search page titles and all page content.").color(palette.muted),
                );
            });
        } else if self.hits.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label("No notes match these words.");
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("mobile-search-results")
                .drag_to_scroll(true)
                .auto_shrink([false, false])
                .show_rows(ui, 68.0, self.hits.len(), |ui, range| {
                    for index in range {
                        let hit = &self.hits[index];
                        let mut label = egui::text::LayoutJob::default();
                        label.append(
                            &format!("{}  {}\n", crate::ui::page_icon_text(&hit.icon), hit.title),
                            0.0,
                            egui::TextFormat::simple(
                                egui::FontId::proportional(15.0),
                                palette.text,
                            ),
                        );
                        label.append(
                            &hit.preview,
                            0.0,
                            egui::TextFormat::simple(
                                egui::FontId::proportional(12.5),
                                palette.muted,
                            ),
                        );
                        label.wrap.max_rows = 2;
                        let button = egui::Button::new(label)
                            .min_size(vec2(ui.available_width(), 64.0))
                            .wrap();
                        if ui.add(button).clicked() {
                            intents.push(Intent::Open(hit.page_id, hit.position));
                        }
                        ui.add_space(4.0);
                    }
                });
        }
        intents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_page_link_opens_from_workspace_search() {
        let context = egui::Context::default();
        let mut search = Search::default();
        search.open();
        let palette = Palette::new(false);
        let _ = context.run(egui::RawInput::default(), |context| {
            search.show(context, palette);
        });
        let input = egui::RawInput {
            events: vec![
                egui::Event::Paste(page_link::url(42)),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = context.run(input, |context| {
            assert!(matches!(
                search.show(context, palette).as_slice(),
                [Intent::OpenPageLink(42)]
            ));
        });
        assert!(!search.loading);
        assert!(!search.open);
    }

    #[test]
    fn enter_opens_the_first_workspace_search_result() {
        let context = egui::Context::default();
        let mut search = Search {
            query: "notes".into(),
            hits: vec![SearchHit {
                page_id: 42,
                title: "Notes".into(),
                icon: String::new(),
                preview: "Excerpt".into(),
                position: Some(5),
            }],
            ..Default::default()
        };
        search.open();
        let palette = Palette::new(false);
        let _ = context.run(egui::RawInput::default(), |context| {
            search.show(context, palette);
        });
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = context.run(input, |context| {
            assert!(matches!(
                search.show(context, palette).as_slice(),
                [Intent::Open(42, Some(5))]
            ));
        });
        assert!(!search.open);
    }
}
