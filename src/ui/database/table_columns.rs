use crate::ui::menus::{PersistentContextMenu, PersistentMenuUi};

use eframe::egui::{self, Color32, FontId, RichText, Ui};

use crate::domain::model::{
    DatabaseData, DatabaseProperty, DatabaseRow, DatabaseViewSettings, TableColumn,
};
use crate::ui::page_properties::property_icon;
use crate::worker::Action;

use crate::ui::{Intent, palette::Palette};

use super::property_menu::{
    property_move_buttons, show_delete_property, show_property_configuration,
};
use super::property_value::PropertyEditorStyle;
use super::shared::{EMPTY_RECORD_NAME, format_date};
use super::table::{MOBILE_LONG_PRESS_SECS, MOBILE_MOVE_SLOP_PX};
use super::{Drafts, toggle_sort};

pub(super) const TABLE_NAME_WIDTH: f32 = 250.0;

pub(super) const TABLE_CREATED_WIDTH: f32 = 135.0;
pub(super) const TABLE_PROPERTY_WIDTH: f32 = 180.0;
pub(super) const TABLE_ADD_PROP_WIDTH: f32 = 42.0;
pub(super) const TABLE_HEADER_HEIGHT: f32 = 34.0;
pub(super) const TABLE_ROW_HEIGHT: f32 = 36.0;
pub(super) const TABLE_RECORD_ICON_WIDTH: f32 = 24.0;
pub(super) const TABLE_OPEN_PAGE_BUTTON_SIZE: egui::Vec2 = egui::vec2(36.0, 24.0);
pub(super) const TABLE_OPEN_PAGE_BUTTON_MARGIN: f32 = 6.0;
pub(super) const TABLE_NAME_TITLE_GAP: f32 = 4.0;
pub(super) const TABLE_NAME_MIN_WIDTH: f32 = 120.0;
pub(super) const TABLE_CREATED_MIN_WIDTH: f32 = 80.0;
pub(super) const TABLE_PROPERTY_MIN_WIDTH: f32 = 64.0;
pub(super) const DEFAULT_TABLE_MAX_ROWS_HEIGHT: f32 = 648.0;
const TABLE_MAX_COLUMN_WIDTH: f32 = 800.0;
const COLUMN_WIDTH_STEP: f32 = 24.0;

fn measure_text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
            .size()
            .x
    })
}

pub(super) fn auto_fit_name_column(ui: &Ui, rows: &[&DatabaseRow]) -> f32 {
    let header_w = measure_text_width(ui, "Aa  Name ▼", FontId::proportional(12.5)) + 28.0;
    let max_row_w = rows
        .iter()
        .map(|row| {
            let title = if row.page.title.is_empty() {
                EMPTY_RECORD_NAME
            } else {
                &row.page.title
            };
            measure_text_width(ui, title, FontId::proportional(13.0))
                + 58.0
                + TABLE_NAME_TITLE_GAP
                + TABLE_OPEN_PAGE_BUTTON_SIZE.x
                + TABLE_OPEN_PAGE_BUTTON_MARGIN
        })
        .fold(0.0_f32, f32::max);
    header_w.max(max_row_w).clamp(TABLE_NAME_MIN_WIDTH, 600.0)
}

pub(super) fn auto_fit_created_column(ui: &Ui, rows: &[&DatabaseRow]) -> f32 {
    let header_w = measure_text_width(ui, "🕒  Created ▼", FontId::proportional(12.5)) + 28.0;
    let max_row_w = rows
        .iter()
        .map(|row| {
            let text = format_date(row.page.created_at);
            measure_text_width(ui, &text, FontId::proportional(12.0)) + 24.0
        })
        .fold(0.0_f32, f32::max);
    header_w.max(max_row_w).clamp(80.0, 400.0)
}

