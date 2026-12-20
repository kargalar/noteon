use super::block;
use crate::config::UNTITLED;
use crate::domain::model::{BlockKind, Document, Page, PageEdit};
use crate::ui::menus::{PersistentContextMenu, PersistentMenuUi};
use crate::ui::{Intent, ThemeSection, palette::Palette, quiet_button, text};
use crate::worker::Action;
use eframe::egui::{self, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, vec2};

#[derive(Clone, Copy)]
pub(super) struct Canvas {
    pub page_rect: Rect,
    pub width: f32,
    pub document_width: f32,
    pub inset: f32,
    pub widget_scope: Option<u64>,
}

pub(super) struct RecordPropertiesContext<'a> {
    pub record: Option<(&'a crate::domain::model::DatabaseData, i64)>,
    pub property_drafts: &'a mut std::collections::HashMap<i64, (String, String)>,
    pub title_drafts: &'a mut std::collections::HashMap<i64, String>,
    pub value_drafts: &'a mut std::collections::HashMap<(i64, i64), String>,
}

pub(super) struct HeaderOptions<'a> {
    pub(super) palette: Palette,
    pub(super) widget_scope: Option<u64>,
    pub(super) highlight: super::find::FindHighlight<'a>,
}

pub(super) fn show(
    ui: &mut Ui,
    document: &mut Document,
    title_focus: &mut bool,
    options: HeaderOptions<'_>,
    record_properties: RecordPropertiesContext<'_>,
) -> (Canvas, Vec<Intent>) {
    let HeaderOptions {
        palette,
        widget_scope,
        highlight,
    } = options;
    let super::find::FindHighlight {
        query: find_query,
        active_match: find_title_range,
    } = highlight;
    let page_rect = ui.max_rect().intersect(ui.clip_rect());
    let mut intents = Vec::new();
    let page = &mut document.page;
    let mut page_changed = false;
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let width = ui.available_width();
    let has_cover = page.cover != 0 || page.cover_image.is_some();
    if has_cover || !mobile {
        let cover_height = if has_cover {
            if mobile { 130.0 } else { 180.0 }
        } else {
            24.0
        };
        ui.add_space(if mobile { 4.0 } else { 8.0 });
        let (cover_rect, mut cover_response) = ui.allocate_exact_size(
            vec2(width, cover_height),
            if mobile {
                Sense::click()
            } else {
                Sense::click_and_drag()
            },
        );
        if let Some(path) = page.cover_image.as_deref() {
            ui.painter().rect_filled(cover_rect, 6.0, palette.code);
            let image_size = super::media::paint_cover(
                ui,
                std::path::Path::new(path),
                cover_rect,
                egui::vec2(page.cover_x, page.cover_y),
            );
            if let Some(image_size) = image_size {
                if cover_response.drag_started() {
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(
                            egui::Id::new(("cover-focus", page.id)),
                            [page.cover_x, page.cover_y],
                        );
                    });
                }
                if cover_response.dragged() {
                    let initial = ui.ctx().data(|data| {
                        data.get_temp::<[f32; 2]>(egui::Id::new(("cover-focus", page.id)))
                    });
                    if let Some(initial) = initial {
                        let view_ratio = cover_rect.width() / cover_rect.height().max(1.0);
                        let image_ratio = image_size.x / image_size.y.max(1.0);
                        let crop_x = if image_ratio > view_ratio {
                            view_ratio / image_ratio
                        } else {
                            1.0
                        };
                        let crop_y = if image_ratio > view_ratio {
                            1.0
                        } else {
                            image_ratio / view_ratio
                        };
                        let delta = cover_response.drag_delta();
                        let next_x = (initial[0] - delta.x / cover_rect.width().max(1.0) * crop_x)
                            .clamp(0.0, 1.0);
                        let next_y = (initial[1] - delta.y / cover_rect.height().max(1.0) * crop_y)
                            .clamp(0.0, 1.0);
                        page_changed |= (page.cover_x - next_x).abs() > f32::EPSILON
                            || (page.cover_y - next_y).abs() > f32::EPSILON;
                        page.cover_x = next_x;
                        page.cover_y = next_y;
                    }
                }
            } else {
                cover(ui, cover_rect, palette.cover(page.cover.max(1)));
            }
        } else if page.cover != 0 {
            cover(ui, cover_rect, palette.cover(page.cover));
        }

        if !has_cover {
            if cover_response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().rect_stroke(
                    cover_rect.shrink(2.0),
                    9.0,
                    egui::Stroke::new(1.0_f32, palette.border.linear_multiply(0.5)),
                    egui::StrokeKind::Inside,
                );
                ui.painter().text(
                    cover_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "+  Kapak ekle",
                    egui::FontId::proportional(12.0),
                    palette.muted,
                );
            }
            cover_response = cover_response.on_hover_text("Kapak görseli seçmek için tıklayın");
            if cover_response.clicked() {
                intents.push(Intent::Action(Action::ChooseCoverImage(page.id)));
            }
        } else {
            if cover_response.hovered() && !cover_response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                cover_response = cover_response.on_hover_text(
                    "Kapağı değiştirmek, hizalamak veya silmek için tıklayın.\nGörseli sürükleyerek de hizalayabilirsiniz.",
                );
            }
            if cover_response.clicked() {
                ui.memory_mut(|mem| mem.toggle_popup(cover_response.id.with("__context_menu")));
            }
            cover_response.persistent_context_menu(|ui| {
                ui.set_min_width(200.0);

                ui.label(
                    RichText::new("DEĞİŞTİR")
                        .font(FontId::proportional(10.5))
                        .strong()
                        .color(palette.muted),
                );
                ui.add_space(2.0);
                if ui.button("🖼  Görsel seç…").clicked() {
                    intents.push(Intent::Action(Action::ChooseCoverImage(page.id)));
                    ui.close_menu();
                }
                ui.persistent_menu_button("🎨  Renk Seç", |ui| {
                    for (style, label) in [(1, "Sage"), (2, "Sand"), (3, "Sky"), (4, "Rose")] {
                        if ui
                            .selectable_label(
                                page.cover == style && page.cover_image.is_none(),
                                label,
                            )
                            .clicked()
                        {
                            page.cover = style;
                            page.cover_image = None;
                            page_changed = true;
                            ui.close_menu();
                        }
                    }
                });

                if page.cover_image.is_some() {
                    ui.separator();
                    ui.label(
                        RichText::new("HİZALA")
                            .font(FontId::proportional(10.5))
                            .strong()
                            .color(palette.muted),
                    );
                    ui.label(
                        RichText::new("Görseli sürükleyerek de hizalayabilirsiniz.")
                            .small()
                            .color(palette.muted),
                    );
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if ui.button("Üst").clicked() {
                            page.cover_y = 0.0;
                            page_changed = true;
                            ui.close_menu();
                        }
                        if ui.button("Orta").clicked() {
                            page.cover_y = 0.5;
                            page_changed = true;
                            ui.close_menu();
                        }
                        if ui.button("Alt").clicked() {
                            page.cover_y = 1.0;
                            page_changed = true;
                            ui.close_menu();
                        }
                        if ui.button("⟲ Sıfırla").clicked() {
                            page.cover_x = 0.5;
                            page.cover_y = 0.5;
                            page_changed = true;
                            ui.close_menu();
                        }
                    });
                }

                ui.separator();
                if ui
                    .button(RichText::new("🗑  Kapağı Kaldır").color(palette.danger))
                    .clicked()
                {
                    page.cover = 0;
                    page.cover_image = None;
                    page_changed = true;
                    ui.close_menu();
                }
            });
        }
    }
    if has_cover {
        ui.add_space(if mobile { 8.0 } else { 12.0 });
    }
    let (document_width, inset) = if mobile {
        let ins = if page.full_width { 0.0 } else { 8.0 };
        let doc_w = (width - ins * 2.0).max(160.0);
        (doc_w, ins)
    } else if page.full_width {
        let doc_w = (width - 48.0).max(200.0);
        let ins = 24.0;
        (doc_w, ins)
    } else {
        let doc_w = (width - 72.0).clamp(200.0, 850.0);
        let ins = ((width - doc_w) / 2.0).max(12.0);
        (doc_w, ins)
    };
    let props_max_width = if mobile {
        document_width
    } else {
        (document_width - block::HANDLE_WIDTH).max(280.0)
    };
    page_changed |= title(
        ui,
        page,
        &document.properties,
        title_focus,
        inset,
        document_width,
        widget_scope,
        palette,
        &mut intents,
        find_query,
        find_title_range,
    );
    if page_changed {
        intents.push(Intent::PageChanged(PageEdit::from(&*page)));
    }
    let mut record_context = record_properties.record.map(|(data, record_page)| {
        crate::ui::page_properties::RecordPropertyContext {
            data,
            record_page,
            property_drafts: record_properties.property_drafts,
            title_drafts: record_properties.title_drafts,
            value_drafts: record_properties.value_drafts,
        }
    });

    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    crate::ui::page_properties::show(
        ui,
        crate::ui::page_properties::PagePropertyTarget {
            page: page.id,
            widget_scope,
            indent: if mobile {
                inset
            } else {
                inset + block::HANDLE_WIDTH
            },
            max_width: props_max_width,
        },
        page.created_at,
        &document.properties,
        &document.comments,
        record_context.as_mut(),
        false,
        palette,
        &mut intents,
    );
    ui.add_space(4.0);
    let line_y = ui.cursor().min.y;
    let canvas_left = ui.max_rect().left() + inset;
    let line_left = if mobile {
        canvas_left
    } else {
        canvas_left + block::HANDLE_WIDTH
    };
    let line_right = canvas_left + document_width - 4.0;
    ui.painter().line_segment(
        [
            egui::pos2(line_left, line_y),
            egui::pos2(line_right, line_y),
        ],
        Stroke::new(1.0_f32, palette.border),
    );
    ui.add_space(4.0);
    (
        Canvas {
            page_rect,
            width,
            document_width,
            inset,
            widget_scope,
        },
        intents,
    )
}

