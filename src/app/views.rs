use crate::ui::menus::PersistentMenuUi;
use eframe::egui::{self, Color32, RichText, Stroke, vec2};
use egui_dock::{DockArea, OverlayType, Style as DockStyle, TabViewer};

use crate::config;
use crate::domain::model::{BlockKind, BulkBlockStyleOp, DatabaseView, PageId};
use crate::ui::editor::{PageActionLayout, PageActions, show_page_navigation, show_page_path};
use crate::ui::text;
use crate::ui::{
    CustomColorKey, DockSide, Intent, ThemeSection, mobile, palette::Palette, primary_button,
    quiet_button, small_label,
};
use crate::worker::Action;

use super::{MobileScreen, NoteonApp, tabs::PageTab};

impl NoteonApp {
    pub(super) fn show(&mut self, context: &egui::Context) {
        let palette = self.current_palette();
        let mobile = mobile::is_mobile(context);
        let sync_pending = self
            .page_dialog
            .or(self.selected)
            .is_some_and(|page| self.page_waiting_for_sync(page));
        let mut intents = Vec::new();
        let mut assistant_actions = Vec::new();
        if mobile {
            self.show_mobile(
                context,
                palette,
                sync_pending,
                &mut intents,
                &mut assistant_actions,
            );
        } else {
            self.show_desktop(
                context,
                palette,
                sync_pending,
                &mut intents,
                &mut assistant_actions,
            );
        }
        if self.ready {
            self.persist_dock_layout();
        }
        if !mobile {
            intents.extend(self.search.show(context, palette));
            intents.extend(self.show_settings(context, palette));
            self.show_sync(context);
            self.show_help(context, palette);
        }
        intents.extend(self.show_page_dialog(context, palette));
        if let Some(preview) = self.history_preview.as_mut() {
            let (keep_open, preview_intents) =
                crate::ui::history_preview::show(preview, context, palette);
            intents.extend(preview_intents);
            if !keep_open {
                self.history_preview = None;
            }
        }
        self.handle_intents(intents, context);
        self.handle_assistant_actions(assistant_actions);
    }