pub(super) fn auto_fit_property_column(
    ui: &Ui,
    property: &DatabaseProperty,
    rows: &[&DatabaseRow],
) -> f32 {
    let icon = property_icon(&property.kind);
    let header_label = format!("{icon}  {} ▼", property.name);
    let header_w = measure_text_width(ui, &header_label, FontId::proportional(12.5)) + 44.0;
    let max_row_w = rows
        .iter()
        .map(|row| {
            let val = row
                .values
                .get(&property.id)
                .map(String::as_str)
                .unwrap_or("");
            match property.kind.as_str() {
                "checkbox" => 44.0,
                "multi-select" => {
                    let joined = val
                        .split('|')
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if joined.is_empty() {
                        40.0
                    } else {
                        measure_text_width(ui, &joined, FontId::proportional(12.0)) + 36.0
                    }
                }
                "select" | "status" => {
                    if val.is_empty() {
                        40.0
                    } else {
                        measure_text_width(ui, val, FontId::proportional(12.0)) + 36.0
                    }
                }
                _ => {
                    if val.is_empty() {
                        40.0
                    } else {
                        measure_text_width(ui, val, FontId::proportional(13.0)) + 24.0
                    }
                }
            }
        })
        .fold(0.0_f32, f32::max);
    header_w.max(max_row_w).clamp(64.0, 600.0)
}

pub(super) struct ColumnResize {
    pub(super) x: f32,
    pub(super) vertical_range: std::ops::Range<f32>,
    pub(super) width: f32,
    pub(super) minimum_width: f32,
}

pub(super) fn handle_column_resize(
    ui: &Ui,
    id_salt: impl std::hash::Hash,
    column: ColumnResize,
    palette: Palette,
    auto_fit: impl FnOnce(&Ui) -> f32,
) -> (Option<f32>, bool) {
    let ColumnResize {
        x,
        vertical_range,
        width: current_width,
        minimum_width,
    } = column;
    let top_y = vertical_range.start;
    let bottom_y = vertical_range.end;
    let total_height = bottom_y - top_y;
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let handle_rect = egui::Rect::from_center_size(
        egui::pos2(x, top_y + total_height * 0.5),
        egui::vec2(if mobile { 20.0 } else { 8.0 }, total_height),
    );
    let id = ui.id().with(("table-col-resize", id_salt));
    let response = ui
        .interact(handle_rect, id, egui::Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    let drag_state_id = id.with("drag-width");
    let pressed = response.is_pointer_button_down_on();

    if response.double_clicked() {
        ui.ctx().data_mut(|d| d.remove::<f32>(drag_state_id));
        return (Some(auto_fit(ui)), pressed);
    }

    if response.dragged() {
        let prev = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(drag_state_id))
            .unwrap_or(current_width);
        let next = (prev + response.drag_delta().x).clamp(minimum_width, TABLE_MAX_COLUMN_WIDTH);
        if next != prev {
            ui.ctx().data_mut(|d| d.insert_temp(drag_state_id, next));
        }
    }

    if response.hovered() || response.dragged() {
        ui.painter().line_segment(
            [egui::pos2(x, top_y), egui::pos2(x, bottom_y)],
            egui::Stroke::new(2.0_f32, palette.accent),
        );
    } else if mobile {
        let center = handle_rect.center();
        ui.painter().line_segment(
            [center - egui::vec2(0.0, 8.0), center + egui::vec2(0.0, 8.0)],
            egui::Stroke::new(2.0_f32, palette.muted),
        );
    }

    if response.drag_stopped() {
        let final_w = ui.ctx().data(|d| d.get_temp::<f32>(drag_state_id));
        ui.ctx().data_mut(|d| d.remove::<f32>(drag_state_id));
        return (final_w, pressed);
    }
    (None, pressed)
}