pub(super) fn show_page_bar(
    ui: &mut Ui,
    page: &Page,
    palette: Palette,
    breadcrumbs: &[crate::ui::BreadcrumbItem],
    can_find: bool,
    history: &[crate::domain::model::PageHistorySummary],
    intents: &mut Vec<Intent>,
) {
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let button_size = if mobile { 40.0 } else { 28.0 };
    egui::Frame::new()
        .fill(palette.sidebar)
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let spacing = ui.spacing().item_spacing.x;
                let actions_width = button_size * 3.0 + spacing * 2.0;
                if ui.available_width() >= actions_width + 2.0 * (button_size + spacing) + 48.0 {
                    show_page_navigation(ui, palette, intents);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    PageActions {
                        page,
                        can_find,
                        history,
                    }
                    .show(ui, palette, PageActionLayout::Expanded, intents);
                    show_page_path(ui, page, palette, breadcrumbs, intents);
                });
            });
        });
}

pub(crate) fn show_page_navigation(ui: &mut Ui, palette: Palette, intents: &mut Vec<Intent>) {
    if quiet_button(ui, "‹", palette.muted)
        .on_hover_text("Back · Alt + Left")
        .clicked()
    {
        intents.push(Intent::Back);
    }
    if quiet_button(ui, "›", palette.muted)
        .on_hover_text("Forward · Alt + Right")
        .clicked()
    {
        intents.push(Intent::Forward);
    }
}