    fn show_mobile(
        &mut self,
        context: &egui::Context,
        palette: Palette,
        sync_pending: bool,
        intents: &mut Vec<Intent>,
        assistant_actions: &mut Vec<crate::ui::assistant_panel::AssistantAction>,
    ) {
        let palette = if self.mobile_screen == MobileScreen::Assistant {
            crate::ui::assistant_panel::panel_palette(palette)
        } else {
            palette
        };
        let is_database_selected = self
            .selected
            .and_then(|id| self.sidebar.page(id))
            .is_some_and(|page| page.is_database);

        egui::TopBottomPanel::top("mobile-top-bar")
            .exact_height(mobile::TOP_BAR_HEIGHT)
            .frame(mobile::mobile_top_bar_frame(palette))
            .show(context, |ui| {
                self.show_mobile_top_bar(ui, palette, sync_pending, intents);
            });

        if self.error.is_some() || self.saves.failed || self.notice.is_some() || self.closing {
            egui::TopBottomPanel::top("mobile-status-banner")
                .frame(
                    egui::Frame::new()
                        .fill(if self.error.is_some() || self.saves.failed {
                            palette.danger.linear_multiply(0.18)
                        } else {
                            palette.accent_soft
                        })
                        .inner_margin(egui::Margin::symmetric(12, 6)),
                )
                .show(context, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(error) = &self.error {
                            ui.label(RichText::new(error).small().color(palette.danger));
                            if self.saves.failed
                                && ui
                                    .add(
                                        egui::Button::new(text::RETRY_SAVE)
                                            .min_size(vec2(0.0, 32.0)),
                                    )
                                    .clicked()
                            {
                                intents.push(Intent::RetrySave);
                            }
                            if ui
                                .add(egui::Button::new("×").min_size(vec2(32.0, 32.0)))
                                .clicked()
                            {
                                self.error = None;
                            }
                        } else if self.saves.failed {
                            ui.label(
                                RichText::new("Save failed · Changes are in memory")
                                    .small()
                                    .color(palette.danger),
                            );
                            if ui
                                .add(egui::Button::new(text::RETRY_SAVE).min_size(vec2(0.0, 32.0)))
                                .clicked()
                            {
                                intents.push(Intent::RetrySave);
                            }
                        } else if self.closing {
                            small_label(ui, "Saving changes before closing…", palette.muted);
                        } else if let Some((notice, _)) = &self.notice {
                            small_label(ui, notice, palette.accent);
                        }
                    });
                });
        }

        let keyboard_open = context.wants_keyboard_input();
        if self.ready
            && self.mobile_screen == MobileScreen::Document
            && keyboard_open
            && !is_database_selected
            && self.page_dialog.is_none()
        {
            self.show_mobile_editor_accessory(context, palette, intents);
        } else if self.ready && !keyboard_open && self.page_dialog.is_none() {
            self.show_mobile_bottom_nav(context, palette, sync_pending, intents);
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.background)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(context, |ui| {
                if !self.ready {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        if self.error.is_none() {
                            ui.spinner();
                            ui.label("Opening workspace…");
                        } else {
                            ui.heading("Could not open workspace");
                            ui.label(
                                "Check the error details and make sure the data folder is accessible.",
                            );
                            ui.label(self.data_directory.display().to_string());
                        }
                    });
                    return;
                }
                match self.mobile_screen {
                    MobileScreen::Pages => {
                        ui.add_enabled_ui(!self.busy && !self.closing, |ui| {
                            intents.extend(self.sidebar.show(
                                ui,
                                self.selected,
                                false,
                                palette,
                                true,
                            ));
                        });
                    }
                    MobileScreen::Document => {
                        if let Some(page_id) = self.selected {
                            let (mut visible_pages, mut visible_databases) = {
                                let mut viewer = PageTabViewer {
                                    editors: &mut self.editors,
                                    editor_lru: &mut self.editor_lru,
                                    sidebar: &self.sidebar,
                                    pending_documents: &self.pending_documents,
                                    databases: &mut self.databases,
                                    database_lru: &mut self.database_lru,
                                    database_loading: &mut self.database_loading,
                                    property_drafts: &mut self.database_property_drafts,
                                    title_drafts: &mut self.database_title_drafts,
                                    value_drafts: &mut self.database_value_drafts,
                                    visible_pages: Default::default(),
                                    visible_databases: Default::default(),
                                    busy: self.busy || self.closing,
                                    palette,
                                    intents,
                                };
                                viewer.render_page(ui, page_id, 0);
                                (viewer.visible_pages, viewer.visible_databases)
                            };
                            if let Some(dialog_id) = self.page_dialog {
                                visible_pages.insert(dialog_id);
                                if let Some(parent) =
                                    self.sidebar.page(dialog_id).and_then(|p| p.parent_id)
                                {
                                    visible_databases.insert(parent);
                                }
                            }
                            self.evict_inactive_editors(&visible_pages);
                            self.evict_inactive_databases(&visible_databases);
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space(100.0);
                                ui.label(RichText::new("No page open").size(20.0).strong());
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Pick a page from Pages or create a new one.")
                                        .color(palette.muted),
                                );
                                ui.add_space(16.0);
                                if ui.add(primary_button("+ New page", palette)).clicked() {
                                    intents.push(Intent::Action(Action::CreatePage(None)));
                                }
                            });
                        }
                    }
                    MobileScreen::Search => {
                        intents.extend(self.search.show_mobile(ui, palette));
                    }
                    MobileScreen::Sync => {
                        egui::ScrollArea::vertical()
                            .id_salt("mobile-sync-scroll")
                            .drag_to_scroll(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.show_sync_content(ui, true);
                            });
                    }
                    MobileScreen::Assistant => {
                        *assistant_actions =
                            crate::ui::assistant_panel::show(ui, &mut self.assistant, palette);
                    }
                    MobileScreen::Trash => {
                        intents.extend(self.show_trash(ui, palette));
                    }
                    MobileScreen::Settings => {
                        egui::ScrollArea::vertical()
                            .id_salt("mobile-settings-scroll")
                            .drag_to_scroll(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                intents.extend(
                                    self.show_settings_content(ui, context, palette, true),
                                );
                            });
                    }
                    MobileScreen::Help => {
                        self.show_mobile_help(ui, palette);
                    }
                }
            });
    }

    fn show_mobile_top_bar(
        &mut self,
        ui: &mut egui::Ui,
        palette: Palette,
        sync_pending: bool,
        intents: &mut Vec<Intent>,
    ) {
        ui.horizontal_centered(|ui| match self.mobile_screen {
            MobileScreen::Pages => {
                ui.label(RichText::new(config::APP_NAME).size(18.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.persistent_menu_button(
                        RichText::new("⋮").size(18.0).color(palette.muted),
                        |ui| {
                            if ui.button("▦  New database").clicked() {
                                intents.push(Intent::Action(Action::CreateDatabase(None)));
                                ui.close_menu();
                            }
                            if ui.button("🗑  Trash").clicked() {
                                intents.push(Intent::Trash);
                                ui.close_menu();
                            }
                            if ui.button("⚙  Settings").clicked() {
                                intents.push(Intent::Settings);
                                ui.close_menu();
                            }
                            if ui
                                .button(if self.dark {
                                    "☀  Light theme"
                                } else {
                                    "🌙  Dark theme"
                                })
                                .clicked()
                            {
                                intents.push(Intent::ToggleTheme);
                                ui.close_menu();
                            }
                            if ui.button("?  Quick guide").clicked() {
                                intents.push(Intent::Help);
                                ui.close_menu();
                            }
                        },
                    );
                    if mobile::touch_icon_button(ui, "+", palette.accent)
                        .on_hover_text("New page")
                        .clicked()
                    {
                        intents.push(Intent::Action(Action::CreatePage(None)));
                    }
                    if sync_pending {
                        sync_pending_button(ui, palette, intents);
                    }
                });
            }
            MobileScreen::Document => {
                if mobile::touch_icon_button(ui, "←", palette.text).clicked() {
                    if self.history_index > 0 {
                        intents.push(Intent::Back);
                    } else {
                        self.set_mobile_screen(MobileScreen::Pages);
                    }
                }
                let can_forward = self.history_index + 1 < self.history.len();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(bar) = self.selected.and_then(|page| self.page_bar(page)) {
                        PageActions {
                            can_find: false,
                            ..bar.actions
                        }
                        .show(
                            ui,
                            palette,
                            PageActionLayout::Compact {
                                can_back: false,
                                can_forward,
                            },
                            intents,
                        );
                        if bar.actions.can_find
                            && mobile::touch_icon_button(ui, "🔍", palette.muted)
                                .on_hover_text("Find in page")
                                .clicked()
                        {
                            intents.push(Intent::FindOnPage(bar.actions.page.id));
                        }
                        if sync_pending {
                            sync_pending_button(ui, palette, intents);
                        }
                        bar.show_path(ui, palette, intents);
                    } else {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(RichText::new("Page").size(15.0).strong());
                        });
                    }
                });
            }
            MobileScreen::Search
            | MobileScreen::Sync
            | MobileScreen::Assistant
            | MobileScreen::Trash
            | MobileScreen::Settings
            | MobileScreen::Help => {
                if mobile::touch_icon_button(ui, "←", palette.text).clicked() {
                    self.close_mobile_overlay();
                }
                let title = match self.mobile_screen {
                    MobileScreen::Search => "Search",
                    MobileScreen::Sync => "Local Sync",
                    MobileScreen::Assistant => "Assistant",
                    MobileScreen::Trash => "Trash",
                    MobileScreen::Settings => "Settings",
                    MobileScreen::Help => "Quick Guide",
                    _ => "",
                };
                ui.label(RichText::new(title).size(17.0).strong());
                if self.mobile_screen == MobileScreen::Sync
                    && let Some(sync) = &self.sync
                    && !sync.status().peers.is_empty()
                {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new("Sync now").min_size(vec2(0.0, 36.0)))
                            .clicked()
                        {
                            sync.sync_now();
                        }
                    });
                }
            }
        });
    }

    fn show_mobile_bottom_nav(
        &mut self,
        context: &egui::Context,
        palette: Palette,
        sync_pending: bool,
        intents: &mut Vec<Intent>,
    ) {
        egui::TopBottomPanel::bottom("mobile-bottom-nav")
            .exact_height(mobile::BOTTOM_NAV_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(palette.sidebar)
                    .inner_margin(egui::Margin::symmetric(4, 4))
                    .stroke(Stroke::new(1.0_f32, palette.border)),
            )
            .show(context, |ui| {
                let tab_w = (ui.available_width() / 5.0).max(52.0);
                let tab_h = mobile::BOTTOM_NAV_HEIGHT - 8.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let tabs = [
                        (MobileScreen::Pages, "☰", "Pages", true),
                        (
                            MobileScreen::Document,
                            "📄",
                            "Page",
                            self.selected.is_some(),
                        ),
                        (MobileScreen::Search, "🔍", "Search", true),
                        (MobileScreen::Assistant, "✦", "AI", true),
                        (
                            MobileScreen::Sync,
                            if sync_pending { "⇄ •" } else { "⇄" },
                            "Sync",
                            true,
                        ),
                    ];
                    for (screen, icon, label, enabled) in tabs {
                        let active = self.mobile_screen == screen;
                        let color = if !enabled {
                            palette.muted.linear_multiply(0.5)
                        } else if active {
                            palette.accent
                        } else {
                            palette.muted
                        };
                        let text = RichText::new(format!("{icon}\n{label}"))
                            .size(11.5)
                            .color(color);
                        let fill = if active {
                            palette.accent_soft
                        } else {
                            Color32::TRANSPARENT
                        };
                        let resp = ui.add_enabled(
                            enabled,
                            egui::Button::new(text)
                                .fill(fill)
                                .stroke(Stroke::NONE)
                                .corner_radius(10)
                                .min_size(vec2(tab_w, tab_h)),
                        );
                        if resp.clicked() {
                            match screen {
                                MobileScreen::Pages => self.set_mobile_screen(MobileScreen::Pages),
                                MobileScreen::Document => {
                                    self.set_mobile_screen(MobileScreen::Document)
                                }
                                MobileScreen::Search => intents.push(Intent::Search),
                                MobileScreen::Assistant => {
                                    if self.mobile_screen == MobileScreen::Assistant {
                                        self.close_mobile_overlay();
                                    } else {
                                        self.open_mobile_screen(MobileScreen::Assistant);
                                    }
                                }
                                MobileScreen::Sync => intents.push(Intent::Sync),
                                _ => {}
                            }
                        }
                    }
                });
            });
    }

    fn show_mobile_editor_accessory(
        &mut self,
        context: &egui::Context,
        palette: Palette,
        intents: &mut Vec<Intent>,
    ) {
        let Some(page_id) = self.selected else {
            return;
        };
        let (focused_block, outline_len, touch_selecting) = self
            .editors
            .get(&page_id)
            .map(|editor| {
                let len = editor.document.as_ref().map_or(0, |d| d.outline.len());
                (editor.last_focused_block, len, editor.touch_selecting)
            })
            .unwrap_or((None, 0, false));

        egui::TopBottomPanel::bottom("mobile-editor-accessory")
            .exact_height(mobile::EDITOR_ACCESSORY_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(palette.sidebar)
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .stroke(Stroke::new(1.0_f32, palette.border)),
            )
            .show(context, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("mobile-editor-accessory-scroll")
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .add(egui::Button::new("+ Blok").min_size(vec2(64.0, 36.0)))
                                .clicked()
                            {
                                let position =
                                    focused_block.map(|(_, pos)| pos + 1).unwrap_or(outline_len);
                                intents.push(Intent::Action(Action::InsertBlock {
                                    column_anchor: None,
                                    page: page_id,
                                    position,
                                    kind: BlockKind::Text,
                                    content: String::new(),
                                    text_styles: Vec::new(),
                                }));
                            }
                            if let Some((block_id, _)) = focused_block {
                                ui.persistent_menu_button(
                                    RichText::new("/ Tip").size(13.0),
                                    |ui| {
                                        for kind in BlockKind::ALL {
                                            if ui.button(kind.label()).clicked() {
                                                intents.push(Intent::Action(
                                                    Action::SetBlocksKind {
                                                        page: page_id,
                                                        blocks: vec![block_id],
                                                        kind,
                                                    },
                                                ));
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                                for (label, op) in [
                                    ("B", BulkBlockStyleOp::ToggleBold),
                                    ("I", BulkBlockStyleOp::ToggleItalic),
                                    ("U", BulkBlockStyleOp::ToggleUnderline),
                                    ("S", BulkBlockStyleOp::ToggleStrikethrough),
                                ] {
                                    if ui
                                        .add(
                                            egui::Button::new(RichText::new(label).strong())
                                                .min_size(vec2(38.0, 36.0)),
                                        )
                                        .clicked()
                                    {
                                        intents.push(Intent::Action(Action::FormatBlocks {
                                            page: page_id,
                                            blocks: vec![block_id],
                                            op,
                                        }));
                                    }
                                }
                            }
                            if ui
                                .add(egui::Button::new("↶").min_size(vec2(38.0, 36.0)))
                                .clicked()
                            {
                                intents.push(Intent::Undo);
                            }
                            if ui
                                .add(egui::Button::new("↷").min_size(vec2(38.0, 36.0)))
                                .clicked()
                            {
                                intents.push(Intent::Redo);
                            }
                            if ui
                                .add(
                                    egui::Button::new(if touch_selecting {
                                        "☑ Done"
                                    } else {
                                        "☑"
                                    })
                                    .fill(if touch_selecting {
                                        palette.accent_soft
                                    } else {
                                        palette.field
                                    })
                                    .min_size(vec2(38.0, 36.0)),
                                )
                                .clicked()
                                && let Some(editor) = self.editors.get_mut(&page_id)
                            {
                                editor.touch_selecting = !editor.touch_selecting;
                                if !editor.touch_selecting {
                                    editor.selected_blocks.clear();
                                }
                            }
                            if ui
                                .add(egui::Button::new("⌨⌄").min_size(vec2(42.0, 36.0)))
                                .clicked()
                                && let Some(focused) = context.memory(|m| m.focused())
                            {
                                context.memory_mut(|m| m.surrender_focus(focused));
                            }
                        });
                    });
            });
    }

    fn show_desktop(
        &mut self,
        context: &egui::Context,
        palette: Palette,
        sync_pending: bool,
        intents: &mut Vec<Intent>,
        assistant_actions: &mut Vec<crate::ui::assistant_panel::AssistantAction>,
    ) {
        let page_bar = self
            .selected
            .filter(|_| !self.trash)
            .and_then(|page| self.page_bar(page));
        show_window_chrome(
            context,
            palette,
            page_bar.as_ref(),
            self.sidebar_pinned,
            sync_pending,
            intents,
        );
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(palette.sidebar)
                    .inner_margin(egui::Margin::symmetric(16, 2)),
            )
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    if let Some(error) = &self.error {
                        ui.label(RichText::new(error).small().color(palette.danger));
                        if self.saves.failed && ui.small_button(text::RETRY_SAVE).clicked() {
                            intents.push(Intent::RetrySave);
                        }
                        if ui.small_button("×").clicked() {
                            self.error = None;
                        }
                    } else if let Some((notice, _)) = &self.notice {
                        small_label(ui, notice, palette.accent);
                    } else {
                        let (status, color) = if self.closing {
                            ("Saving changes before closing…", palette.muted)
                        } else if self.busy {
                            ("Working…", palette.muted)
                        } else if self.saves.failed {
                            (
                                "Save failed · Your changes are still in memory",
                                palette.danger,
                            )
                        } else if !self.saves.is_idle() {
                            ("Saving…", palette.muted)
                        } else {
                            (text::LOCAL_SAVED, palette.accent)
                        };
                        small_label(ui, status, color);
                        if self.saves.failed && ui.small_button(text::RETRY_SAVE).clicked() {
                            intents.push(Intent::RetrySave);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let active_count = self
                            .sidebar
                            .pages
                            .iter()
                            .filter(|page| page.trashed_by.is_none())
                            .count();
                        small_label(ui, &format!("{active_count} pages"), palette.muted);
                        let label = if self.assistant.is_running() {
                            "✦ Assistant…"
                        } else {
                            "✦ Assistant"
                        };
                        if quiet_button(ui, label, palette.muted)
                            .on_hover_text("Ask the AI assistant (Ctrl+J)")
                            .clicked()
                        {
                            intents.push(Intent::ToggleAssistant);
                        }
                    });
                });
            });
        let assistant_opacity = context.animate_bool(
            egui::Id::new("assistant-panel-opacity"),
            self.assistant.open,
        );
        if self.assistant.open {
            let panel_palette = crate::ui::assistant_panel::panel_palette(palette);
            let sidebar_width = if self.sidebar_pinned {
                config::SIDEBAR_WIDTH
            } else {
                0.0
            };
            let editor_space = context.available_rect().width() - sidebar_width;
            let assistant_max = (editor_space - 280.0).max(config::ASSISTANT_PANEL_MIN_WIDTH);
            egui::SidePanel::right("assistant")
                .default_width(config::ASSISTANT_PANEL_WIDTH)
                .width_range(config::ASSISTANT_PANEL_MIN_WIDTH..=assistant_max)
                .resizable(true)
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(palette.background)
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(context, |ui| {
                    egui::Frame::new()
                        .fill(panel_palette.background)
                        .corner_radius(18)
                        .inner_margin(egui::Margin::same(14))
                        .stroke(Stroke::new(1.0_f32, panel_palette.border))
                        .show(ui, |ui| {
                            ui.multiply_opacity(assistant_opacity);
                            *assistant_actions =
                                crate::ui::assistant_panel::show(ui, &mut self.assistant, palette);
                        });
                });
        }
        let available_area = context.available_rect();
        let sidebar_top = available_area.top();
        let sidebar_height = available_area.height();

        if self.sidebar_pinned {
            egui::SidePanel::left("sidebar")
                .default_width(config::SIDEBAR_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(palette.sidebar)
                        .corner_radius(16)
                        .outer_margin(egui::Margin::same(8))
                        .inner_margin(egui::Margin::same(16))
                        .stroke(Stroke::new(1.0_f32, palette.border)),
                )
                .show(context, |ui| {
                    ui.add_enabled_ui(self.ready && !self.busy && !self.closing, |ui| {
                        intents.extend(self.sidebar.show(
                            ui,
                            self.selected,
                            self.trash,
                            palette,
                            true,
                        ));
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.background)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(context, |ui| {
                if !self.ready {
                    ui.vertical_centered(|ui| {
                        ui.add_space(180.0);
                        if self.error.is_none() {
                            ui.spinner();
                            ui.label("Opening workspace…");
                        } else {
                            ui.heading("Could not open workspace");
                            ui.label(
                                "Check the error details and make sure the data folder is accessible.",
                            );
                            ui.label(self.data_directory.display().to_string());
                        }
                    });
                } else if self.trash {
                    intents.extend(self.show_trash(ui, palette));
                } else {
                    let (mut visible_pages, mut visible_databases) = {
                        let mut viewer = PageTabViewer {
                            editors: &mut self.editors,
                            editor_lru: &mut self.editor_lru,
                            sidebar: &self.sidebar,
                            pending_documents: &self.pending_documents,
                            databases: &mut self.databases,
                            database_lru: &mut self.database_lru,
                            database_loading: &mut self.database_loading,
                            property_drafts: &mut self.database_property_drafts,
                            title_drafts: &mut self.database_title_drafts,
                            value_drafts: &mut self.database_value_drafts,
                            visible_pages: Default::default(),
                            visible_databases: Default::default(),
                            busy: self.busy || self.closing,
                            palette,
                            intents,
                        };
                        let mut dock_style = DockStyle::from_egui(ui.style());
                        dock_style.tab_bar.bg_fill = palette.background;
                        dock_style.tab_bar.hline_color = palette.border;
                        dock_style.tab_bar.height = 32.0;
                        dock_style.tab.tab_body.bg_fill = palette.background;
                        dock_style.tab.tab_body.stroke = Stroke::NONE;
                        dock_style.tab.hline_below_active_tab_name = true;
                        for (tab, fill, text) in [
                            (&mut dock_style.tab.active, palette.code, palette.text),
                            (
                                &mut dock_style.tab.focused,
                                palette.accent,
                                palette.primary_text,
                            ),
                            (&mut dock_style.tab.hovered, palette.hover, palette.text),
                            (&mut dock_style.tab.inactive, palette.background, palette.muted),
                        ] {
                            tab.bg_fill = fill;
                            tab.text_color = text;
                            tab.outline_color = palette.border;
                            tab.corner_radius = egui::CornerRadius::same(9);
                        }
                        if self.dock.iter_all_tabs().take(2).count() == 1 {
                            dock_style.tab_bar.height = 0.0;
                        }
                        dock_style.overlay.feel.center_drop_coverage = 0.0;
                        dock_style.overlay.feel.window_drop_coverage = 0.0;
                        dock_style.overlay.overlay_type = OverlayType::HighlightedAreas;
                        dock_style.overlay.selection_color =
                            egui::Color32::from_rgba_unmultiplied(
                                palette.accent.r(),
                                palette.accent.g(),
                                palette.accent.b(),
                                190,
                            );
                        DockArea::new(&mut self.dock)
                            .id(egui::Id::new("noteon-page-dock"))
                            .style(dock_style)
                            .show_inside(ui, &mut viewer);
                        (viewer.visible_pages, viewer.visible_databases)
                    };
                    let active_page = self
                        .dock
                        .find_active_focused()
                        .map(|(_, tab)| tab.page_id)
                        .filter(|page| visible_pages.contains(page))
                        .or_else(|| self.selected.filter(|page| visible_pages.contains(page)))
                        .or_else(|| {
                            self.dock.iter_all_nodes().find_map(|(_, node)| {
                                if let egui_dock::Node::Leaf { active, tabs, .. } = node {
                                    tabs.get(active.0)
                                        .map(|tab| tab.page_id)
                                        .filter(|page| visible_pages.contains(page))
                                } else {
                                    None
                                }
                            })
                        });
                    if self.selected != active_page {
                        self.selected = active_page;
                        context.request_repaint();
                    }
                    if let Some(dialog_id) = self.page_dialog {
                        visible_pages.insert(dialog_id);
                        if let Some(parent) =
                            self.sidebar.page(dialog_id).and_then(|p| p.parent_id)
                        {
                            visible_databases.insert(parent);
                        }
                    }
                    self.evict_inactive_editors(&visible_pages);
                    self.evict_inactive_databases(&visible_databases);
                }
            });
        if !self.sidebar_pinned {
            let has_pointer = context.input(|i| i.pointer.has_pointer());
            let mouse_pos = if has_pointer {
                context.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()))
            } else {
                None
            };
            let pointer_down = context.input(|i| i.pointer.any_down());
            let is_open_prev = context
                .data(|d| d.get_temp::<bool>(egui::Id::new("sidebar_autohide_open")))
                .unwrap_or(false);

            let in_y_range = mouse_pos
                .is_some_and(|pos| pos.y >= sidebar_top && pos.y <= available_area.bottom());

            let in_sidebar = in_y_range
                && mouse_pos.is_some_and(|pos| {
                    if is_open_prev {
                        pos.x >= 0.0 && pos.x <= config::SIDEBAR_WIDTH + 8.0
                    } else {
                        !pointer_down && pos.x >= 0.0 && pos.x <= 14.0
                    }
                });

            let in_menu = crate::ui::menus::pointer_in_menu(context);
            let is_open = if is_open_prev {
                in_sidebar || in_menu
            } else {
                in_sidebar
            };

            context.data_mut(|d| {
                d.insert_temp(egui::Id::new("sidebar_autohide_open"), is_open);
            });

            let open_t = context.animate_bool(egui::Id::new("sidebar_autohide_anim"), is_open);

            if open_t < 0.99 {
                let strip_rect = egui::Rect::from_min_max(
                    egui::pos2(0.0, sidebar_top),
                    egui::pos2(3.0, available_area.bottom()),
                );
                let strip_color = if is_open {
                    palette.accent
                } else {
                    Color32::from_rgba_unmultiplied(
                        palette.border.r(),
                        palette.border.g(),
                        palette.border.b(),
                        80,
                    )
                };
                context
                    .layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::new("sidebar_strip"),
                    ))
                    .rect_filled(strip_rect, 0.0, strip_color);
            }

            if open_t > 0.001 {
                let x_pos = (open_t - 1.0) * config::SIDEBAR_WIDTH;
                egui::Area::new(egui::Id::new("sidebar_overlay"))
                    .fixed_pos(egui::pos2(x_pos, sidebar_top))
                    .order(egui::Order::Foreground)
                    .constrain(false)
                    .fade_in(false)
                    .show(context, |ui| {
                        ui.set_min_width(config::SIDEBAR_WIDTH);
                        ui.set_max_width(config::SIDEBAR_WIDTH);
                        ui.set_min_height(sidebar_height);
                        ui.set_max_height(sidebar_height);
                        egui::Frame::new()
                            .fill(palette.sidebar)
                            .corner_radius(16)
                            .shadow(ui.visuals().window_shadow)
                            .inner_margin(egui::Margin::same(16))
                            .stroke(Stroke::new(1.0_f32, palette.border))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.set_min_height(sidebar_height - 34.0);
                                ui.add_enabled_ui(
                                    self.ready && !self.busy && !self.closing,
                                    |ui| {
                                        intents.extend(self.sidebar.show(
                                            ui,
                                            self.selected,
                                            self.trash,
                                            palette,
                                            false,
                                        ));
                                    },
                                );
                            });
                    });
            }
        }
    }

    fn show_trash(&mut self, ui: &mut egui::Ui, palette: Palette) -> Vec<Intent> {
        let mut intents = Vec::new();
        let mobile = mobile::is_mobile(ui.ctx());
        ui.add_space(if mobile { 6.0 } else { 12.0 });

        let mut pages: Vec<_> = self
            .sidebar
            .pages
            .iter()
            .filter(|page| page.trashed_by == Some(page.id))
            .collect();

        let sort_id = egui::Id::new("trash_sort_mode");
        let current_sort = ui.ctx().data(|d| d.get_temp::<u8>(sort_id)).unwrap_or(0);

        match current_sort {
            0 => pages.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            }),
            1 => pages.sort_by(|a, b| {
                a.updated_at
                    .cmp(&b.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            }),
            2 => pages.sort_by(|a, b| {
                a.display_title()
                    .to_lowercase()
                    .cmp(&b.display_title().to_lowercase())
            }),
            _ => pages.sort_by(|a, b| {
                b.display_title()
                    .to_lowercase()
                    .cmp(&a.display_title().to_lowercase())
            }),
        }

        let show_trash_controls = |ui: &mut egui::Ui, intents: &mut Vec<Intent>, busy: bool| {
            let confirm_id = egui::Id::new("confirm_empty_trash");
            let confirming = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(confirm_id))
                .unwrap_or(false);

            let sort_label = match current_sort {
                0 => "⇅ Silinme: En yeni ▼",
                1 => "⇅ Silinme: En eski ▲",
                2 => "⇅ Başlık (A-Z)",
                _ => "⇅ Başlık (Z-A)",
            };

            ui.persistent_menu_button(RichText::new(sort_label).color(palette.muted), |ui| {
                if ui
                    .selectable_label(current_sort == 0, "Silinme: En yeni (Yeni → Eski)")
                    .clicked()
                {
                    ui.ctx().data_mut(|d| d.insert_temp(sort_id, 0));
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_sort == 1, "Silinme: En eski (Eski → Yeni)")
                    .clicked()
                {
                    ui.ctx().data_mut(|d| d.insert_temp(sort_id, 1));
                    ui.close_menu();
                }
                ui.separator();
                if ui
                    .selectable_label(current_sort == 2, "Başlık (A → Z)")
                    .clicked()
                {
                    ui.ctx().data_mut(|d| d.insert_temp(sort_id, 2));
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_sort == 3, "Başlık (Z → A)")
                    .clicked()
                {
                    ui.ctx().data_mut(|d| d.insert_temp(sort_id, 3));
                    ui.close_menu();
                }
            });

            if confirming {
                if ui
                    .button(
                        RichText::new("Evet, tümünü sil")
                            .color(palette.danger)
                            .strong(),
                    )
                    .clicked()
                {
                    intents.push(Intent::Action(Action::EmptyTrash));
                    ui.ctx().data_mut(|d| d.insert_temp(confirm_id, false));
                }
                if ui.button("İptal").clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(confirm_id, false));
                }
            } else {
                let empty_btn = egui::Button::new(
                    RichText::new("🗑  Çöpü tamamen boşalt").color(palette.danger),
                );
                if ui
                    .add_enabled(!busy, empty_btn)
                    .on_hover_text("Çöp kutusundaki tüm sayfaları kalıcı olarak sil")
                    .clicked()
                {
                    ui.ctx().data_mut(|d| d.insert_temp(confirm_id, true));
                }
            }
        };

        if mobile {
            ui.label(
                RichText::new(
                    "Buradaki sayfalar geri yüklenebilir veya kalıcı olarak silinebilir.",
                )
                .color(palette.muted),
            );
            if !pages.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    show_trash_controls(ui, &mut intents, self.busy);
                });
            }
        } else {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading(RichText::new("Trash").size(20.0));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Buradaki sayfalar geri yüklenebilir veya kalıcı olarak silinebilir.",
                        )
                        .color(palette.muted),
                    );
                });

                if !pages.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        show_trash_controls(ui, &mut intents, self.busy);
                    });
                }
            });
        }

        ui.add_space(if mobile { 12.0 } else { 20.0 });

        if pages.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.label(RichText::new("🗑").size(36.0));
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Çöp kutusu boş.")
                        .color(palette.muted)
                        .size(15.0),
                );
            });
        } else {
            let row_est_h = if mobile { 104.0 } else { 62.0 };
            egui::ScrollArea::vertical()
                .drag_to_scroll(mobile)
                .show_rows(ui, row_est_h, pages.len(), |ui, range| {
                    for index in range {
                        let page = pages[index];
                        egui::Frame::new()
                            .fill(palette.sidebar)
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .corner_radius(12)
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                palette.border.linear_multiply(0.5),
                            ))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                let icon = if page.icon.is_empty() {
                                    "📄"
                                } else {
                                    crate::ui::page_icon_text(&page.icon)
                                };
                                if mobile {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(icon).size(17.0));
                                        ui.vertical(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(page.display_title())
                                                        .strong()
                                                        .size(14.5),
                                                )
                                                .truncate(),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "Silinme: {}",
                                                    format_trash_date(page.updated_at)
                                                ))
                                                .small()
                                                .color(palette.muted),
                                            );
                                        });
                                    });
                                    ui.add_space(8.0);
                                    ui.horizontal_wrapped(|ui| {
                                        let restore_btn = primary_button("Geri yükle", palette);
                                        if ui.add_enabled(!self.busy, restore_btn).clicked() {
                                            intents.push(Intent::Action(Action::Restore(page.id)));
                                        }
                                        let delete_btn = egui::Button::new(
                                            RichText::new("Tamamen sil")
                                                .color(palette.danger)
                                                .size(13.0),
                                        )
                                        .min_size(vec2(0.0, 38.0));
                                        if ui.add_enabled(!self.busy, delete_btn).clicked() {
                                            intents.push(Intent::Action(
                                                Action::DeletePermanently(page.id),
                                            ));
                                        }
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(icon).size(15.0));
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(page.display_title())
                                                    .strong()
                                                    .size(13.5),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "Silinme: {}",
                                                    format_trash_date(page.updated_at)
                                                ))
                                                .small()
                                                .color(palette.muted),
                                            );
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let delete_btn = egui::Button::new(
                                                    RichText::new("Tamamen sil")
                                                        .color(palette.danger)
                                                        .size(12.0),
                                                );
                                                if ui
                                                    .add_enabled(!self.busy, delete_btn)
                                                    .on_hover_text("Bu sayfayı kalıcı olarak sil")
                                                    .clicked()
                                                {
                                                    intents.push(Intent::Action(
                                                        Action::DeletePermanently(page.id),
                                                    ));
                                                }

                                                ui.add_space(6.0);

                                                let restore_btn =
                                                    primary_button("Geri yükle", palette);
                                                if ui
                                                    .add_enabled(!self.busy, restore_btn)
                                                    .on_hover_text("Bu sayfayı geri yükle")
                                                    .clicked()
                                                {
                                                    intents.push(Intent::Action(Action::Restore(
                                                        page.id,
                                                    )));
                                                }
                                            },
                                        );
                                    });
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
        }
        intents
    }

    fn show_settings(&mut self, context: &egui::Context, palette: Palette) -> Vec<Intent> {
        #[cfg(windows)]
        if !self.settings_open {
            self.login_startup = None;
        }
        let mut intents = Vec::new();
        let mut settings_open = self.settings_open;
        let screen = context.screen_rect();
        let width = (screen.width() - 30.0).clamp(180.0, 560.0);
        egui::Window::new("Workspace settings")
            .frame(egui::Frame::window(&context.style()))
            .open(&mut settings_open)
            .resizable(false)
            .collapsible(false)
            .default_width(width)
            .max_width(width)
            .max_height((screen.height() - 40.0).max(135.0))
            .vscroll(false)
            .show(context, |ui| {
                intents.extend(self.show_settings_content(ui, context, palette, false));
            });
        self.settings_open = settings_open;
        intents
    }

    fn show_settings_content(
        &mut self,
        ui: &mut egui::Ui,
        context: &egui::Context,
        palette: Palette,
        mobile: bool,
    ) -> Vec<Intent> {
        let mut intents = Vec::new();
        ui.horizontal(|ui| {
            let tab_w = if mobile {
                ((ui.available_width() - 8.0) / 2.0).max(80.0)
            } else {
                0.0
            };
            let tab_h = if mobile { 40.0 } else { 24.0 };
            if ui
                .add_sized(
                    [tab_w, tab_h],
                    egui::Button::new("Data").selected(!self.settings_theme_tab),
                )
                .clicked()
            {
                self.settings_theme_tab = false;
            }
            if ui
                .add_sized(
                    [tab_w, tab_h],
                    egui::Button::new("Theme").selected(self.settings_theme_tab),
                )
                .clicked()
            {
                self.settings_theme_tab = true;
            }
        });
        ui.separator();
        ui.add_space(6.0);

        if self.settings_theme_tab {
            let active_highlight = if let Some((sec, start_time)) = self.settings_theme_highlight {
                let elapsed = start_time.elapsed().as_secs_f32();
                if elapsed < 3.5 {
                    context.request_repaint();
                    Some((sec, elapsed))
                } else {
                    None
                }
            } else {
                None
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Görünüm & Tema").size(20.0).strong());
                if ui
                    .button("↺ Tüm Renkleri Sıfırla")
                    .on_hover_text("Tüm özel renk ayarlarını varsayılana döndür")
                    .clicked()
                {
                    intents.push(Intent::ResetAllCustomTheme);
                }
            });
            ui.add_space(2.0);
            small_label(
                ui,
                "Renk özelleştirmeleri Açık ve Koyu mod için ayrı ayrı kaydedilir.",
                palette.muted,
            );
            ui.add_space(8.0);

            let custom = self.active_custom_theme().clone();
            let mut render_theme_sections = |ui: &mut egui::Ui| {
                show_theme_section(
                    ui,
                    ThemeSection::General,
                    (
                        "Genel & Temel Renkler",
                        "Tema modu, arka plan, ana vurgu ve genel kenarlıklar",
                    ),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        let mut selected_dark = self.dark;
                        let mut theme_changed = false;
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Tema Modu");
                            theme_changed |= ui
                                .radio_value(&mut selected_dark, false, "Açık (Light)")
                                .changed();
                            theme_changed |= ui
                                .radio_value(&mut selected_dark, true, "Koyu (Dark)")
                                .changed();
                        });
                        if theme_changed {
                            intents.push(Intent::SetTheme(selected_dark));
                        }

                        let mut background = self.background_color();
                        ui.horizontal_wrapped(|ui| {
                            if ui.color_edit_button_srgba(&mut background).changed() {
                                intents.push(Intent::SetBackground(background));
                            }
                            ui.label("Arka plan rengi");
                            ui.label(
                                RichText::new(Palette::to_setting(background))
                                    .monospace()
                                    .small()
                                    .color(palette.muted),
                            );
                        });

                        let mut accent = self.accent_color();
                        ui.horizontal_wrapped(|ui| {
                            if ui.color_edit_button_srgba(&mut accent).changed() {
                                intents.push(Intent::SetAccent(accent));
                            }
                            ui.label("Ana renk (Vurgu)");
                            ui.label(
                                RichText::new(Palette::to_setting(accent))
                                    .monospace()
                                    .small()
                                    .color(palette.muted),
                            );
                        });

                        show_color_row(
                            ui,
                            "Yumuşak vurgu rengi",
                            palette.accent_soft,
                            custom.accent_soft.as_deref(),
                            CustomColorKey::AccentSoft,
                            intents,
                            palette,
                        );

                        show_color_row(
                            ui,
                            "Genel kenarlık rengi",
                            palette.border,
                            custom.border.as_deref(),
                            CustomColorKey::Border,
                            intents,
                            palette,
                        );

                        show_color_row(
                            ui,
                            "Üzerine gelme / Hover rengi",
                            palette.hover,
                            custom.hover.as_deref(),
                            CustomColorKey::Hover,
                            intents,
                            palette,
                        );

                        let mut font_scale = self.font_scale;
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Yazı tipi boyutu");
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut font_scale,
                                        config::MIN_FONT_SCALE..=config::MAX_FONT_SCALE,
                                    )
                                    .step_by(0.05)
                                    .custom_formatter(|value, _| format!("{:.0}%", value * 100.0)),
                                )
                                .changed()
                            {
                                intents.push(Intent::SetFontScale(font_scale));
                            }
                        });
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Sidebar,
                    ("Kenar Çubuğu", "Sol panel arka planı ve gezinme listesi"),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Kenar çubuğu arka planı",
                            palette.sidebar,
                            custom.sidebar.as_deref(),
                            CustomColorKey::Sidebar,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "Başlık ve metin rengi",
                            palette.text,
                            custom.text.as_deref(),
                            CustomColorKey::Text,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "İkincil / Sönük öğeler",
                            palette.muted,
                            custom.muted.as_deref(),
                            CustomColorKey::Muted,
                            intents,
                            palette,
                        );
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Editor,
                    (
                        "Editör & Not İçeriği",
                        "Sayfa metinleri, başlıklar ve kod blokları",
                    ),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Metin rengi",
                            palette.text,
                            custom.text.as_deref(),
                            CustomColorKey::Text,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "İkincil / Sönük metin",
                            palette.muted,
                            custom.muted.as_deref(),
                            CustomColorKey::Muted,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "Kod bloğu arka planı",
                            palette.code,
                            custom.code.as_deref(),
                            CustomColorKey::Code,
                            intents,
                            palette,
                        );
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Header,
                    (
                        "Sayfa Başlığı & Gezinme",
                        "Sayfa üst başlığı, breadcrumb yolu ve ikonlar",
                    ),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Başlık metin rengi",
                            palette.text,
                            custom.text.as_deref(),
                            CustomColorKey::Text,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "Gezinme / Sönük yol rengi",
                            palette.muted,
                            custom.muted.as_deref(),
                            CustomColorKey::Muted,
                            intents,
                            palette,
                        );
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Gallery,
                    (
                        "Galeri Görünümü",
                        "Veritabanı galeri kartları ve çerçeveleri",
                    ),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Kart arka planı",
                            palette.gallery_card,
                            custom.gallery_card.as_deref(),
                            CustomColorKey::GalleryCard,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "Kart kenarlık rengi",
                            palette.gallery_border,
                            custom.gallery_border.as_deref(),
                            CustomColorKey::GalleryBorder,
                            intents,
                            palette,
                        );
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Board,
                    ("Pano (Kanban) Görünümü", "Pano sütunlarındaki kart öğeleri"),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Pano kartı arka planı",
                            palette.board_card,
                            custom.board_card.as_deref(),
                            CustomColorKey::BoardCard,
                            intents,
                            palette,
                        );
                    },
                );

                show_theme_section(
                    ui,
                    ThemeSection::Table,
                    (
                        "Tablo Görünümü",
                        "Veritabanı tablosu, hücre çizgileri ve satır vurguları",
                    ),
                    active_highlight,
                    palette,
                    &mut intents,
                    |ui, intents| {
                        show_color_row(
                            ui,
                            "Tablo çizgileri / Kenarlık",
                            palette.border,
                            custom.border.as_deref(),
                            CustomColorKey::Border,
                            intents,
                            palette,
                        );
                        show_color_row(
                            ui,
                            "Satır üzerine gelme (Hover)",
                            palette.hover,
                            custom.hover.as_deref(),
                            CustomColorKey::Hover,
                            intents,
                            palette,
                        );
                    },
                );
            };
            if mobile {
                render_theme_sections(ui);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("theme-settings-scroll")
                    .max_height(520.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_theme_sections(ui);
                    });
            }
        } else {
            #[cfg(windows)]
            if !mobile {
                let enabled = self.login_startup.get_or_insert_with(|| {
                    crate::platform::login_startup::enabled().unwrap_or(false)
                });
                let mut requested = *enabled;
                if ui
                    .checkbox(
                        &mut requested,
                        "Start in the background when I sign in to Windows",
                    )
                    .on_hover_text("Open Noteon from the notification area.")
                    .changed()
                {
                    match crate::platform::login_startup::set_enabled(requested) {
                        Ok(()) => *enabled = requested,
                        Err(error) => {
                            self.error = Some(format!("Could not update Windows startup: {error}"))
                        }
                    }
                }
                ui.separator();
            }
            ui.label(
                RichText::new("Your data stays on this device.")
                    .size(21.0)
                    .strong(),
            );
            ui.add_space(9.0);
            ui.label("No account or internet connection is required. Pages, the search index, and settings are stored in a local SQLite database.");
            ui.add_space(12.0);
            small_label(ui, "DATA FOLDER", palette.muted);
            let path = self.data_directory.display().to_string();
            ui.label(RichText::new(&path).monospace().small());
            if quiet_button(ui, "Copy folder path", palette.accent).clicked() {
                context.copy_text(path);
            }
            ui.separator();
            ui.add_enabled_ui(self.ready && !self.busy, |ui| {
                let btn_w = if mobile { ui.available_width() } else { 0.0 };
                let btn_h = if mobile { mobile::TOUCH_HEIGHT } else { 0.0 };
                if ui
                    .add(egui::Button::new("Back up workspace…").min_size(vec2(btn_w, btn_h)))
                    .clicked()
                {
                    intents.push(Intent::Action(Action::Backup));
                }
                if mobile {
                    ui.add_space(6.0);
                }
                if ui
                    .add_enabled(
                        !self.assistant.is_running(),
                        egui::Button::new("Restore a workspace backup…")
                            .min_size(vec2(btn_w, btn_h)),
                    )
                    .clicked()
                {
                    self.restore_confirm = true;
                }
                if self.restore_confirm {
                    ui.label("Restoring replaces the workspace with the selected backup. Noteon saves a recovery copy first.");
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Choose backup file…").clicked() {
                            self.restore_confirm = false;
                            intents.push(Intent::Action(Action::RestoreBackup));
                        }
                        if ui.button("Cancel").clicked() {
                            self.restore_confirm = false;
                        }
                    });
                }
                if mobile {
                    ui.add_space(6.0);
                }
                if ui
                    .add(egui::Button::new(text::IMPORT_MARKDOWN).min_size(vec2(btn_w, btn_h)))
                    .clicked()
                {
                    intents.push(Intent::Action(Action::Import));
                }
            });
            ui.add_space(8.0);
            small_label(
                ui,
                "Backups contain the workspace database. Keep imported attachments with the workspace data.",
                palette.muted,
            );
            ui.separator();
            let editor = self.selected.and_then(|id| self.editors.get(&id));
            let rendered_blocks = editor.map_or(0, |editor| editor.rendered_blocks);
            let cached_blocks = editor.map_or(0, |editor| editor.cache.blocks.len());
            small_label(
                ui,
                &format!(
                    "Visible blocks: {rendered_blocks}   ·   Cached blocks: {cached_blocks}   ·   Cache limit: {} blocks",
                    config::BLOCK_BATCH_SIZE * config::CACHED_BATCHES
                ),
                palette.muted,
            );
        }
        intents
    }

    fn show_mobile_help(&self, ui: &mut egui::Ui, palette: Palette) {
        egui::ScrollArea::vertical()
            .id_salt("mobile-help-scroll")
            .drag_to_scroll(true)
            .show(ui, |ui| {
                ui.add_space(6.0);
                for (title, body) in [
                    (
                        "Pages & Navigation",
                        "Use the bottom bar to switch between Pages, the active Page, Search, AI Assistant, and Local Sync. Tap the arrow next to a page to expand subpages, or tap … to move, duplicate, or trash a page.",
                    ),
                    (
                        "Tables, Boards & Galleries",
                        "Tap any row, card, or ↗ button to open a record page immediately. Use the top toolbar pills to switch views, filter, sort, or add properties. On Boards, use the group tabs at the top and tap … on a card to move it.",
                    ),
                    (
                        "Editing & Formatting",
                        "While typing, the bar above your keyboard lets you add blocks, switch block type (/), toggle Bold/Italic/Underline/Strikethrough, undo/redo, or dismiss the keyboard. Tap ⠿ beside any block for block actions.",
                    ),
                    (
                        "Slash Commands",
                        "Type /h1, /h2, /h3, /todo, /bullet, /number, /quote, /callout, /code, or /divider in an empty block.",
                    ),
                    (
                        "Local Network Sync",
                        "Pair your phone with desktop Noteon by scanning the QR code in Sync on the same Wi-Fi network.",
                    ),
                ] {
                    egui::Frame::new()
                        .fill(palette.sidebar)
                        .corner_radius(12)
                        .inner_margin(egui::Margin::same(14))
                        .stroke(Stroke::new(1.0_f32, palette.border))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new(title).strong().size(15.0));
                            ui.add_space(4.0);
                            ui.label(RichText::new(body).color(palette.muted));
                        });
                    ui.add_space(8.0);
                }
            });
    }

    fn show_help(&mut self, context: &egui::Context, palette: Palette) {
        egui::Window::new("Quick guide").open(&mut self.help_open).collapsible(false).resizable(false).default_width(480.0).show(context, |ui| {
            ui.add_space(8.0);
            egui::Grid::new("shortcuts").spacing(vec2(30.0, 12.0)).show(ui, |ui| {
                for (key, description) in [("Ctrl + N", "New page"), ("Ctrl + F", "Sayfada ara"), ("Ctrl + K", "Search all notes"), ("Ctrl + S", "Save now / retry"), ("Alt + ← / →", "Previous / next page"), ("Enter", "Split at cursor and add a block"), ("Shift + Enter", "New line in the same block"), ("Right-click the block menu", "Change type, move, or delete")] {
                    ui.label(RichText::new(key).monospace().color(palette.accent)); ui.label(description); ui.end_row();
                }
            });
            ui.add_space(13.0);
            ui.separator();
            ui.label("Type /h1, /h2, /h3, /todo, /bullet, /number, /quote, /callout, /code, or /divider in an empty block, then press Enter.");
            ui.add_space(8.0);
            small_label(ui, "# + Space, - + Space, [] + Space, and > + Space also change block type. Enter inserts a line break in code blocks.", palette.muted);
        });
    }

    fn page_bar(&self, id: PageId) -> Option<PageBar<'_>> {
        let page = self
            .sidebar
            .page(id)
            .filter(|page| page.trashed_by.is_none())?;
        let editor = self.editors.get(&id);
        let can_find = if page.is_database {
            self.databases
                .get(&id)
                .is_some_and(|database| database.view == DatabaseView::Table)
        } else {
            editor.is_some_and(|editor| editor.document.is_some())
        };
        Some(PageBar {
            actions: PageActions {
                page,
                can_find,
                history: editor.map_or(&[], |editor| editor.history.as_slice()),
            },
            breadcrumbs: self.sidebar.ancestors(id),
        })
    }

    fn show_page_dialog(&mut self, context: &egui::Context, palette: Palette) -> Vec<Intent> {
        let Some(dialog_page_id) = self.page_dialog else {
            return Vec::new();
        };

        if self
            .sidebar
            .page(dialog_page_id)
            .is_none_or(|p| p.trashed_by.is_some())
        {
            self.page_dialog = None;
            return Vec::new();
        }

        let mut intents = Vec::new();
        let mut close_dialog = false;
        let mut open_full_page = false;

        let screen = context.screen_rect();
        let mobile = mobile::is_mobile(context);
        let dialog_width = if mobile {
            screen.width()
        } else {
            (screen.width() * 0.72).clamp(580.0, 960.0)
        };
        let dialog_height = if mobile {
            screen.height()
        } else {
            (screen.height() * 0.85).clamp(420.0, 880.0)
        };

        let record_database_id = self
            .sidebar
            .page(dialog_page_id)
            .and_then(|page| page.parent_id)
            .filter(|parent| {
                self.sidebar
                    .page(*parent)
                    .is_some_and(|page| page.is_database)
            });
        if let Some(database_id) = record_database_id
            && !self.databases.contains_key(&database_id)
            && !self.database_loading.contains(&database_id)
        {
            intents.push(Intent::LoadDatabase(database_id));
        }

        let frame = if mobile {
            egui::Frame::new()
                .fill(palette.background)
                .inner_margin(egui::Margin::symmetric(8, 6))
        } else {
            egui::Frame::window(&context.style())
        };

        let modal = egui::Modal::new(egui::Id::new("noteon-page-dialog"))
            .backdrop_color(Color32::from_black_alpha(if mobile { 220 } else { 150 }))
            .frame(frame)
            .show(context, |ui| {
                if mobile {
                    ui.set_min_width((dialog_width - 16.0).max(160.0));
                    ui.set_max_width((dialog_width - 16.0).max(160.0));
                    ui.set_min_height((dialog_height - 12.0).max(160.0));
                    ui.set_max_height((dialog_height - 12.0).max(160.0));
                } else {
                    ui.set_min_width(dialog_width);
                    ui.set_max_width(dialog_width);
                    ui.set_min_height(dialog_height);
                    ui.set_max_height(dialog_height);
                }

                ui.horizontal_centered(|ui| {
                    if mobile && mobile::touch_icon_button(ui, "←", palette.text).clicked() {
                        close_dialog = true;
                    }
                    if !mobile {
                        show_page_navigation(ui, palette, &mut intents);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !mobile
                            && quiet_button(ui, "✕", palette.muted)
                                .on_hover_text("Kapat (Esc)")
                                .clicked()
                        {
                            close_dialog = true;
                        }
                        let (label, color, height) = if mobile {
                            ("↗  Tam sayfa", palette.accent, 40.0)
                        } else {
                            ("↗  Tam sayfa olarak aç", palette.muted, 28.0)
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(label).size(13.0).color(color))
                                    .min_size(vec2(0.0, height))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            open_full_page = true;
                        }
                        if let Some(bar) = self.page_bar(dialog_page_id) {
                            let layout = if mobile {
                                PageActionLayout::Compact {
                                    can_back: self.history_index > 0,
                                    can_forward: self.history_index + 1 < self.history.len(),
                                }
                            } else {
                                PageActionLayout::Expanded
                            };
                            bar.actions.show(ui, palette, layout, &mut intents);
                            bar.show_path(ui, palette, &mut intents);
                        }
                    });
                });
                ui.separator();

                if let Some(editor) = self.editors.get_mut(&dialog_page_id) {
                    let mut visible_dbs = std::collections::HashSet::new();
                    if let Some(db_id) = record_database_id {
                        visible_dbs.insert(db_id);
                    }
                    let mut db_ctx = crate::ui::editor::DatabaseContext {
                        record_database_id,
                        databases: &mut self.databases,
                        loading: &mut self.database_loading,
                        property_drafts: &mut self.database_property_drafts,
                        title_drafts: &mut self.database_title_drafts,
                        value_drafts: &mut self.database_value_drafts,
                        visible: &mut visible_dbs,
                        sidebar: Some(&self.sidebar),
                    };
                    intents.extend(editor.show_document_in_tab(
                        ui,
                        palette,
                        0xFFFF_FFFF_FFFF_FFFE,
                        &mut db_ctx,
                    ));
                } else {
                    if !self
                        .pending_documents
                        .values()
                        .any(|(page, _)| *page == dialog_page_id)
                    {
                        intents.push(Intent::LoadDocument(dialog_page_id));
                    }
                    ui.vertical_centered(|ui| {
                        ui.add_space(100.0);
                        ui.spinner();
                        ui.label("Sayfa yükleniyor…");
                    });
                }
            });

        if open_full_page {
            self.page_dialog = None;
            self.set_mobile_screen(MobileScreen::Document);
            self.open_page(dialog_page_id, None, true);
            if let Some(editor) = self.editors.get_mut(&dialog_page_id)
                && !mobile
            {
                editor.title_focus = true;
            }
        } else if close_dialog || modal.should_close() {
            self.page_dialog = None;
        }

        intents
    }
}