pub(super) fn live_column_width(ui: &Ui, id_salt: impl std::hash::Hash, stored_width: f32) -> f32 {
    let id = ui
        .id()
        .with(("table-col-resize", id_salt))
        .with("drag-width");
    ui.ctx()
        .data(|d| d.get_temp::<f32>(id))
        .unwrap_or(stored_width)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColumnHold {
    Idle,
    OpenPanel,
    Consumed,
}

#[derive(Clone, Copy)]
struct ColumnPress {
    column: TableColumn,
    origin: egui::Pos2,
    started_at: f64,
    dragging: bool,
}

#[derive(Clone, Copy)]
pub(super) enum ColumnGesture {
    Held(TableColumn),
    OpenPanel(TableColumn),
    Drag {
        column: TableColumn,
        position: egui::Pos2,
        released: bool,
    },
}

impl ColumnGesture {
    pub(super) fn hold_for(self, column: TableColumn) -> ColumnHold {
        match self {
            Self::OpenPanel(id) if id == column => ColumnHold::OpenPanel,
            Self::Held(id) | Self::Drag { column: id, .. } if id == column => ColumnHold::Consumed,
            _ => ColumnHold::Idle,
        }
    }
}

pub(super) fn update_column_press(
    ctx: &egui::Context,
    press_id: egui::Id,
    columns: &[TableColumn],
    busy: bool,
    mobile: bool,
) -> Option<ColumnGesture> {
    let mut press = ctx.data_mut(|state| {
        let press = state.get_temp::<ColumnPress>(press_id);
        state.remove::<ColumnPress>(press_id);
        press
    })?;
    let (position, down, released, elapsed) = ctx.input(|input| {
        let pointer = &input.pointer;
        let cancelled = pointer.primary_pressed()
            || input.key_pressed(egui::Key::Escape)
            || input.multi_touch().is_some()
            || input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Touch {
                        phase: egui::TouchPhase::Cancel,
                        ..
                    }
                )
            });
        (
            pointer.interact_pos().filter(|_| !cancelled),
            pointer.primary_down(),
            pointer.button_released(egui::PointerButton::Primary),
            input.time - press.started_at,
        )
    });
    let position = position?;
    if (!down && !released) || !columns.contains(&press.column) {
        return None;
    }

    let delta = position - press.origin;
    let slop = if mobile { MOBILE_MOVE_SLOP_PX } else { 5.0 };
    let moved = delta.length() > slop;
    if mobile && elapsed < MOBILE_LONG_PRESS_SECS {
        if down && !moved {
            ctx.data_mut(|state| state.insert_temp(press_id, press));
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                MOBILE_LONG_PRESS_SECS - elapsed,
            ));
        }
        return None;
    }

    let can_reorder = !busy && columns.len() > 1;
    if can_reorder && delta.x.abs() >= slop && delta.x.abs() >= delta.y.abs() {
        press.dragging = true;
    }
    if (press.dragging && !can_reorder)
        || (!press.dragging && (moved || (!mobile && !down)))
    {
        return None;
    }
    if down {
        if mobile || press.dragging {
            ctx.stop_dragging();
        }
        ctx.data_mut(|state| state.insert_temp(press_id, press));
    }
    if press.dragging {
        Some(ColumnGesture::Drag {
            column: press.column,
            position,
            released,
        })
    } else if mobile {
        Some(if released {
            ColumnGesture::OpenPanel(press.column)
        } else {
            ColumnGesture::Held(press.column)
        })
    } else {
        None
    }
}

pub(super) fn track_column_press(
    response: &egui::Response,
    press_id: egui::Id,
    column: TableColumn,
    busy: bool,
    mobile: bool,
) {
    if busy || !response.is_pointer_button_down_on() {
        return;
    }
    let ctx = &response.ctx;
    if let Some((origin, started_at)) = ctx.input(|input| {
        input
            .pointer
            .interact_pos()
            .filter(|_| input.pointer.primary_pressed())
            .map(|origin| (origin, input.time))
    }) {
        ctx.data_mut(|state| {
            state.insert_temp(
                press_id,
                ColumnPress {
                    column,
                    origin,
                    started_at,
                    dragging: false,
                },
            )
        });
        if mobile {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(MOBILE_LONG_PRESS_SECS));
        }
    }
}

pub(super) enum PropertyHeaderInteraction {
    Desktop {
        hovered: bool,
        press_id: egui::Id,
        hold: ColumnHold,
    },
    Mobile {
        press_id: egui::Id,
        hold: ColumnHold,
    },
}