pub(crate) fn show_page_path(
    ui: &mut Ui,
    page: &Page,
    palette: Palette,
    breadcrumbs: &[crate::ui::BreadcrumbItem],
    intents: &mut Vec<Intent>,
) {
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let path_width = ui.available_width().max(0.0);
    ui.allocate_ui_with_layout(
        vec2(path_width, if mobile { 40.0 } else { 28.0 }),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(path_width);
            egui::ScrollArea::horizontal()
                .id_salt(("page-path", page.id))
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .drag_to_scroll(mobile)
                .stick_to_right(true)
                .auto_shrink([false, true])
                .show(ui, |ui| breadcrumb(ui, page, palette, breadcrumbs, intents));
        },
    );
}

fn breadcrumb(
    ui: &mut Ui,
    page: &Page,
    palette: Palette,
    breadcrumbs: &[crate::ui::BreadcrumbItem],
    intents: &mut Vec<Intent>,
) {
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let text_size = if mobile { 14.0 } else { 12.0 };
    let min_size = vec2(0.0, if mobile { 36.0 } else { 0.0 });
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        for item in breadcrumbs {
            let resp = if let Some(source) = crate::ui::emoji_image_source(&item.icon) {
                let img = egui::Image::new(source).fit_to_exact_size(egui::vec2(12.0, 12.0));
                ui.add(
                    egui::Button::image_and_text(
                        img,
                        RichText::new(&item.title)
                            .size(text_size)
                            .color(palette.muted),
                    )
                    .frame(false)
                    .min_size(min_size),
                )
            } else {
                let label = if !item.icon.is_empty() {
                    format!("{}  {}", crate::ui::page_icon_text(&item.icon), item.title)
                } else {
                    item.title.clone()
                };
                ui.add(
                    egui::Button::new(RichText::new(label).size(text_size).color(palette.muted))
                        .frame(false)
                        .min_size(min_size),
                )
            };
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                intents.push(Intent::Open(item.id, None));
            } else if resp.middle_clicked() {
                intents.push(Intent::OpenInTab(item.id));
            }
            ui.label(RichText::new("/").size(text_size).color(palette.muted));
        }
        let title = if let Some(source) = crate::ui::emoji_image_source(&page.icon) {
            ui.add(egui::Image::new(source).fit_to_exact_size(egui::vec2(12.0, 12.0)));
            page.display_title().to_owned()
        } else if page.icon.is_empty() {
            page.display_title().to_owned()
        } else {
            format!(
                "{}  {}",
                crate::ui::page_icon_text(&page.icon),
                page.display_title()
            )
        };
        let title = RichText::new(title).size(text_size);
        ui.label(if mobile { title.strong() } else { title })
            .on_hover_text(page.display_title());
    });
}