fn show_color_row(
    ui: &mut egui::Ui,
    label: &str,
    current_color: Color32,
    custom_val: Option<&str>,
    key: CustomColorKey,
    intents: &mut Vec<Intent>,
    palette: Palette,
) {
    ui.horizontal_wrapped(|ui| {
        let mut color = current_color;
        let is_custom = custom_val.is_some();
        if ui.color_edit_button_srgba(&mut color).changed() {
            intents.push(Intent::SetCustomThemeColor {
                key,
                value: Some(color),
            });
        }
        ui.label(label);
        if is_custom {
            ui.label(
                RichText::new(Palette::to_setting(current_color))
                    .monospace()
                    .small()
                    .color(palette.accent),
            );
            if ui
                .small_button("↺")
                .on_hover_text("Varsayılana döndür")
                .clicked()
            {
                intents.push(Intent::SetCustomThemeColor { key, value: None });
            }
        } else {
            ui.label(RichText::new("Varsayılan").small().color(palette.muted));
        }
    });
}

fn show_theme_section<F>(
    ui: &mut egui::Ui,
    section: ThemeSection,
    label: (&str, &str),
    active_highlight: Option<(ThemeSection, f32)>,
    palette: Palette,
    intents: &mut Vec<Intent>,
    content: F,
) where
    F: FnOnce(&mut egui::Ui, &mut Vec<Intent>),
{
    let (title, subtitle) = label;
    let is_highlighted = active_highlight.map(|(s, _)| s) == Some(section);
    let elapsed = active_highlight.map(|(_, e)| e).unwrap_or(0.0);
    let duration = ui.style().animation_time;
    let highlight = if duration > 0.0 {
        ((3.5 - elapsed) / duration).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let border_color = if is_highlighted {
        palette.border.lerp_to_gamma(palette.accent, highlight)
    } else {
        palette.border
    };
    let border_width = if is_highlighted { 1.0 + highlight } else { 1.0 };
    let frame_fill = if is_highlighted {
        palette
            .sidebar
            .lerp_to_gamma(palette.accent_soft, 0.6 * highlight)
    } else {
        palette.sidebar
    };

    let frame = egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(16))
        .corner_radius(12)
        .fill(frame_fill)
        .stroke(Stroke::new(border_width, border_color));

    let frame_resp = frame.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).strong().size(14.0));
                if !subtitle.is_empty() {
                    ui.label(RichText::new(subtitle).small().color(palette.muted));
                }
            });
            if ui
                .small_button("↺ Bölümü Sıfırla")
                .on_hover_text("Bu bölümün renklerini varsayılana döndür")
                .clicked()
            {
                intents.push(Intent::ResetCustomThemeSection(section));
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        content(ui, intents);
    });

    if is_highlighted {
        frame_resp.response.scroll_to_me(Some(egui::Align::Center));
    }
    ui.add_space(8.0);
}