pub(super) fn show_column_width(ui: &mut Ui, width: f32, min: f32, busy: bool) -> Option<f32> {
    ui.label("Column width");
    ui.horizontal(|ui| {
        let narrower = ui
            .add_enabled(
                !busy && width > min,
                egui::Button::new("−").min_size(egui::vec2(44.0, 40.0)),
            )
            .on_hover_text("Narrower")
            .clicked();
        ui.label(format!("{width:.0} px"));
        let wider = ui
            .add_enabled(
                !busy && width < TABLE_MAX_COLUMN_WIDTH,
                egui::Button::new("+").min_size(egui::vec2(44.0, 40.0)),
            )
            .on_hover_text("Wider")
            .clicked();
        if narrower {
            Some((width - COLUMN_WIDTH_STEP).max(min))
        } else if wider {
            Some((width + COLUMN_WIDTH_STEP).min(TABLE_MAX_COLUMN_WIDTH))
        } else {
            None
        }
    })
    .inner
}

pub(super) fn show_column_sort(
    ui: &mut Ui,
    data: &DatabaseData,
    key: &str,
    intents: &mut Vec<Intent>,
) {
    ui.horizontal_wrapped(|ui| {
        for (label, descending) in [("▲  Sort ascending", false), ("▼  Sort descending", true)]
        {
            if ui.button(label).clicked() {
                intents.push(Intent::Action(Action::SetDatabaseSort {
                    page: data.page_id,
                    key: key.to_owned(),
                    descending,
                }));
                ui.close_menu();
            }
        }
    });
}

pub(super) fn show_property_header(
    ui: &mut Ui,
    data: &DatabaseData,
    property: &DatabaseProperty,
    style: PropertyEditorStyle,
    interaction: PropertyHeaderInteraction,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
) -> Option<f32> {
    let PropertyEditorStyle {
        width: column_width,
        busy,
        palette,
    } = style;
    let rename_id = ui.id().with(("property-header-rename", property.id));
    if let Some(mut name) = ui.ctx().data(|state| state.get_temp::<String>(rename_id)) {
        let response = ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(&mut name)
                .id(rename_id)
                .desired_width((column_width - 12.0).max(24.0)),
        );
        let cancel = (response.has_focus() || response.lost_focus())
            && ui.input(|input| input.key_pressed(egui::Key::Escape));
        let save = response.lost_focus()
            || (response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)));
        if cancel || save {
            if !cancel && !busy && !name.trim().is_empty() && name.trim() != property.name {
                intents.push(Intent::Action(Action::RenameDatabaseProperty {
                    property: property.id,
                    name: name.trim().to_owned(),
                }));
                drafts.properties.remove(&property.id);
            }
            response.surrender_focus();
            ui.ctx().data_mut(|state| state.remove::<String>(rename_id));
        } else {
            ui.ctx()
                .data_mut(|state| state.insert_temp(rename_id, name));
        }
        return None;
    }

    let sort_key = property.id.to_string();
    let is_active_sort = data.sort_key == sort_key;
    let sort_arrow = if is_active_sort {
        if data.sort_descending { " ▼" } else { " ▲" }
    } else {
        ""
    };
    let icon = property_icon(&property.kind);
    let label = format!("{icon}  {}{sort_arrow}", property.name);
    let text_color = if is_active_sort {
        palette.text
    } else {
        palette.muted
    };

    let mobile = matches!(interaction, PropertyHeaderInteraction::Mobile { .. });
    let header_h = if mobile { 42.0 } else { TABLE_HEADER_HEIGHT };
    let options_id = ui.make_persistent_id(("property-column-options", property.id));
    let options_open = !mobile && ui.memory(|memory| memory.is_popup_open(options_id));
    let show_more = matches!(
        interaction,
        PropertyHeaderInteraction::Desktop { hovered: true, .. }
    ) || options_open;
    let text_width = if show_more {
        (column_width - 38.0).max(24.0)
    } else {
        (column_width - 12.0).max(24.0)
    };

    let resp = ui.add_sized(
        [text_width, header_h],
        egui::Button::new(
            RichText::new(label)
                .font(FontId::proportional(12.5))
                .color(text_color)
                .strong(),
        )
        .frame(false),
    );

    let (press_id, hold) = match interaction {
        PropertyHeaderInteraction::Desktop { press_id, hold, .. }
        | PropertyHeaderInteraction::Mobile { press_id, hold } => (press_id, hold),
    };
    track_column_press(
        &resp,
        press_id,
        TableColumn::Property(property.id),
        busy,
        mobile,
    );
    if mobile {
        let popup_id = resp.id.with("column-panel");
        if hold == ColumnHold::OpenPanel || resp.secondary_clicked() {
            ui.memory_mut(|memory| memory.open_popup(popup_id));
        } else if hold == ColumnHold::Idle && resp.clicked() {
            toggle_sort(data, &sort_key, intents);
        }
        return crate::ui::menus::popup_below_widget(ui, popup_id, &resp, |ui| {
            let new_width = show_column_width(ui, column_width, TABLE_PROPERTY_MIN_WIDTH, busy);
            show_column_sort(ui, data, &sort_key, intents);
            ui.horizontal_wrapped(|ui| {
                show_property_column_actions(ui, data, property, style, rename_id, intents);
            });
            ui.separator();
            show_property_configuration(ui, property, busy, palette, false, intents, drafts);
            show_table_property_moves(ui, data, property, busy, intents);
            new_width
        })
        .and_then(|response| response.inner);
    }

    let resp = resp.on_hover_text(format!(
        "{} (Drag to move · Double click: rename · Right click: column options)",
        property.name
    ));
    if hold == ColumnHold::Idle && resp.double_clicked() && !busy {
        start_property_rename(ui, property, rename_id);
    } else if hold == ColumnHold::Idle && resp.clicked() {
        toggle_sort(data, &sort_key, intents);
    }

    resp.persistent_context_menu(|ui| {
        show_property_column_menu(ui, data, property, style, rename_id, intents, drafts);
    });

    if show_more {
        let more = ui.button(RichText::new("⋯").color(palette.muted).size(13.0));
        if more.clicked() || more.secondary_clicked() {
            ui.memory_mut(|memory| memory.open_popup(options_id));
        }
        crate::ui::menus::popup_below_widget(ui, options_id, &more, |ui| {
            show_property_column_menu(ui, data, property, style, rename_id, intents, drafts);
        });
    }
    None
}