#[derive(Clone, Copy)]
pub(crate) struct PageActions<'a> {
    pub page: &'a Page,
    pub can_find: bool,
    pub history: &'a [crate::domain::model::PageHistorySummary],
}

#[derive(Clone, Copy)]
pub(crate) enum PageActionLayout {
    Expanded,
    Compact { can_back: bool, can_forward: bool },
}

impl PageActions<'_> {
    pub(crate) fn show(
        self,
        ui: &mut Ui,
        palette: Palette,
        layout: PageActionLayout,
        intents: &mut Vec<Intent>,
    ) {
        let Self {
            page,
            can_find,
            history,
        } = self;
        let compact = matches!(layout, PageActionLayout::Compact { .. });
        let button_size = if crate::ui::mobile::is_mobile(ui.ctx()) {
            40.0
        } else {
            28.0
        };
        ui.scope(|ui| {
            ui.spacing_mut().interact_size = vec2(button_size, button_size);
            ui.persistent_menu_button(
                RichText::new("···").size(if compact { 18.0 } else { 14.0 }),
                |ui| {
                    if let PageActionLayout::Compact {
                        can_back,
                        can_forward,
                    } = layout
                    {
                        if can_back && ui.button("←  Back").clicked() {
                            intents.push(Intent::Back);
                            ui.close_menu();
                        }
                        if can_forward && ui.button("→  Forward").clicked() {
                            intents.push(Intent::Forward);
                            ui.close_menu();
                        }
                        let favorite_label = if page.favorite {
                            "★  Remove from favorites"
                        } else {
                            "☆  Add to favorites"
                        };
                        if ui.button(favorite_label).clicked() {
                            intents.push(Intent::Action(Action::Favorite(page.id)));
                            ui.close_menu();
                        }
                        if ui.button("↶  Undo").clicked() {
                            intents.push(Intent::Undo);
                            ui.close_menu();
                        }
                        if ui.button("↷  Redo").clicked() {
                            intents.push(Intent::Redo);
                            ui.close_menu();
                        }
                        ui.separator();
                    }
                    let full_width_label = if page.full_width {
                        "⤡  Standard width"
                    } else {
                        "⤢  Full width"
                    };
                    if ui.button(full_width_label).clicked() {
                        intents.push(Intent::TogglePageWidth(page.id));
                        ui.close_menu();
                    }
                    if !page.is_database {
                        if crate::ui::mobile::is_mobile(ui.ctx()) {
                            if ui.button("👁  Özellikleri göster").clicked() {
                                crate::ui::page_properties::open_mobile_sheet(ui.ctx(), page.id);
                                ui.close_menu();
                            }
                        } else {
                            let collapse_id = egui::Id::new(("page-properties-collapsed", page.id));
                            let is_collapsed = ui
                                .ctx()
                                .data_mut(|d| {
                                    d.get_persisted::<bool>(collapse_id)
                                        .or_else(|| d.get_temp::<bool>(collapse_id))
                                })
                                .unwrap_or(false);
                            let toggle_label = if is_collapsed {
                                "👁  Özellikleri göster"
                            } else {
                                "👁  Özellikleri gizle"
                            };
                            if ui.button(toggle_label).clicked() {
                                let new_state = !is_collapsed;
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(collapse_id, new_state);
                                    d.insert_persisted(collapse_id, new_state);
                                });
                                ui.close_menu();
                            }
                        }
                    }
                    if can_find && ui.button("🔍  Sayfada ara\tCtrl + F").clicked() {
                        intents.push(Intent::FindOnPage(page.id));
                        ui.close_menu();
                    }
                    ui.separator();
                    if page.is_database && ui.button("+ New record").clicked() {
                        intents.push(Intent::Action(Action::CreateDatabaseRecord(page.id)));
                        ui.close_menu();
                    }
                    if !page.is_database || compact {
                        if ui.button(text::NEW_CHILD).clicked() {
                            intents.push(Intent::Action(Action::CreatePage(Some(page.id))));
                            ui.close_menu();
                        }
                        if ui.button(text::DUPLICATE).clicked() {
                            intents.push(Intent::Action(Action::Duplicate(page.id)));
                            ui.close_menu();
                        }
                    }
                    crate::ui::page_transfer::show_page_file_actions(ui, page.id, intents);
                    if ui.button(text::IMPORT_MARKDOWN).clicked() {
                        intents.push(Intent::Action(Action::Import));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button(RichText::new(text::MOVE_TO_TRASH).color(palette.danger))
                        .clicked()
                    {
                        intents.push(Intent::Action(Action::Trash(page.id)));
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.persistent_menu_button("🕒  Değişiklik Geçmişi", |ui| {
                        show_history_menu(ui, page.id, history, palette, intents);
                    });
                },
            );
        });
        if compact {
            return;
        }
        if quiet_button(
            ui,
            if page.full_width { "⤡" } else { "⤢" },
            if page.full_width {
                palette.accent
            } else {
                palette.muted
            },
        )
        .on_hover_text(if page.full_width {
            "Standard width"
        } else {
            "Full width"
        })
        .clicked()
        {
            intents.push(Intent::TogglePageWidth(page.id));
        }
        if quiet_button(
            ui,
            if page.favorite { "★" } else { "☆" },
            if page.favorite {
                palette.accent
            } else {
                palette.muted
            },
        )
        .on_hover_text("Favorite")
        .clicked()
        {
            intents.push(Intent::Action(Action::Favorite(page.id)));
        }
    }
}