struct PageBar<'a> {
    actions: PageActions<'a>,
    breadcrumbs: Vec<crate::ui::BreadcrumbItem>,
}

impl PageBar<'_> {
    fn show_path(&self, ui: &mut egui::Ui, palette: Palette, intents: &mut Vec<Intent>) {
        show_page_path(ui, self.actions.page, palette, &self.breadcrumbs, intents);
    }
}

fn show_window_chrome(
    context: &egui::Context,
    palette: Palette,
    page: Option<&PageBar<'_>>,
    sidebar_pinned: bool,
    sync_pending: bool,
    intents: &mut Vec<Intent>,
) {
    const HEIGHT: f32 = 34.0;
    egui::TopBottomPanel::top("window-chrome")
        .exact_height(HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(palette.sidebar)
                .inner_margin(egui::Margin::symmetric(8, 0)),
        )
        .show(context, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal_centered(|ui| {
                if !sidebar_pinned
                    && quiet_button(ui, "◫", palette.muted)
                        .on_hover_text("Pin sidebar")
                        .clicked()
                {
                    intents.push(Intent::ToggleSidebarPin);
                }
                if page.is_some() {
                    show_page_navigation(ui, palette, intents);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if quiet_button(ui, "×", palette.muted)
                        .on_hover_text("Close window")
                        .clicked()
                    {
                        context.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let maximized =
                        context.input(|input| input.viewport().maximized.unwrap_or(false));
                    if quiet_button(ui, if maximized { "❐" } else { "□" }, palette.muted)
                        .on_hover_text(if maximized {
                            "Restore window"
                        } else {
                            "Maximize"
                        })
                        .clicked()
                    {
                        toggle_maximized(context);
                    }
                    if quiet_button(ui, "−", palette.muted)
                        .on_hover_text("Minimize")
                        .clicked()
                    {
                        context.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    if sync_pending {
                        sync_pending_button(ui, palette, intents);
                    }
                    let drag_width = if let Some(page) = page {
                        page.actions
                            .show(ui, palette, PageActionLayout::Expanded, intents);
                        (ui.available_width() * 0.2)
                            .clamp(44.0, 160.0)
                            .min(ui.available_width())
                    } else {
                        ui.available_width()
                    };
                    let (drag_rect, response) = ui.allocate_exact_size(
                        vec2(drag_width.max(0.0), HEIGHT),
                        egui::Sense::click_and_drag(),
                    );
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        context.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if response.double_clicked() {
                        toggle_maximized(context);
                    }
                    if let Some(page) = page {
                        page.show_path(ui, palette, intents);
                    } else {
                        ui.painter().with_clip_rect(drag_rect).text(
                            drag_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            config::APP_NAME,
                            egui::FontId::proportional(12.0),
                            palette.muted,
                        );
                    }
                });
            });
        });
}