fn show_property_column_menu(
    ui: &mut Ui,
    data: &DatabaseData,
    property: &DatabaseProperty,
    style: PropertyEditorStyle,
    rename_id: egui::Id,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
) {
    ui.persistent_menu_button("Edit property", |ui| {
        show_property_configuration(
            ui,
            property,
            style.busy,
            style.palette,
            false,
            intents,
            drafts,
        );
        show_table_property_moves(ui, data, property, style.busy, intents);
    });
    show_property_column_actions(ui, data, property, style, rename_id, intents);
}

fn show_table_property_moves(
    ui: &mut Ui,
    data: &DatabaseData,
    property: &DatabaseProperty,
    busy: bool,
    intents: &mut Vec<Intent>,
) {
    let column = TableColumn::Property(property.id);
    let visible: Vec<_> = data
        .table_column_order()
        .into_iter()
        .filter(|&column| data.table_column_visible(column))
        .collect();
    let Some(source) = visible.iter().position(|&item| item == column) else {
        return;
    };
    if let Some(direction) =
        property_move_buttons(ui, !busy && source > 0, !busy && source + 1 < visible.len())
    {
        let target = visible[source.checked_add_signed(direction as isize).unwrap()];
        let mut settings = data.view_settings.clone();
        if reorder_table_column(data, column, target, direction > 0, &mut settings, intents) {
            intents.push(Intent::Action(Action::SetDatabaseViewSettings {
                page: data.page_id,
                settings,
            }));
        }
    }
}

pub(super) fn reorder_table_column(
    data: &DatabaseData,
    column: TableColumn,
    target: TableColumn,
    after: bool,
    settings: &mut DatabaseViewSettings,
    intents: &mut Vec<Intent>,
) -> bool {
    if data.view_settings.table_column_order.is_empty()
        && let (TableColumn::Property(property), TableColumn::Property(target)) = (column, target)
    {
        intents.push(Intent::Action(Action::ReorderDatabaseProperty {
            database: data.page_id,
            property,
            target,
            after,
        }));
        false
    } else {
        let mut order = data.table_column_order();
        TableColumn::move_relative(&mut order, column, target, after);
        settings.table_column_order = order;
        true
    }
}