fn identity(ui: &mut Ui, page: &mut Page, palette: Palette) -> bool {
    let mut page_changed = false;
    ui.horizontal(|ui| {
        if let Some(new_icon) =
            crate::ui::page_title_icon_picker_button(ui, page.id, &page.icon, 29.0, palette.accent)
        {
            page.icon = new_icon;
            page_changed = true;
        }
    });
    page_changed
}

#[allow(clippy::too_many_arguments)]
fn title(
    ui: &mut Ui,
    page: &mut Page,
    properties: &[crate::domain::model::PageProperty],
    title_focus: &mut bool,
    inset: f32,
    document_width: f32,
    widget_scope: Option<u64>,
    palette: Palette,
    intents: &mut Vec<Intent>,
    find_query: Option<&str>,
    find_title_range: Option<(usize, usize)>,
) -> bool {
    let mut changed = false;

    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let has_cover = page.cover != 0 || page.cover_image.is_some();
    let title_hover_id = egui::Id::new(("title-hover-area", page.id, widget_scope));
    let was_hovered = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(title_hover_id))
        .unwrap_or_default();
    let icon_menu_open_id = egui::Id::new(("add-icon-menu-open", page.id, widget_scope));
    let was_icon_menu_open = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(icon_menu_open_id))
        .unwrap_or_default();
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let title_zone = egui::Rect::from_min_size(
        egui::pos2(ui.max_rect().left() + inset, ui.cursor().min.y),
        egui::vec2(document_width, 76.0),
    );
    let is_pointer_over = pointer_pos.is_some_and(|pos| title_zone.contains(pos));
    let show_add_button =
        page.icon.is_empty() && (mobile || is_pointer_over || was_hovered || was_icon_menu_open);

    let mut add_button_hovered = false;
    let mut is_icon_menu_open = false;
    if mobile {
        if page.icon.is_empty() || !has_cover {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(inset);
                if page.icon.is_empty() {
                    let (new_icon, is_open, btn_hovered) = crate::ui::add_icon_picker_button(
                        ui,
                        ("add-icon-btn", page.id, widget_scope),
                        palette,
                    );
                    if let Some(icon) = new_icon {
                        page.icon = icon;
                        changed = true;
                    }
                    is_icon_menu_open = is_open;
                    add_button_hovered = btn_hovered;
                }
                if !has_cover
                    && ui
                        .add(
                            egui::Button::new(
                                RichText::new("🖼  Kapak ekle")
                                    .size(12.5)
                                    .color(palette.muted),
                            )
                            .min_size(vec2(0.0, 32.0)),
                        )
                        .clicked()
                {
                    intents.push(Intent::Action(Action::ChooseCoverImage(page.id)));
                }
            });
            ui.add_space(4.0);
        }
    } else if page.icon.is_empty() {
        if show_add_button {
            ui.horizontal(|ui| {
                ui.add_space(inset);
                let (new_icon, is_open, btn_hovered) = crate::ui::add_icon_picker_button(
                    ui,
                    ("add-icon-btn", page.id, widget_scope),
                    palette,
                );
                if let Some(icon) = new_icon {
                    page.icon = icon;
                    changed = true;
                }
                is_icon_menu_open = is_open;
                add_button_hovered = btn_hovered;
            });
        } else {
            ui.add_space(26.0);
        }
    }

    let title_w = if page.icon.is_empty() {
        document_width
    } else {
        document_width - 42.0
    };

    let mut title_resp_hovered = false;
    ui.horizontal(|ui| {
        ui.add_space(inset);
        if !page.icon.is_empty() {
            changed |= identity(ui, page, palette);
            ui.add_space(4.0);
        }
        let find_clean = find_query.map(|q| q.trim()).unwrap_or("");
        let title_font = FontId::new(
            if mobile { 26.0 } else { 34.0 },
            egui::TextStyle::Heading.resolve(ui.style()).family,
        );
        let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
            if !find_clean.is_empty() {
                block::layout_title_with_find(
                    ui,
                    text,
                    wrap_width,
                    title_font.clone(),
                    palette.text,
                    find_clean,
                    find_title_range,
                )
            } else {
                let job = egui::text::LayoutJob::simple(
                    text.to_string(),
                    title_font.clone(),
                    palette.text,
                    wrap_width,
                );
                ui.fonts(|f| f.layout_job(job))
            }
        };
        let title_id = title_widget_id(page.id, widget_scope);
        if *title_focus {
            ui.ctx().memory_mut(|mem| mem.request_focus(title_id));
            select_title_text(ui, title_id, &page.title);
        }
        if ui.memory(|mem| mem.has_focus(title_id)) {
            intents.extend(
                crate::ui::block_clipboard::take_media_paste(ui, page.id, 0, None)
                    .into_iter()
                    .map(Intent::Action),
            );
        }
        let insert_first_block = ui.memory(|mem| mem.has_focus(title_id))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let title_resp = if mobile {
            let title_edit = egui::TextEdit::multiline(&mut page.title)
                .id(title_id)
                .font(title_font.clone())
                .frame(false)
                .desired_rows(1)
                .desired_width(title_w)
                .margin(egui::Margin::ZERO)
                .layouter(&mut layouter);
            let resp = ui.add(title_edit);
            if page.title.contains(['\n', '\r']) {
                page.title.retain(|c| c != '\n' && c != '\r');
                changed = true;
            }
            resp
        } else {
            let title_edit = egui::TextEdit::singleline(&mut page.title)
                .id(title_id)
                .font(title_font.clone())
                .frame(false)
                .margin(egui::Margin::ZERO)
                .layouter(&mut layouter);
            ui.add_sized([title_w, 51.0], title_edit)
        };
        crate::platform::ime::report_focused_text(
            ui.ctx(),
            title_id,
            &page.title,
            crate::platform::ime::DEFAULT_EDITOR_FLAGS,
        );
        title_resp_hovered = title_resp.hovered();
        changed |= title_resp.changed();
        if *title_focus {
            title_resp.request_focus();
            select_title_text(ui, title_id, &page.title);
            *title_focus = false;
            ui.ctx().request_repaint();
        }
        if insert_first_block {
            title_resp.surrender_focus();
            intents.push(Intent::Action(Action::InsertBlock {
                column_anchor: None,
                page: page.id,
                position: 0,
                kind: BlockKind::Text,
                content: String::new(),
                text_styles: Vec::new(),
            }));
        }
        if page.title.is_empty() && !title_resp.has_focus() {
            ui.painter_at(title_resp.rect).text(
                title_resp.rect.left_top(),
                egui::Align2::LEFT_TOP,
                UNTITLED,
                title_font,
                palette.muted.gamma_multiply(0.65),
            );
        }
        title_resp.persistent_context_menu(|ui| {
            ui.set_min_width(240.0);
            ui.label(
                RichText::new("PAGE & PROPERTIES")
                    .font(FontId::proportional(10.5))
                    .strong()
                    .color(palette.muted),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(new_icon) = crate::ui::icon_picker_button(
                    ui,
                    ("ctx-icon-picker", page.id, widget_scope),
                    if page.icon.is_empty() {
                        "☺"
                    } else {
                        &page.icon
                    },
                    16.0,
                    Some(palette.accent),
                ) {
                    page.icon = new_icon;
                    changed = true;
                }
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut page.title)
                        .hint_text(UNTITLED)
                        .desired_width(190.0),
                );
                changed |= resp.changed();
            });
            ui.separator();
            let full_width_label = if page.full_width {
                "⤡  Standard width"
            } else {
                "⤢  Full width"
            };
            if ui.button(full_width_label).clicked() {
                page.full_width = !page.full_width;
                changed = true;
                ui.close_menu();
            }
            if crate::ui::mobile::is_mobile(ui.ctx()) {
                if ui.button("👁  Özellikleri göster").clicked() {
                    crate::ui::page_properties::open_mobile_sheet(ui.ctx(), page.id);
                    ui.close_menu();
                }
            } else {
                let collapse_id = egui::Id::new(("page-properties-collapsed", page.id));
                let is_collapsed = ui
                    .ctx()
                    .data_mut(|d| {
                        d.get_persisted::<bool>(collapse_id)
                            .or_else(|| d.get_temp::<bool>(collapse_id))
                    })
                    .unwrap_or(false);
                let toggle_label = if is_collapsed {
                    "👁  Özellikleri göster"
                } else {
                    "👁  Özellikleri gizle"
                };
                if ui.button(toggle_label).clicked() {
                    let new_state = !is_collapsed;
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(collapse_id, new_state);
                        d.insert_persisted(collapse_id, new_state);
                    });
                    ui.close_menu();
                }
            }
            if ui.button("🔍  Sayfada ara\tCtrl + F").clicked() {
                intents.push(Intent::FindInPage);
                ui.close_menu();
            }
            ui.separator();
            ui.persistent_menu_button("+  Add property", |ui| {
                crate::ui::page_properties::show_add_property_panel(
                    ui,
                    page.id,
                    widget_scope.unwrap_or_default(),
                    properties,
                    false,
                    palette,
                    intents,
                );
            });
            if !properties.is_empty() {
                ui.persistent_menu_button("⚙  Edit properties", |ui| {
                    let total = properties.len();
                    for (idx, prop) in properties.iter().enumerate() {
                        let icon = crate::ui::page_properties::property_icon(&prop.kind);
                        ui.persistent_menu_button(format!("{icon}  {}", prop.name), |ui| {
                            crate::ui::page_properties::show_property_edit_panel(
                                ui, page.id, prop, idx, total, false, palette, intents,
                            );
                        });
                    }
                });
            }
            ui.persistent_menu_button("🖼  Cover", |ui| {
                if ui.button("Choose image…").clicked() {
                    intents.push(Intent::Action(Action::ChooseCoverImage(page.id)));
                    ui.close_menu();
                }
                ui.separator();
                for (style, label) in [
                    (0, "No cover"),
                    (1, "Sage"),
                    (2, "Sand"),
                    (3, "Sky"),
                    (4, "Rose"),
                ] {
                    if ui
                        .selectable_label(page.cover == style && page.cover_image.is_none(), label)
                        .clicked()
                    {
                        page.cover = style;
                        page.cover_image = None;
                        changed = true;
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            if ui
                .button(if page.favorite {
                    "★  Remove from Favorites"
                } else {
                    "☆  Add to Favorites"
                })
                .clicked()
            {
                intents.push(Intent::Action(Action::Favorite(page.id)));
                ui.close_menu();
            }
            if ui.button(text::DUPLICATE).clicked() {
                intents.push(Intent::Action(Action::Duplicate(page.id)));
                ui.close_menu();
            }
            ui.separator();
            if ui.button("🎨 Temayı düzenle").clicked() {
                intents.push(Intent::OpenSettingsTheme(ThemeSection::Header));
                ui.close_menu();
            }
        });
    });
    ui.ctx().data_mut(|data| {
        data.insert_temp(title_hover_id, title_resp_hovered || add_button_hovered);
        data.insert_temp(icon_menu_open_id, is_icon_menu_open);
    });
    changed
}