fn sync_pending_button(ui: &mut egui::Ui, palette: Palette, intents: &mut Vec<Intent>) {
    let response = ui
        .add(
            egui::Button::new("")
                .min_size(vec2(28.0, 28.0))
                .frame(false),
        )
        .on_hover_text("Changes are waiting to sync")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let center = response.rect.center();
    let outline = [
        (8.0, 4.5),
        (-6.0, 4.5),
        (-8.4, 3.3),
        (-9.0, 0.6),
        (-7.7, -1.4),
        (-5.5, -2.1),
        (-4.0, -5.2),
        (-1.2, -6.5),
        (1.9, -5.7),
        (3.8, -3.6),
        (4.2, -1.7),
        (6.0, -2.0),
        (8.2, -0.8),
        (9.0, 1.1),
        (8.8, 3.2),
        (8.0, 4.5),
    ];
    ui.painter().add(egui::Shape::line(
        outline
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        Stroke::new(1.5_f32, palette.accent),
    ));
    if response.clicked() {
        intents.push(Intent::Sync);
    }
}

fn toggle_maximized(context: &egui::Context) {
    let maximized = context.input(|input| input.viewport().maximized.unwrap_or(false));
    context.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
}

#[cfg(test)]
mod toolbar_tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    fn text_positions(output: &egui::FullOutput, label: &str) -> Vec<Pos2> {
        fn collect(shape: &Shape, clip: Rect, label: &str, positions: &mut Vec<Pos2>) {
            match shape {
                Shape::Text(text) if text.galley.text() == label => {
                    let position = text.pos + text.galley.size() * 0.5;
                    if clip.contains(position) {
                        positions.push(position);
                    }
                }
                Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, clip, label, positions);
                    }
                }
                _ => {}
            }
        }
        let mut positions = Vec::new();
        for shape in &output.shapes {
            collect(&shape.shape, shape.clip_rect, label, &mut positions);
        }
        positions
    }

    fn click(position: Pos2) -> Vec<Event> {
        let mut events = vec![Event::PointerMoved(position)];
        events.extend([true, false].map(|pressed| Event::PointerButton {
            pos: position,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }));
        events
    }

    #[test]
    fn workspace_uses_one_toolbar_with_working_navigation_and_page_actions() {
        for mobile_mode in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut repository =
                crate::storage::Repository::open(&directory.path().join(config::DATABASE_FILE))
                    .unwrap();
            let parent = repository.create_page(None, "Parent note").unwrap();
            let page = repository
                .create_page(Some(parent), "Current note")
                .unwrap();
            let database = repository.create_database(Some(parent)).unwrap();
            let context = egui::Context::default();
            let creation = eframe::CreationContext::_new_kittest(context.clone());
            let mut app =
                NoteonApp::with_data_directory(&creation, Ok(directory.path().to_owned()));
            mobile::set_mobile_mode(&context, mobile_mode);
            app.sidebar.set_pages(repository.list_pages().unwrap());
            app.ready = true;
            app.selected = Some(page);
            app.set_mobile_screen(MobileScreen::Document);
            app.dock = egui_dock::DockState::new(vec![PageTab {
                page_id: page,
                instance_id: 1,
            }]);
            app.editors
                .entry(page)
                .or_default()
                .bind(repository.document(page).unwrap(), 1, None);
            app.databases
                .insert(database, repository.database(database).unwrap());

            let screen = Rect::from_min_size(
                Pos2::ZERO,
                vec2(if mobile_mode { 330.0 } else { 820.0 }, 680.0),
            );
            let input = |events| RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut frame = |events| {
                let mut intents = Vec::new();
                let output = context.run(input(events), |context| {
                    let palette = app.current_palette();
                    if mobile_mode {
                        app.show_mobile(context, palette, true, &mut intents, &mut Vec::new());
                    } else {
                        app.show_desktop(context, palette, true, &mut intents, &mut Vec::new());
                    }
                });
                (output, intents)
            };
            frame(Vec::new());
            let (output, _) = frame(Vec::new());
            let bar_height = if mobile_mode {
                mobile::TOP_BAR_HEIGHT
            } else {
                34.0
            };
            let in_bar = |pos: &Pos2| pos.y < bar_height;
            let menu_positions = text_positions(&output, "···");
            assert_eq!(menu_positions.len(), 1);
            assert!(in_bar(&menu_positions[0]));
            let title_positions = text_positions(&output, "Current note");
            assert_eq!(title_positions.iter().filter(|pos| in_bar(pos)).count(), 1);
            let breadcrumb = text_positions(&output, "Parent note")
                .into_iter()
                .find(in_bar)
                .unwrap();
            let (_, intents) = frame(click(breadcrumb));
            assert!(
                intents
                    .iter()
                    .any(|intent| matches!(intent, Intent::Open(id, None) if *id == parent))
            );

            if mobile_mode {
                let find = text_positions(&output, "🔍")
                    .into_iter()
                    .find(in_bar)
                    .unwrap();
                let (_, intents) = frame(click(find));
                assert!(
                    intents
                        .iter()
                        .any(|intent| matches!(intent, Intent::FindOnPage(id) if *id == page))
                );
                frame(click(menu_positions[0]));
                let (menu, _) = frame(Vec::new());
                for action in ["☆  Add to favorites", "↶  Undo", "⤢  Full width"] {
                    assert!(!text_positions(&menu, action).is_empty(), "{action}");
                }
            } else {
                let width = text_positions(&output, "⤢")
                    .into_iter()
                    .find(in_bar)
                    .unwrap();
                let (_, intents) = frame(click(width));
                assert!(
                    intents
                        .iter()
                        .any(|intent| matches!(intent, Intent::TogglePageWidth(id) if *id == page))
                );
                let maximize = text_positions(&output, "□")
                    .into_iter()
                    .find(in_bar)
                    .unwrap();
                let (output, _) = frame(click(maximize));
                assert!(
                    output.viewport_output[&egui::ViewportId::ROOT]
                        .commands
                        .iter()
                        .any(|command| matches!(command, egui::ViewportCommand::Maximized(true)))
                );
                let drag_start = Pos2::new(width.x - 90.0, width.y);
                frame(vec![Event::PointerMoved(drag_start)]);
                frame(vec![Event::PointerButton {
                    pos: drag_start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                }]);
                let drag_end = drag_start + vec2(16.0, 0.0);
                let (output, _) = frame(vec![Event::PointerMoved(drag_end)]);
                assert!(
                    output.viewport_output[&egui::ViewportId::ROOT]
                        .commands
                        .iter()
                        .any(|command| matches!(command, egui::ViewportCommand::StartDrag))
                );
                frame(vec![Event::PointerButton {
                    pos: drag_end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }]);
            }

            app.page_dialog = Some(page);
            let mut dialog = egui::FullOutput::default();
            for _ in 0..2 {
                dialog = context.run(input(Vec::new()), |context| {
                    app.show_page_dialog(context, app.current_palette());
                });
            }
            let menu_positions = text_positions(&dialog, "···");
            assert_eq!(menu_positions.len(), 1);
            let ancestor = text_positions(&dialog, "Parent note")[0];
            let open_full_page = text_positions(
                &dialog,
                if mobile_mode {
                    "↗  Tam sayfa"
                } else {
                    "↗  Tam sayfa olarak aç"
                },
            )[0];
            assert!(
                (ancestor.y - menu_positions[0].y).abs() < 5.0,
                "mobile={mobile_mode}, path={ancestor:?}, menu={menu_positions:?}"
            );
            assert!((open_full_page.y - menu_positions[0].y).abs() < 3.0);

            if !mobile_mode {
                app.page_dialog = None;
                let [_, leaf] = app.dock.main_surface_mut().split_right(
                    egui_dock::NodeIndex::root(),
                    0.5,
                    vec![PageTab {
                        page_id: database,
                        instance_id: 2,
                    }],
                );
                app.dock
                    .set_focused_node_and_surface((egui_dock::SurfaceIndex::main(), leaf));
                let render = |app: &mut NoteonApp, events, intents: &mut Vec<Intent>| {
                    context.run(input(events), |context| {
                        app.show_desktop(
                            context,
                            app.current_palette(),
                            false,
                            intents,
                            &mut Vec::new(),
                        );
                    })
                };
                let mut intents = Vec::new();
                render(&mut app, Vec::new(), &mut intents);
                let output = render(&mut app, Vec::new(), &mut intents);
                assert_eq!(app.selected, Some(database));
                assert!(
                    text_positions(&output, "▦  New database")
                        .into_iter()
                        .any(|pos| in_bar(&pos))
                );
                assert_eq!(text_positions(&output, "···").len(), 1);
                let width = text_positions(&output, "⤢")
                    .into_iter()
                    .find(in_bar)
                    .unwrap();
                intents.clear();
                render(&mut app, click(width), &mut intents);
                assert!(intents.iter().any(
                    |intent| matches!(intent, Intent::TogglePageWidth(id) if *id == database)
                ));

                // A surviving tab can be visible before egui assigns keyboard focus to its pane.
                app.dock = egui_dock::DockState::new(vec![PageTab {
                    page_id: database,
                    instance_id: 2,
                }]);
                assert!(app.dock.find_active_focused().is_none());
                app.selected = Some(page);
                render(&mut app, Vec::new(), &mut intents);
                let output = render(&mut app, Vec::new(), &mut intents);
                assert_eq!(app.selected, Some(database));
                assert!(
                    text_positions(&output, "▦  New database")
                        .into_iter()
                        .any(|pos| in_bar(&pos))
                );
            }
        }
    }
}