fn show_property_column_actions(
    ui: &mut Ui,
    data: &DatabaseData,
    property: &DatabaseProperty,
    style: PropertyEditorStyle,
    rename_id: egui::Id,
    intents: &mut Vec<Intent>,
) {
    if ui
        .add_enabled(!style.busy, egui::Button::new("Rename"))
        .clicked()
    {
        start_property_rename(ui, property, rename_id);
        ui.close_menu();
    }
    if ui
        .add_enabled(!style.busy, egui::Button::new("Hide"))
        .clicked()
    {
        let mut settings = data.view_settings.clone();
        settings
            .table_visible_properties
            .get_or_insert_with(|| data.properties.iter().map(|column| column.id).collect())
            .retain(|id| *id != property.id);
        intents.push(Intent::Action(Action::SetDatabaseViewSettings {
            page: data.page_id,
            settings,
        }));
        ui.close_menu();
    }
    show_delete_property(ui, property, style.busy, style.palette, intents);
}

fn start_property_rename(ui: &Ui, property: &DatabaseProperty, rename_id: egui::Id) {
    ui.ctx()
        .data_mut(|state| state.insert_temp(rename_id, property.name.clone()));
    ui.memory_mut(|memory| memory.request_focus(rename_id));
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod property_header_tests {
    use std::collections::HashMap;

    use crate::domain::model::DatabaseView;

    use super::*;

    #[test]
    fn double_click_renames_property_and_escape_cancels() {
        for cancel in [false, true] {
            let context = egui::Context::default();
            let property = DatabaseProperty {
                id: 7,
                name: "Status".into(),
                kind: "text".into(),
                options: Vec::new(),
            };
            let database = DatabaseData {
                page_id: 100,
                comments: Vec::new(),
                title: "Database".into(),
                icon: String::new(),
                view: DatabaseView::Table,
                gallery_columns: 3,
                view_settings: Default::default(),
                sort_key: "manual".into(),
                sort_descending: false,
                properties: vec![property.clone()],
                rows: Vec::new(),
            };
            let mut properties = HashMap::new();
            let mut titles = HashMap::new();
            let mut values = HashMap::new();
            let mut time = 0.0;
            let mut frame = |events| {
                time += 0.05;
                let mut intents = Vec::new();
                let mut rect = egui::Rect::NOTHING;
                let _ = context.run(
                    egui::RawInput {
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |context| {
                        egui::CentralPanel::default().show(context, |ui| {
                            show_property_header(
                                ui,
                                &database,
                                &property,
                                PropertyEditorStyle {
                                    width: TABLE_PROPERTY_WIDTH,
                                    busy: false,
                                    palette: Palette::new(false),
                                },
                                PropertyHeaderInteraction::Desktop {
                                    hovered: false,
                                    press_id: egui::Id::new("test-column-press"),
                                    hold: ColumnHold::Idle,
                                },
                                &mut intents,
                                &mut Drafts {
                                    properties: &mut properties,
                                    titles: &mut titles,
                                    values: &mut values,
                                },
                            );
                            rect = ui.min_rect();
                        });
                    },
                );
                (rect, intents)
            };
            let (rect, _) = frame(Vec::new());
            let position = rect.left_top() + egui::vec2(40.0, 15.0);
            for _ in 0..2 {
                for pressed in [true, false] {
                    frame(vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                }
            }
            frame(Vec::new());
            frame(vec![egui::Event::Text(" updated".into())]);
            let (_, intents) = frame(vec![egui::Event::Key {
                key: if cancel {
                    egui::Key::Escape
                } else {
                    egui::Key::Enter
                },
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let names: Vec<_> = intents
                .iter()
                .filter_map(|intent| match intent {
                    Intent::Action(Action::RenameDatabaseProperty { property: 7, name }) => {
                        Some(name.as_str())
                    }
                    _ => None,
                })
                .collect();
            if cancel {
                assert!(names.is_empty());
            } else {
                assert_eq!(names.len(), 1);
                assert!(names[0].contains("updated"));
            }
        }
    }
}