pub(super) fn title_widget_id(page_id: i64, widget_scope: Option<u64>) -> egui::Id {
    widget_scope.map_or_else(
        || egui::Id::new(("title", page_id)),
        |scope| egui::Id::new(("title", scope, page_id)),
    )
}

pub(super) fn select_title_text(ui: &Ui, title_id: egui::Id, title: &str) {
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), title_id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(title.chars().count()),
        )));
    state.store(ui.ctx(), title_id);
}

fn cover(ui: &Ui, rect: Rect, color: Color32) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 12.0, color);
    let ink = Color32::from_black_alpha(20);
    let center = rect.right_center() - vec2(100.0, -36.0);
    for index in 0..8 {
        let radius = 32.0 + index as f32 * 18.0;
        painter.circle_stroke(center, radius, Stroke::new(1.2_f32, ink));
    }
}

fn format_history_timestamp(timestamp: i64) -> String {
    let Some(date_time) =
        chrono::DateTime::from_timestamp(timestamp, 0).map(|utc| utc.with_timezone(&chrono::Local))
    else {
        return "—".to_owned();
    };
    let now = chrono::Local::now();
    let diff = now.signed_duration_since(date_time);
    if diff.num_seconds() < 60 && diff.num_seconds() >= 0 {
        return "Az önce".to_owned();
    }
    if diff.num_minutes() < 60 && diff.num_minutes() > 0 {
        return format!("{} dk önce", diff.num_minutes());
    }
    use chrono::{Datelike, Timelike};
    if date_time.date_naive() == now.date_naive() {
        format!("{:02}:{:02}", date_time.hour(), date_time.minute())
    } else {
        format!(
            "{}.{:02} {:02}:{:02}",
            date_time.day(),
            date_time.month(),
            date_time.hour(),
            date_time.minute()
        )
    }
}