struct PageTabViewer<'a> {
    editors:
        &'a mut std::collections::HashMap<crate::domain::model::PageId, crate::ui::editor::Editor>,
    editor_lru: &'a mut std::collections::VecDeque<crate::domain::model::PageId>,
    sidebar: &'a crate::ui::sidebar::Sidebar,
    pending_documents:
        &'a std::collections::HashMap<u64, (crate::domain::model::PageId, Option<usize>)>,
    databases: &'a mut std::collections::HashMap<
        crate::domain::model::PageId,
        crate::domain::model::DatabaseData,
    >,
    database_lru: &'a mut std::collections::VecDeque<crate::domain::model::PageId>,
    database_loading: &'a mut std::collections::HashSet<crate::domain::model::PageId>,
    property_drafts: &'a mut std::collections::HashMap<i64, (String, String)>,
    title_drafts: &'a mut std::collections::HashMap<crate::domain::model::PageId, String>,
    value_drafts: &'a mut std::collections::HashMap<(crate::domain::model::PageId, i64), String>,
    visible_pages: std::collections::HashSet<crate::domain::model::PageId>,
    visible_databases: std::collections::HashSet<crate::domain::model::PageId>,
    busy: bool,
    palette: Palette,
    intents: &'a mut Vec<Intent>,
}

