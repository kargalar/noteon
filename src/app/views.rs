use crate::ui::menus::PersistentMenuUi;
use eframe::egui::{self, Color32, RichText, Stroke, vec2};
use egui_dock::{DockArea, OverlayType, Style as DockStyle, TabViewer};

use crate::config;
use crate::ui::text;
use crate::ui::{
    CustomColorKey, DockSide, Intent, ThemeSection, palette::Palette, primary_button, quiet_button,
    small_label,
};
use crate::worker::Action;

use super::{NoteonApp, tabs::PageTab};

impl NoteonApp {
    pub(super) fn show(&mut self, context: &egui::Context) {
        let palette = self.current_palette();
        let mobile = cfg!(target_os = "android");
        let sync_pending = self
            .page_dialog
            .or(self.selected)
            .is_some_and(|page| self.page_waiting_for_sync(page));
        let mut intents = Vec::new();
        if mobile {
            egui::TopBottomPanel::top("mobile-toolbar")
                .frame(egui::Frame::new().fill(palette.sidebar).inner_margin(8))
                .show(context, |ui| {
                    ui.horizontal(|ui| {
                        let toggle = if self.mobile_sidebar {
                            "Editor"
                        } else {
                            "Pages"
                        };
                        if ui
                            .add_sized([58.0, 40.0], egui::Button::new(toggle))
                            .clicked()
                        {
                            self.mobile_sidebar = !self.mobile_sidebar;
                        }
                        if ui
                            .add_sized([56.0, 40.0], egui::Button::new("Search"))
                            .clicked()
                        {
                            intents.push(Intent::Search);
                        }
                        if ui
                            .add_sized([50.0, 40.0], egui::Button::new("Sync"))
                            .clicked()
                        {
                            intents.push(Intent::Sync);
                        }
                        ui.menu_button("More", |ui| {
                            for (label, intent) in [
                                ("New page", Intent::Action(Action::CreatePage(None))),
                                ("Settings", Intent::Settings),
                                ("Trash", Intent::Trash),
                                ("Find in page", Intent::FindInPage),
                                ("Assistant", Intent::ToggleAssistant),
                                ("Back", Intent::Back),
                                ("Forward", Intent::Forward),
                                ("Undo", Intent::Undo),
                                ("Redo", Intent::Redo),
                            ] {
                                if ui.button(label).clicked() {
                                    intents.push(intent);
                                    ui.close_menu();
                                }
                            }
                        });
                        if sync_pending {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    sync_pending_button(ui, palette, &mut intents);
                                },
                            );
                        }
                    });
                });
        } else {
            show_window_chrome(
                context,
                palette,
                self.selected.and_then(|id| self.sidebar.page(id)),
                self.sidebar_pinned,
                sync_pending,
                &mut intents,
            );
        }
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
                        if !mobile
                            && quiet_button(ui, label, palette.muted)
                                .on_hover_text("Ask the AI assistant (Ctrl+J)")
                                .clicked()
                        {
                            intents.push(Intent::ToggleAssistant);
                        }
                    });
                });
            });
        let mut assistant_actions = Vec::new();
        let assistant_opacity = context.animate_bool(
            egui::Id::new("assistant-panel-opacity"),
            self.assistant.open,
        );
        if self.assistant.open && !mobile {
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
                        .fill(palette.sidebar)
                        .corner_radius(16)
                        .outer_margin(egui::Margin::symmetric(8, 8))
                        .inner_margin(egui::Margin::same(16))
                        .stroke(Stroke::new(1.0_f32, palette.border)),
                )
                .show(context, |ui| {
                    ui.multiply_opacity(assistant_opacity);
                    assistant_actions =
                        crate::ui::assistant_panel::show(ui, &mut self.assistant, palette);
                });
        }
        let available_area = context.available_rect();
        let sidebar_top = available_area.top();
        let sidebar_height = available_area.height();

        if !mobile && self.sidebar_pinned {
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
            .frame(egui::Frame::new().fill(palette.background).inner_margin(egui::Margin::same(if mobile { 8 } else { 16 })))
            .show(context, |ui| {
                if !self.ready {
                    ui.vertical_centered(|ui| {
                        ui.add_space(180.0);
                        if self.error.is_none() {
                            ui.spinner();
                            ui.label("Opening workspace…");
                        } else {
                            ui.heading("Could not open workspace");
                            ui.label("Check the error details and make sure the data folder is accessible.");
                            ui.label(self.data_directory.display().to_string());
                        }
                    });
                } else if mobile && self.assistant.open {
                    assistant_actions = crate::ui::assistant_panel::show(ui, &mut self.assistant, palette);
                } else if mobile && self.mobile_sidebar {
                    ui.add_enabled_ui(!self.busy && !self.closing, |ui| {
                        intents.extend(self.sidebar.show(ui, self.selected, self.trash, palette, true));
                    });
                } else if self.trash {
                    intents.extend(self.show_trash(ui, palette));
                } else {
                    let (mut visible_pages, mut visible_databases) = {
                        let mut viewer = PageTabViewer {
                            editors: &mut self.editors,
                            editor_lru: &mut self.editor_lru,
                            sidebar: &self.sidebar,
                            selected: &mut self.selected,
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
                            intents: &mut intents,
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
                            (&mut dock_style.tab.focused, palette.accent, palette.primary_text),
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
                        dock_style.overlay.selection_color = egui::Color32::from_rgba_unmultiplied(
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
                    if let Some(dialog_id) = self.page_dialog {
                        visible_pages.insert(dialog_id);
                        if let Some(parent) = self.sidebar.page(dialog_id).and_then(|p| p.parent_id) {
                            visible_databases.insert(parent);
                        }
                    }
                    self.evict_inactive_editors(&visible_pages);
                    self.evict_inactive_databases(&visible_databases);
                }
            });
        if !mobile && !self.sidebar_pinned {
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
        if self.ready {
            self.persist_dock_layout();
        }
        intents.extend(self.search.show(context, palette));
        intents.extend(self.show_settings(context, palette));
        self.show_sync(context);
        self.show_help(context, palette);
        intents.extend(self.show_page_dialog(context, palette));
        self.handle_intents(intents, context);
        self.handle_assistant_actions(assistant_actions);
    }

    fn show_trash(&mut self, ui: &mut egui::Ui, palette: Palette) -> Vec<Intent> {
        let mut intents = Vec::new();
        ui.add_space(12.0);

        let mut pages: Vec<_> = self
            .sidebar
            .pages
            .iter()
            .filter(|page| page.trashed_by == Some(page.id))
            .collect();

        let sort_id = egui::Id::new("trash_sort_mode");
        let mut current_sort = ui.ctx().data(|d| d.get_temp::<u8>(sort_id)).unwrap_or(0);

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
                    let confirm_id = egui::Id::new("confirm_empty_trash");
                    let confirming = ui
                        .ctx()
                        .data(|d| d.get_temp::<bool>(confirm_id))
                        .unwrap_or(false);

                    if confirming {
                        ui.horizontal(|ui| {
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
                        });
                    } else {
                        let empty_btn = egui::Button::new(
                            RichText::new("🗑  Çöpü tamamen boşalt").color(palette.danger),
                        );
                        if ui
                            .add_enabled(!self.busy, empty_btn)
                            .on_hover_text("Çöp kutusundaki tüm sayfaları kalıcı olarak sil")
                            .clicked()
                        {
                            ui.ctx().data_mut(|d| d.insert_temp(confirm_id, true));
                        }
                    }

                    ui.add_space(12.0);

                    let sort_label = match current_sort {
                        0 => "⇅ Silinme: En yeni ▼",
                        1 => "⇅ Silinme: En eski ▲",
                        2 => "⇅ Başlık (A-Z)",
                        _ => "⇅ Başlık (Z-A)",
                    };

                    ui.persistent_menu_button(
                        RichText::new(sort_label).color(palette.muted),
                        |ui| {
                            if ui
                                .selectable_label(
                                    current_sort == 0,
                                    "Silinme: En yeni (Yeni → Eski)",
                                )
                                .clicked()
                            {
                                current_sort = 0;
                                ui.ctx().data_mut(|d| d.insert_temp(sort_id, 0));
                                ui.close_menu();
                            }
                            if ui
                                .selectable_label(
                                    current_sort == 1,
                                    "Silinme: En eski (Eski → Yeni)",
                                )
                                .clicked()
                            {
                                current_sort = 1;
                                ui.ctx().data_mut(|d| d.insert_temp(sort_id, 1));
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui
                                .selectable_label(current_sort == 2, "Başlık (A → Z)")
                                .clicked()
                            {
                                current_sort = 2;
                                ui.ctx().data_mut(|d| d.insert_temp(sort_id, 2));
                                ui.close_menu();
                            }
                            if ui
                                .selectable_label(current_sort == 3, "Başlık (Z → A)")
                                .clicked()
                            {
                                current_sort = 3;
                                ui.ctx().data_mut(|d| d.insert_temp(sort_id, 3));
                                ui.close_menu();
                            }
                        },
                    );
                });
            }
        });

        ui.add_space(20.0);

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
            egui::ScrollArea::vertical().show_rows(ui, 62.0, pages.len(), |ui, range| {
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
                            ui.horizontal(|ui| {
                                let icon = if page.icon.is_empty() {
                                    "📄"
                                } else {
                                    &page.icon
                                };
                                ui.label(RichText::new(icon).size(15.0));
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(page.display_title()).strong().size(13.5),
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

                                        let restore_btn = primary_button("Geri yükle", palette);
                                        if ui
                                            .add_enabled(!self.busy, restore_btn)
                                            .on_hover_text("Bu sayfayı geri yükle")
                                            .clicked()
                                        {
                                            intents.push(Intent::Action(Action::Restore(page.id)));
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        }
        intents
    }

    fn show_settings(&mut self, context: &egui::Context, palette: Palette) -> Vec<Intent> {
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
            .max_height((screen.height()-40.0).max(135.0))
            .vscroll(cfg!(target_os = "android"))
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(!self.settings_theme_tab, "Data").clicked() {
                        self.settings_theme_tab = false;
                    }
                    if ui.selectable_label(self.settings_theme_tab, "Theme").clicked() {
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

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Görünüm & Tema").size(20.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button("↺ Tüm Renkleri Sıfırla")
                                .on_hover_text("Tüm özel renk ayarlarını varsayılana döndür")
                                .clicked()
                            {
                                intents.push(Intent::ResetAllCustomTheme);
                            }
                        });
                    });
                    ui.add_space(2.0);
                    small_label(
                        ui,
                        "Renk özelleştirmeleri Açık ve Koyu mod için ayrı ayrı kaydedilir.",
                        palette.muted,
                    );
                    ui.add_space(8.0);

                    let custom = self.active_custom_theme().clone();

                    egui::ScrollArea::vertical()
                        .id_salt("theme-settings-scroll")
                        .max_height(520.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            // Section 1: General
                            show_theme_section(
                                ui,
                                ThemeSection::General,
                                ("Genel & Temel Renkler", "Tema modu, arka plan, ana vurgu ve genel kenarlıklar"),
                                active_highlight,
                                palette,
                                &mut intents,
                                |ui, intents| {
                                    let mut selected_dark = self.dark;
                                    let mut theme_changed = false;
                                    ui.horizontal(|ui| {
                                        ui.label("Tema Modu");
                                        theme_changed |= ui.radio_value(&mut selected_dark, false, "Açık (Light)").changed();
                                        theme_changed |= ui.radio_value(&mut selected_dark, true, "Koyu (Dark)").changed();
                                    });
                                    if theme_changed {
                                        intents.push(Intent::SetTheme(selected_dark));
                                    }

                                    let mut background = self.background_color();
                                    ui.horizontal(|ui| {
                                        if ui.color_edit_button_srgba(&mut background).changed() {
                                            intents.push(Intent::SetBackground(background));
                                        }
                                        ui.label("Arka plan rengi");
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(RichText::new(Palette::to_setting(background)).monospace().small().color(palette.muted));
                                        });
                                    });

                                    let mut accent = self.accent_color();
                                    ui.horizontal(|ui| {
                                        if ui.color_edit_button_srgba(&mut accent).changed() {
                                            intents.push(Intent::SetAccent(accent));
                                        }
                                        ui.label("Ana renk (Vurgu)");
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(RichText::new(Palette::to_setting(accent)).monospace().small().color(palette.muted));
                                        });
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
                                    ui.horizontal(|ui| {
                                        ui.label("Yazı tipi boyutu");
                                        if ui.add(
                                            egui::Slider::new(
                                                &mut font_scale,
                                                config::MIN_FONT_SCALE..=config::MAX_FONT_SCALE,
                                            )
                                            .step_by(0.05)
                                            .custom_formatter(|value, _| format!("{:.0}%", value * 100.0)),
                                        ).changed() {
                                            intents.push(Intent::SetFontScale(font_scale));
                                        }
                                    });
                                },
                            );

                            // Section 2: Sidebar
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

                            // Section 3: Editor
                            show_theme_section(
                                ui,
                                ThemeSection::Editor,
                                ("Editör & Not İçeriği", "Sayfa metinleri, başlıklar ve kod blokları"),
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

                            // Section 4: Header
                            show_theme_section(
                                ui,
                                ThemeSection::Header,
                                ("Sayfa Başlığı & Gezinme", "Sayfa üst başlığı, breadcrumb yolu ve ikonlar"),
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

                            // Section 5: Gallery
                            show_theme_section(
                                ui,
                                ThemeSection::Gallery,
                                ("Galeri Görünümü", "Veritabanı galeri kartları ve çerçeveleri"),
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

                            // Section 6: Board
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

                            // Section 7: Table
                            show_theme_section(
                                ui,
                                ThemeSection::Table,
                                ("Tablo Görünümü", "Veritabanı tablosu, hücre çizgileri ve satır vurguları"),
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
                        });
                } else {
                    ui.label(RichText::new("Your data stays on this device.").size(21.0).strong());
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
                        if ui.button("Back up workspace…").clicked() {
                            intents.push(Intent::Action(Action::Backup));
                        }
                        if ui.add_enabled(!self.assistant.is_running(), egui::Button::new("Restore a workspace backup…")).clicked() {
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
                        if ui.button(text::IMPORT_MARKDOWN).clicked() {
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
            });
        self.settings_open = settings_open;
        intents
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
        let mobile = cfg!(target_os = "android");
        let dialog_width = if mobile {
            (screen.width() - 32.0).max(170.0)
        } else {
            (screen.width() * 0.72).clamp(580.0, 960.0)
        };
        let dialog_height = if mobile {
            (screen.height() - 38.0).max(145.0)
        } else {
            (screen.height() * 0.85).clamp(420.0, 880.0)
        };

        let breadcrumbs = self.sidebar.ancestors(dialog_page_id);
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

        let frame = egui::Frame::window(&context.style());

        let modal = egui::Modal::new(egui::Id::new("noteon-page-dialog"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(frame)
            .show(context, |ui| {
                ui.set_min_width(dialog_width);
                ui.set_max_width(dialog_width);
                ui.set_min_height(dialog_height);
                ui.set_max_height(dialog_height);

                ui.horizontal(|ui| {
                    let full_page_btn = egui::Button::new(
                        RichText::new("↗  Tam sayfa olarak aç")
                            .font(egui::FontId::proportional(12.5))
                            .color(palette.muted),
                    )
                    .frame(false);
                    if ui
                        .add(full_page_btn)
                        .on_hover_text("Bu sayfayı tam sekmede aç")
                        .clicked()
                    {
                        open_full_page = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close_btn = egui::Button::new(
                            RichText::new("✕")
                                .font(egui::FontId::proportional(14.0))
                                .color(palette.muted),
                        )
                        .frame(false);
                        if ui.add(close_btn).on_hover_text("Kapat (Esc)").clicked() {
                            close_dialog = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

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
                    intents.extend(editor.show_with_database_context_in_tab(
                        ui,
                        palette,
                        &breadcrumbs,
                        0xFFFF_FFFF_FFFF_FFFE,
                        &mut db_ctx,
                    ));
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(100.0);
                        ui.spinner();
                        ui.label("Sayfa yükleniyor…");
                    });
                }
            });

        if open_full_page {
            self.page_dialog = None;
            self.open_page(dialog_page_id, None, true);
            if let Some(editor) = self.editors.get_mut(&dialog_page_id) {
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
    ui.horizontal(|ui| {
        let mut color = current_color;
        let is_custom = custom_val.is_some();
        if ui.color_edit_button_srgba(&mut color).changed() {
            intents.push(Intent::SetCustomThemeColor {
                key,
                value: Some(color),
            });
        }
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if is_custom {
                if ui
                    .small_button("↺")
                    .on_hover_text("Varsayılana döndür")
                    .clicked()
                {
                    intents.push(Intent::SetCustomThemeColor { key, value: None });
                }
                ui.label(
                    RichText::new(Palette::to_setting(current_color))
                        .monospace()
                        .small()
                        .color(palette.accent),
                );
            } else {
                ui.label(RichText::new("Varsayılan").small().color(palette.muted));
            }
        });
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
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).strong().size(14.0));
                });
                if !subtitle.is_empty() {
                    ui.label(RichText::new(subtitle).small().color(palette.muted));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("↺ Bölümü Sıfırla")
                    .on_hover_text("Bu bölümün renklerini varsayılana döndür")
                    .clicked()
                {
                    intents.push(Intent::ResetCustomThemeSection(section));
                }
            });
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

fn show_window_chrome(
    context: &egui::Context,
    palette: Palette,
    active_page: Option<&crate::domain::model::Page>,
    sidebar_pinned: bool,
    sync_pending: bool,
    intents: &mut Vec<Intent>,
) {
    egui::TopBottomPanel::top("window-chrome")
        .exact_height(34.0)
        .frame(
            egui::Frame::new()
                .fill(palette.sidebar)
                .inner_margin(egui::Margin::symmetric(8, 0)),
        )
        .show(context, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal_centered(|ui| {
                const CONTROLS_WIDTH: f32 = 100.0;
                if !sidebar_pinned
                    && quiet_button(ui, "◫", palette.muted)
                        .on_hover_text("Pin sidebar")
                        .clicked()
                {
                    intents.push(Intent::ToggleSidebarPin);
                }
                let controls_width = CONTROLS_WIDTH + if sync_pending { 32.0 } else { 0.0 };
                let (drag_rect, drag_response) = ui.allocate_exact_size(
                    vec2((ui.available_width() - controls_width).max(0.0), 34.0),
                    egui::Sense::click_and_drag(),
                );
                if drag_response.drag_started_by(egui::PointerButton::Primary) {
                    context.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag_response.double_clicked() {
                    toggle_maximized(context);
                }

                let mut title = egui::text::LayoutJob::simple_singleline(
                    active_page
                        .map_or(config::APP_NAME, |page| page.display_title())
                        .to_owned(),
                    egui::FontId::proportional(12.0),
                    palette.muted,
                );
                title.wrap.max_width = (drag_rect.width() - 24.0).max(1.0);
                title.wrap.max_rows = 1;
                title.wrap.break_anywhere = true;
                let label = ui.painter().layout_job(title);
                let position = egui::Align2::CENTER_CENTER
                    .anchor_size(drag_rect.center(), label.size())
                    .min;
                ui.painter()
                    .with_clip_rect(drag_rect)
                    .galley(position, label, palette.muted);

                if sync_pending {
                    sync_pending_button(ui, palette, intents);
                }
                if quiet_button(ui, "−", palette.muted)
                    .on_hover_text("Minimize")
                    .clicked()
                {
                    context.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                let maximized = context.input(|input| input.viewport().maximized.unwrap_or(false));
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
                if quiet_button(ui, "×", palette.muted)
                    .on_hover_text("Close window")
                    .clicked()
                {
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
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

struct PageTabViewer<'a> {
    editors:
        &'a mut std::collections::HashMap<crate::domain::model::PageId, crate::ui::editor::Editor>,
    editor_lru: &'a mut std::collections::VecDeque<crate::domain::model::PageId>,
    sidebar: &'a crate::ui::sidebar::Sidebar,
    selected: &'a mut Option<crate::domain::model::PageId>,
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
                    format!("{} {}", page.icon, page.display_title()).into()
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
        *self.selected = Some(page_id);
        self.visible_pages.insert(page_id);
        self.editor_lru.retain(|candidate| *candidate != page_id);
        self.editor_lru.push_back(page_id);
        let breadcrumbs = self.sidebar.ancestors(page_id);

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

        if self
            .sidebar
            .page(page_id)
            .is_some_and(|page| page.is_database)
        {
            self.visible_databases.insert(page_id);
            self.database_lru.retain(|candidate| *candidate != page_id);
            self.database_lru.push_back(page_id);
            if let Some(database) = self.databases.get_mut(&page_id) {
                let page_icon = self.sidebar.page(page_id).map(|p| p.icon.clone());
                crate::ui::database::show(
                    ui,
                    database,
                    page_icon.as_deref(),
                    &breadcrumbs,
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
            self.intents
                .extend(editor.show_with_database_context_in_tab(
                    ui,
                    self.palette,
                    &breadcrumbs,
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
                ui.label("Opening pageâ€¦");
            });
        } else {
            self.intents.push(Intent::Open(page_id, None));
        }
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