fn show_history_menu(
    ui: &mut Ui,
    page_id: crate::domain::model::PageId,
    history: &[crate::domain::model::PageHistorySummary],
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    if crate::ui::mobile::is_mobile(ui.ctx()) {
        let w = (ui.ctx().screen_rect().width() - 48.0).clamp(200.0, 340.0);
        ui.set_min_width(w);
    } else {
        ui.set_min_width(350.0);
    }
    ui.label(
        RichText::new("🕒  DEĞİŞİKLİK GEÇMİŞİ")
            .font(FontId::proportional(11.0))
            .strong()
            .color(palette.muted),
    );
    ui.label(
        RichText::new("Son 10 değişiklik (Ctrl + Z / Ctrl + Shift + Z)")
            .font(FontId::proportional(10.0))
            .color(palette.muted),
    );
    ui.separator();

    if history.is_empty() {
        ui.add_space(6.0);
        ui.label(
            RichText::new("Henüz kayıtlı bir değişiklik geçmişi bulunmuyor.")
                .font(FontId::proportional(12.0))
                .color(palette.muted),
        );
        ui.add_space(6.0);
    } else {
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| {
                for (idx, entry) in history.iter().enumerate() {
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        let icon = match entry.description.as_str() {
                            s if s.contains("taşındı") => "↕",
                            s if s.contains("silindi") => "🗑",
                            s if s.contains("eklendi") => "➕",
                            s if s.contains("türü") => "🔄",
                            s if s.contains("Görev") => "☑",
                            s if s.contains("Başlık") => "🏷",
                            s if s.contains("Özellik") => "⚙",
                            _ => "📝",
                        };
                        ui.label(
                            RichText::new(icon)
                                .font(FontId::proportional(13.0))
                                .color(palette.accent),
                        );
                        ui.vertical(|ui| {
                            let title_text = if idx == 0 {
                                format!("{} (Son)", entry.description)
                            } else {
                                entry.description.clone()
                            };
                            ui.label(
                                RichText::new(title_text)
                                    .strong()
                                    .font(FontId::proportional(12.0)),
                            );
                            ui.label(
                                RichText::new(format_history_timestamp(entry.timestamp))
                                    .font(FontId::proportional(10.5))
                                    .color(palette.muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let restore_btn = egui::Button::new(
                                RichText::new("Geri yükle")
                                    .font(FontId::proportional(11.0))
                                    .color(palette.accent),
                            );
                            if ui.add(restore_btn).clicked() {
                                intents.push(Intent::Action(Action::RestorePageHistory {
                                    page: page_id,
                                    entry_id: entry.id,
                                }));
                                ui.close_menu();
                            }
                            let preview_btn = egui::Button::new(
                                RichText::new("Önizle")
                                    .font(FontId::proportional(11.0))
                                    .color(palette.text),
                            );
                            if ui.add(preview_btn).clicked() {
                                intents.push(Intent::PreviewPageHistory {
                                    page: page_id,
                                    entry_id: entry.id,
                                });
                                ui.close_menu();
                            }
                        });
                    });
                    ui.separator();
                }
            });
    }
}