impl TabViewer for PageTabViewer<'_> {
    type Tab = PageTab;

    fn id(&mut self, page: &mut Self::Tab) -> egui::Id {
        egui::Id::new(("noteon-page-tab", page.instance_id))
    }

    fn title(&mut self, page: &mut Self::Tab) -> egui::WidgetText {
        self.sidebar.page(page.page_id).map_or_else(
            || "Page".into(),
            |page| {
                if page.icon.is_empty() {
                    page.display_title().to_string().into()
                } else {
                    format!(
                        "{} {}",
                        crate::ui::page_icon_text(&page.icon),
                        page.display_title()
                    )
                    .into()
                }
            },
        )
    }

    fn ui(&mut self, ui: &mut egui::Ui, page: &mut Self::Tab) {
        let page_id = page.page_id;
        let target_instance = page.instance_id;
        let panel_rect = ui.max_rect();
        let drop_response = ui.interact(
            panel_rect,
            ui.id().with(("sidebar-page-drop", page.instance_id)),
            egui::Sense::hover(),
        );
        let hovered_page = drop_response.dnd_hover_payload::<crate::domain::model::PageId>();
        let pointer = ui.ctx().pointer_interact_pos();
        let drop_side = pointer.and_then(|position| dock_drop_side(panel_rect, position));
        if hovered_page.is_some()
            && let (Some(_dragged_page), Some(side)) = (hovered_page, drop_side)
        {
            let preview = dock_preview_rect(panel_rect, side);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.id().with(("sidebar-page-drop-preview", target_instance)),
            ));
            painter.with_clip_rect(panel_rect).rect_filled(
                preview,
                6.0,
                egui::Color32::from_rgba_unmultiplied(
                    self.palette.accent.r(),
                    self.palette.accent.g(),
                    self.palette.accent.b(),
                    110,
                ),
            );
            painter.with_clip_rect(panel_rect).rect_stroke(
                preview,
                6.0,
                Stroke::new(2.0_f32, self.palette.accent),
                egui::StrokeKind::Inside,
            );
            if let Some(released_page) =
                drop_response.dnd_release_payload::<crate::domain::model::PageId>()
            {
                self.intents
                    .push(Intent::DockPage(*released_page, target_instance, side));
            }
        }
        self.render_page(ui, page_id, target_instance);
    }

    fn closeable(&mut self, _page: &mut Self::Tab) -> bool {
        true
    }

    fn on_close(&mut self, page: &mut Self::Tab) -> bool {
        self.intents.push(Intent::ClosePageTab(page.page_id));
        true
    }

    fn scroll_bars(&self, _page: &Self::Tab) -> [bool; 2] {
        [false, false]
    }
}