#[cfg(test)]
mod page_bar_tests {
    use super::*;
    use crate::ui::BreadcrumbItem;

    #[test]
    fn page_bar_keeps_its_actions_on_the_right_even_with_a_long_path() {
        let directory = tempfile::tempdir().unwrap();
        let mut repository =
            crate::storage::Repository::open(&directory.path().join("test.sqlite")).unwrap();
        let note = repository.create_page(None, "Note").unwrap();
        let database = repository.create_database(None).unwrap();
        let context = egui::Context::default();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(330.0, 460.0));
        let palette = Palette::new(false);
        let path = [BreadcrumbItem {
            id: 99,
            title: "A folder with a long name ".repeat(10),
            icon: String::new(),
        }];

        let frame = |page: &Page, events| {
            let mut intents = Vec::new();
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        show_page_bar(ui, page, palette, &path, true, &[], &mut intents);
                    });
                },
            );
            (output, intents)
        };
        let controls = |output: &egui::FullOutput| {
            ["☆", "⤢", "···"].map(|label| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape
                            && text.galley.text() == label
                        {
                            return Some(text.pos + text.galley.size() * 0.5);
                        }
                        None
                    })
                    .unwrap()
            })
        };
        let click = |pos| {
            let mut events = vec![egui::Event::PointerMoved(pos)];
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            events
        };
        let note = repository.page(note).unwrap();
        let database = repository.page(database).unwrap();
        let positions = controls(&frame(&note, Vec::new()).0);
        assert_eq!(positions, controls(&frame(&database, Vec::new()).0));
        assert!(
            positions
                .iter()
                .all(|&point| screen.contains(point) && point.x > 200.0)
        );
        let (_, intents) = frame(&database, click(positions[1]));
        assert!(intents.iter().any(|intent| matches!(intent,
            Intent::TogglePageWidth(id) if *id == database.id
        )));
        let (_, intents) = frame(&database, click(positions[0]));
        assert!(intents.iter().any(|intent| matches!(intent,
            Intent::Action(Action::Favorite(id)) if *id == database.id
        )));
        frame(&database, click(positions[2]));
        let (menu, _) = frame(&database, Vec::new());
        assert!(menu.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text().contains("Full width")
        )));
    }
}