impl PageTabViewer<'_> {
    fn render_page(
        &mut self,
        ui: &mut egui::Ui,
        page_id: crate::domain::model::PageId,
        target_instance: u64,
    ) {
        self.visible_pages.insert(page_id);
        self.editor_lru.retain(|candidate| *candidate != page_id);
        self.editor_lru.push_back(page_id);

        let record_database_id = self
            .sidebar
            .page(page_id)
            .and_then(|page| page.parent_id)
            .filter(|parent| {
                self.sidebar
                    .page(*parent)
                    .is_some_and(|page| page.is_database)
            });
        if let Some(database_id) = record_database_id {
            self.visible_databases.insert(database_id);
            self.database_lru
                .retain(|candidate| *candidate != database_id);
            self.database_lru.push_back(database_id);
        }
        if let Some(database_id) = record_database_id
            && !self.databases.contains_key(&database_id)
            && !self.database_loading.contains(&database_id)
        {
            self.intents.push(Intent::LoadDatabase(database_id));
        }

        if let Some(page) = self.sidebar.page(page_id).filter(|page| page.is_database) {
            self.visible_databases.insert(page_id);
            self.database_lru.retain(|candidate| *candidate != page_id);
            self.database_lru.push_back(page_id);
            if let Some(database) = self.databases.get_mut(&page_id) {
                crate::ui::database::show(
                    ui,
                    database,
                    Some(&page.icon),
                    page.full_width,
                    self.busy,
                    self.palette,
                    self.intents,
                    &mut crate::ui::database::Drafts {
                        properties: self.property_drafts,
                        titles: self.title_drafts,
                        values: self.value_drafts,
                    },
                );
            } else if self.database_loading.contains(&page_id) {
                ui.vertical_centered(|ui| {
                    ui.add_space(130.0);
                    ui.spinner();
                    ui.label("Loading database…");
                });
            } else {
                self.intents.push(Intent::LoadDatabase(page_id));
            }
            return;
        }

        if let Some(editor) = self.editors.get_mut(&page_id)
            && editor
                .document
                .as_ref()
                .is_some_and(|document| document.page.id == page_id)
        {
            self.intents.extend(editor.show_document_in_tab(
                ui,
                self.palette,
                target_instance,
                &mut crate::ui::editor::DatabaseContext {
                    record_database_id,
                    databases: self.databases,
                    loading: self.database_loading,
                    property_drafts: self.property_drafts,
                    title_drafts: self.title_drafts,
                    value_drafts: self.value_drafts,
                    visible: &mut self.visible_databases,
                    sidebar: Some(self.sidebar),
                },
            ));
        } else if self
            .pending_documents
            .values()
            .any(|(pending_page, _)| *pending_page == page_id)
        {
            ui.vertical_centered(|ui| {
                ui.add_space(130.0);
                ui.spinner();
                ui.label("Opening page…");
            });
        } else {
            self.intents.push(Intent::LoadDocument(page_id));
        }
    }
}

fn dock_drop_side(rect: egui::Rect, pointer: egui::Pos2) -> Option<DockSide> {
    if !rect.contains(pointer) {
        return None;
    }
    let horizontal = (pointer.x - rect.left()) / rect.width().max(1.0);
    let vertical = (pointer.y - rect.top()) / rect.height().max(1.0);
    let candidates = [
        (horizontal, DockSide::Left),
        (1.0 - horizontal, DockSide::Right),
        (vertical, DockSide::Top),
        (1.0 - vertical, DockSide::Bottom),
    ];
    candidates
        .into_iter()
        .filter(|(distance, _)| *distance <= 0.24)
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, side)| side)
}

fn dock_preview_rect(rect: egui::Rect, side: DockSide) -> egui::Rect {
    match side {
        DockSide::Left => {
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.center().x, rect.max.y))
        }
        DockSide::Right => {
            egui::Rect::from_min_max(egui::pos2(rect.center().x, rect.min.y), rect.max)
        }
        DockSide::Top => {
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.center().y))
        }
        DockSide::Bottom => {
            egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.center().y), rect.max)
        }
    }
}

fn format_trash_date(timestamp: i64) -> String {
    let Some(date_time) =
        chrono::DateTime::from_timestamp(timestamp, 0).map(|utc| utc.with_timezone(&chrono::Local))
    else {
        return "—".to_owned();
    };
    use chrono::{Datelike, Timelike};
    let month = match date_time.month() {
        1 => "Oca",
        2 => "Şub",
        3 => "Mar",
        4 => "Nis",
        5 => "May",
        6 => "Haz",
        7 => "Tem",
        8 => "Ağu",
        9 => "Eyl",
        10 => "Eki",
        11 => "Kas",
        12 => "Ara",
        _ => "",
    };
    let today = chrono::Local::now().date_naive();
    if date_time.date_naive() == today {
        format!("Bugün {:02}:{:02}", date_time.hour(), date_time.minute())
    } else if date_time.year() == today.year() {
        format!(
            "{} {} {:02}:{:02}",
            date_time.day(),
            month,
            date_time.hour(),
            date_time.minute()
        )
    } else {
        format!(
            "{} {} {} {:02}:{:02}",
            date_time.day(),
            month,
            date_time.year(),
            date_time.hour(),
            date_time.minute()
        )
    }
}
