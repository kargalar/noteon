use super::table_navigation;
use crate::ui::menus::{PersistentContextMenu, PersistentMenuUi};

use eframe::egui::{
    self, Color32, FontId, RichText, Ui,
    text::{CCursor, CCursorRange},
};

use crate::domain::model::{
    DatabaseData, DatabaseProperty, DatabaseRow, DatabaseView, DatabaseViewSettings, PageId,
    TableColumn,
};
use crate::worker::Action;

use crate::ui::{Intent, ThemeSection, palette::Palette};

use super::layout::{
    SELECTION_ACTIONS_GAP, resolve_vertical_height, selection_actions_height,
    show_vertical_resize_handle,
};
use super::property_menu::add_property_menu;
use super::property_value::{PropertyEditorStyle, property_editor};
use super::shared::{EMPTY_RECORD_NAME, format_date, table_border_color};
use super::table_columns::{
    ColumnGesture, ColumnHold, ColumnResize, DEFAULT_TABLE_MAX_ROWS_HEIGHT,
    PropertyHeaderInteraction, TABLE_ADD_PROP_WIDTH, TABLE_CREATED_MIN_WIDTH, TABLE_CREATED_WIDTH,
    TABLE_HEADER_HEIGHT, TABLE_NAME_MIN_WIDTH, TABLE_NAME_WIDTH, TABLE_OPEN_PAGE_BUTTON_MARGIN,
    TABLE_OPEN_PAGE_BUTTON_SIZE, TABLE_PROPERTY_MIN_WIDTH, TABLE_PROPERTY_WIDTH,
    TABLE_RECORD_ICON_WIDTH, TABLE_ROW_HEIGHT, auto_fit_created_column, auto_fit_name_column,
    auto_fit_property_column, handle_column_resize, live_column_width, reorder_table_column,
    show_column_sort, show_column_width, show_property_header, track_column_press,
    update_column_press,
};
use super::table_filter::table_row_matches;
use super::table_footer::{TABLE_FOOTER_HEIGHT, table_footer_cell, table_number_footer_cell};
use super::{Drafts, toggle_sort};

pub(super) const MOBILE_LONG_PRESS_SECS: f64 = 0.35;
pub(super) const MOBILE_MOVE_SLOP_PX: f32 = 10.0;
const MOBILE_REORDER_START_PX: f32 = 8.0;
const MOBILE_TABLE_DRAG_GLOBAL_ID: &str = "noteon-mobile-table-drag-active";

#[derive(Clone, Copy, PartialEq, Eq)]
enum MobileRowGesturePhase {
    Pending,
    LongPressed,
    Reordering,
}

#[derive(Clone, Copy)]
struct MobileRowGesture {
    row_id: crate::domain::model::PageId,
    press_pos: egui::Pos2,
    press_time: f64,
    phase: MobileRowGesturePhase,
}

#[derive(Clone, Copy)]
struct MobileRowMenu {
    row_id: crate::domain::model::PageId,
    anchor: egui::Pos2,
    opened_pass: u64,
}

fn route_mobile_horizontal_pan(
    ui: &Ui,
    press_id: egui::Id,
    scroll_drag_id: egui::Id,
    pan_blocked: bool,
) {
    let Some(origin) = ui.ctx().data(|d| d.get_temp::<egui::Pos2>(press_id)) else {
        return;
    };
    let position = ui.input(|input| {
        let pointer = &input.pointer;
        pointer
            .latest_pos()
            .filter(|_| pointer.primary_down() && !pointer.primary_pressed())
    });
    let Some(position) = position.filter(|_| !pan_blocked) else {
        ui.ctx().data_mut(|d| d.remove::<egui::Pos2>(press_id));
        return;
    };
    let distance = position - origin;
    if distance.length() <= MOBILE_MOVE_SLOP_PX {
        return;
    }
    ui.ctx().data_mut(|d| d.remove::<egui::Pos2>(press_id));
    if distance.x.abs() > distance.y.abs() {
        // Give horizontal swipes to the table scroller even when a row widget
        // or the vertical scroller was the initial drag target.
        ui.ctx().set_dragged_id(scroll_drag_id);
    }
}

pub(crate) fn is_mobile_table_drag_active_for(ctx: &egui::Context, database: PageId) -> bool {
    mobile_table_drag_owner(ctx) == Some(database)
}

pub(crate) fn is_mobile_table_drag_active(ctx: &egui::Context) -> bool {
    mobile_table_drag_owner(ctx).is_some()
}

fn mobile_table_drag_owner(ctx: &egui::Context) -> Option<PageId> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| {
        d.get_temp::<(u64, PageId)>(egui::Id::new(MOBILE_TABLE_DRAG_GLOBAL_ID))
            .filter(|(recorded_pass, _)| recorded_pass + 1 >= pass)
            .map(|(_, database)| database)
    })
}

fn update_global_mobile_table_drag(ctx: &egui::Context, database: PageId, pass: u64, active: bool) {
    let id = egui::Id::new(MOBILE_TABLE_DRAG_GLOBAL_ID);
    ctx.data_mut(|d| {
        if active {
            d.insert_temp(id, (pass, database));
        } else if d
            .get_temp::<(u64, PageId)>(id)
            .is_some_and(|(_, owner)| owner == database)
        {
            d.remove::<(u64, PageId)>(id);
        }
    });
}

fn mobile_reorder_target(
    row_hit_areas: &[(crate::domain::model::PageId, egui::Rect)],
    pos: egui::Pos2,
) -> Option<(crate::domain::model::PageId, bool, f32)> {
    let first = row_hit_areas.first()?;
    if pos.y < first.1.top() {
        return Some((first.0, false, first.1.top()));
    }
    for &(id, rect) in row_hit_areas {
        if pos.y >= rect.top() && pos.y <= rect.bottom() {
            let after = pos.y >= rect.center().y;
            let line_y = if after { rect.bottom() } else { rect.top() };
            return Some((id, after, line_y));
        }
    }
    let last = row_hit_areas.last()?;
    Some((last.0, true, last.1.bottom()))
}

pub(super) fn delete_selected_table_rows(ui: &Ui, data: &DatabaseData, intents: &mut Vec<Intent>) {
    if data.view != DatabaseView::Table {
        return;
    }
    let selection_id = egui::Id::new(("database-selected-rows", data.page_id));
    let selected: std::collections::HashSet<crate::domain::model::PageId> = ui
        .ctx()
        .data(|state| state.get_temp(selection_id))
        .unwrap_or_default();
    let selected_rows: Vec<_> = data
        .rows
        .iter()
        .filter(|row| selected.contains(&row.page.id))
        .collect();
    let focused_row = ui
        .ctx()
        .data(|state| {
            state.get_temp::<(egui::Id, crate::domain::model::PageId)>(egui::Id::new((
                "database-table-focused-row",
                data.page_id,
            )))
        })
        .filter(|(widget, page)| {
            ui.memory(|memory| memory.has_focus(*widget))
                && data.rows.iter().any(|row| row.page.id == *page)
        })
        .map(|(_, page)| page);
    let hovered_row = if ui.ctx().wants_keyboard_input() {
        None
    } else {
        ui.input(|input| input.pointer.hover_pos())
            .and_then(|position| {
                if ui.ctx().layer_id_at(position) != Some(ui.layer_id()) {
                    return None;
                }
                ui.ctx()
                    .data(|state| {
                        state.get_temp::<Vec<(crate::domain::model::PageId, egui::Rect)>>(
                            egui::Id::new(("database-table-row-hit-areas", data.page_id)),
                        )
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .find(|(page, rect)| {
                        rect.contains(position) && data.rows.iter().any(|row| row.page.id == *page)
                    })
                    .map(|(page, _)| page)
            })
    };
    // Multiple selected rows take priority; otherwise Delete acts on the current cell's row.
    let targets: Vec<_> = if selected_rows.len() > 1 {
        selected_rows.iter().map(|row| row.page.id).collect()
    } else {
        focused_row.or(hovered_row).into_iter().collect()
    };
    let delete_pressed =
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
    if !targets.is_empty() && delete_pressed {
        for page in targets {
            intents.push(Intent::Action(Action::Trash(page)));
        }
        if let Some(widget) = ui.memory(|memory| memory.focused()) {
            ui.memory_mut(|memory| memory.surrender_focus(widget));
        }
        ui.ctx().data_mut(|state| {
            state.remove::<std::collections::HashSet<crate::domain::model::PageId>>(selection_id);
            state.remove::<Option<crate::domain::model::PageId>>(egui::Id::new((
                "database-anchor-row",
                data.page_id,
            )));
        });
    }
}

pub(super) fn show_table(
    ui: &mut Ui,
    data: &mut DatabaseData,
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
    full_page: bool,
) {
    let query = ui
        .ctx()
        .data(|state| {
            let open = egui::Id::new(("database-table-find-open", data.page_id));
            let query = egui::Id::new(("database-table-find-query", data.page_id));
            if state.get_temp::<bool>(open).unwrap_or(false) {
                state.get_temp::<String>(query)
            } else {
                None
            }
        })
        .unwrap_or_default();
    let rows: Vec<&DatabaseRow> = data
        .rows
        .iter()
        .filter(|row| table_row_matches(row, &data.properties, &query))
        .collect();
    let visible_columns: Vec<_> = data
        .table_column_order()
        .into_iter()
        .filter(|&column| data.table_column_visible(column))
        .collect();
    let has_name = visible_columns.contains(&TableColumn::Name);
    let properties: std::collections::HashMap<_, _> = data
        .properties
        .iter()
        .map(|property| (property.id, property))
        .collect();
    let editable_columns: Vec<_> = visible_columns
        .iter()
        .filter_map(|column| match column {
            TableColumn::Name => Some(None),
            TableColumn::Created => None,
            TableColumn::Property(id) => {
                table_navigation::is_editable(properties[id]).then_some(Some(*id))
            }
        })
        .collect();
    let mut navigation =
        table_navigation::TableNavigation::begin(ui, data, &rows, &editable_columns, busy, drafts);

    let base_name_w = data
        .view_settings
        .table_name_width
        .unwrap_or(TABLE_NAME_WIDTH)
        .max(TABLE_NAME_MIN_WIDTH);
    let base_created_w = data
        .view_settings
        .table_created_width
        .unwrap_or(TABLE_CREATED_WIDTH);

    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let column_press_id = ui.make_persistent_id(("table-property-press", data.page_id));
    let column_gesture =
        update_column_press(ui.ctx(), column_press_id, &visible_columns, busy, mobile);
    let column_drag_active = matches!(
        column_gesture,
        Some(ColumnGesture::Held(_) | ColumnGesture::Drag { .. })
    );
    let row_h = if mobile { 48.0 } else { TABLE_ROW_HEIGHT };
    let header_h = if mobile { 42.0 } else { TABLE_HEADER_HEIGHT };
    let footer_h = if mobile { 36.0 } else { TABLE_FOOTER_HEIGHT };
    let touch_selecting = mobile
        && ui
            .ctx()
            .data(|d| d.get_temp::<bool>(egui::Id::new(("database-touch-select", data.page_id))))
            .unwrap_or(false);

    let gesture_id = egui::Id::new(("mobile-table-row-gesture", data.page_id));
    let menu_id = egui::Id::new(("mobile-table-row-menu", data.page_id));
    let focus_record_key = egui::Id::new(("pending-table-focus-record", data.page_id));
    let rename_record_key = egui::Id::new(("mobile-table-rename-record", data.page_id));
    let mut gesture: Option<MobileRowGesture> = if mobile {
        ui.ctx().data(|d| d.get_temp(gesture_id))
    } else {
        None
    };
    let mut row_menu: Option<MobileRowMenu> = if mobile {
        ui.ctx().data(|d| d.get_temp(menu_id))
    } else {
        None
    };
    let menu_was_open_at_start = row_menu.is_some();
    let mut long_press_consumed = false;
    let now = ui.input(|i| i.time);
    let pass_nr = ui.ctx().cumulative_pass_nr();
    let primary_pressed_top = mobile && ui.input(|i| i.pointer.primary_pressed());
    let primary_down_top = mobile && ui.input(|i| i.pointer.primary_down());
    let primary_released_top =
        mobile && ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary));
    let pointer_pos_top = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));

    if mobile {
        let rename_active = ui.ctx().data(|d| {
            d.get_temp::<Option<crate::domain::model::PageId>>(rename_record_key)
                .flatten()
        });
        if let Some(mut g) = gesture {
            if primary_released_top || !primary_down_top {
                if g.phase == MobileRowGesturePhase::Pending
                    && now - g.press_time >= MOBILE_LONG_PRESS_SECS
                    && pointer_pos_top
                        .is_none_or(|p| (p - g.press_pos).length() <= MOBILE_MOVE_SLOP_PX)
                {
                    g.phase = MobileRowGesturePhase::LongPressed;
                }
                if matches!(
                    g.phase,
                    MobileRowGesturePhase::LongPressed | MobileRowGesturePhase::Reordering
                ) {
                    long_press_consumed = true;
                }
                gesture = Some(g);
            } else if busy || touch_selecting || rename_active == Some(g.row_id) {
                gesture = None;
            } else {
                match g.phase {
                    MobileRowGesturePhase::Pending => {
                        if pointer_pos_top
                            .is_some_and(|p| (p - g.press_pos).length() > MOBILE_MOVE_SLOP_PX)
                        {
                            gesture = None;
                        } else if now - g.press_time >= MOBILE_LONG_PRESS_SECS {
                            g.phase = MobileRowGesturePhase::LongPressed;
                            gesture = Some(g);
                            ui.ctx().request_repaint();
                        } else {
                            let rem = (MOBILE_LONG_PRESS_SECS - (now - g.press_time)).max(0.016);
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_secs_f64(rem));
                            gesture = Some(g);
                        }
                    }
                    MobileRowGesturePhase::LongPressed => {
                        if data.sort_key == "manual"
                            && pointer_pos_top.is_some_and(|p| {
                                (p.y - g.press_pos.y).abs() >= MOBILE_REORDER_START_PX
                            })
                        {
                            g.phase = MobileRowGesturePhase::Reordering;
                            gesture = Some(g);
                            ui.ctx().request_repaint();
                        } else if data.sort_key != "manual"
                            && pointer_pos_top.is_some_and(|p| (p - g.press_pos).length() > 24.0)
                        {
                            gesture = None;
                        } else {
                            gesture = Some(g);
                        }
                    }
                    MobileRowGesturePhase::Reordering => {
                        gesture = Some(g);
                    }
                }
            }
        }
    }

    let reorder_drag_active = mobile
        && gesture.is_some_and(|g| {
            matches!(
                g.phase,
                MobileRowGesturePhase::LongPressed | MobileRowGesturePhase::Reordering
            )
        });
    let table_drag_active = reorder_drag_active || column_drag_active;
    update_global_mobile_table_drag(ui.ctx(), data.page_id, pass_nr, table_drag_active);

    let scroll_salt = ("table-horizontal-scroll", data.page_id);
    let horizontal_scroll_id = ui.make_persistent_id(egui::Id::new(scroll_salt));
    let horizontal_drag_id = horizontal_scroll_id.with("area");
    let pan_press_id = horizontal_drag_id.with("mobile-press");
    if mobile {
        let pan_blocked = table_drag_active || ui.memory(|memory| memory.any_popup_open());
        route_mobile_horizontal_pan(ui, pan_press_id, horizontal_drag_id, pan_blocked);
    } else {
        crate::ui::selection::suppress_marquee_for_scrollbar(ui, horizontal_scroll_id, 0);
    }
    let horizontal_dragging = mobile && ui.ctx().is_being_dragged(horizontal_drag_id);
    let mut resize_pressed = false;
    let mut scrollbar_pressed = false;
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;

    let scroll = egui::ScrollArea::horizontal()
        .id_salt(scroll_salt)
        .drag_to_scroll(mobile && !table_drag_active)
        .animated(!column_drag_active)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let name_w = live_column_width(ui, (data.page_id, TableColumn::Name), base_name_w);
            let created_w = live_column_width(ui, (data.page_id, TableColumn::Created), base_created_w);
            let mut columns: Vec<_> = visible_columns.iter().copied().map(|column| {
                let width = match column {
                    TableColumn::Name => name_w,
                    TableColumn::Created => created_w,
                    TableColumn::Property(id) => live_column_width(
                        ui,
                        (data.page_id, column),
                        data.view_settings.table_column_widths.get(&id).copied()
                            .unwrap_or(TABLE_PROPERTY_WIDTH),
                    ),
                };
                (column, width)
            }).collect();

            let data_columns_width = columns.iter().map(|&(_, width)| width).sum::<f32>();
            let table_width = data_columns_width + TABLE_ADD_PROP_WIDTH;

            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.set_min_width(table_width);

            let table_top = ui.cursor().min.y;
            let table_left = ui.cursor().min.x;
            let data_right = table_left + data_columns_width;
            let table_right = table_left + table_width.max(ui.available_width());
            let mut settings = data.view_settings.clone();
            let (column_placeholder, column_scroll_delta, order_changed) = preview_column_drop(
                ui,
                data,
                &properties,
                &mut columns,
                &mut settings,
                egui::pos2(table_left, table_top),
                header_h,
                column_gesture,
                palette,
                intents,
            );

            let name_left = columns.iter().scan(table_left, |x, &(column, width)| {
                let left = *x;
                *x += width;
                Some((column, left))
            }).find_map(|(column, left)| (column == TableColumn::Name).then_some(left));
            let header = show_table_header(
                ui,
                data,
                HeaderColumns {
                    columns: &columns,
                    properties: &properties,
                    press_id: column_press_id,
                    gesture: column_gesture,
                    placeholder: column_placeholder,
                    mobile,
                },
                header_h,
                busy,
                palette,
                intents,
                drafts,
                &mut settings,
            );
            let header_changed = header.inner;
            let header = header.response.rect;
            paint_table_row_extension(
                ui,
                data_right..table_right,
                header.top()..header.bottom(),
                palette,
            );

            // 2. Data Rows
            let selection_id = egui::Id::new(("database-selected-rows", data.page_id));
            let anchor_id = egui::Id::new(("database-anchor-row", data.page_id));
            let mut selected_rows: std::collections::HashSet<crate::domain::model::PageId> = ui
                .ctx()
                .data(|d| d.get_temp(selection_id))
                .unwrap_or_default();
            let mut anchor_row: Option<crate::domain::model::PageId> =
                ui.ctx().data(|d| d.get_temp(anchor_id)).flatten();

            let valid_ids: std::collections::HashSet<_> = rows.iter().map(|r| r.page.id).collect();
            selected_rows.retain(|id| valid_ids.contains(id));
            if let Some(anchor) = anchor_row
                && !valid_ids.contains(&anchor)
            {
                anchor_row = None;
            }

            let (is_ctrl, is_shift) =
                ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
            let primary_clicked =
                ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Primary));
            let secondary_clicked =
                ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
            let primary_down = ui.input(|i| i.pointer.primary_down());
            let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
            let primary_released =
                ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary));
            let pointer_pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));

            let marquee_anchor_id = egui::Id::new(("database-table-marquee-anchor", data.page_id));
            let marquee_active_id = egui::Id::new(("database-table-marquee-active", data.page_id));
            let marquee_base_id = egui::Id::new(("database-table-marquee-base", data.page_id));

            let mut marquee_anchor: Option<egui::Pos2> =
                ui.ctx().data(|d| d.get_temp(marquee_anchor_id)).flatten();
            let mut marquee_active: bool = ui
                .ctx()
                .data(|d| d.get_temp(marquee_active_id))
                .unwrap_or(false);
            let mut marquee_base: std::collections::HashSet<crate::domain::model::PageId> = ui
                .ctx()
                .data(|d| d.get_temp(marquee_base_id))
                .unwrap_or_default();

            if !selected_rows.is_empty() && !ui.ctx().wants_keyboard_input() {
                let delete_pressed =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
                if delete_pressed {
                    for id in &selected_rows {
                        intents.push(Intent::Action(Action::Trash(*id)));
                    }
                    selected_rows.clear();
                    anchor_row = None;
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    selected_rows.clear();
                    anchor_row = None;
                }
            }

            let natural_rows_h = (rows.len() as f32 * row_h).max(row_h);
            let (active_rows_h, fixed_height) = if full_page {
                let mut footer_height = row_h + footer_h;
                if !selected_rows.is_empty() {
                    footer_height += selection_actions_height(ui);
                }
                (
                    (ui.available_height() - footer_height).max(row_h),
                    true,
                )
            } else {
                resolve_vertical_height(
                    ui,
                    data,
                    natural_rows_h,
                    DEFAULT_TABLE_MAX_ROWS_HEIGHT,
                    row_h,
                )
            };

            let rows_start_cursor = ui.cursor().min;
            let rows_area = egui::Rect::from_min_size(
                rows_start_cursor,
                egui::vec2(table_width.max(ui.available_width()), active_rows_h),
            );
            let rows_content = egui::Rect::from_min_size(
                rows_start_cursor,
                egui::vec2(table_width, natural_rows_h.min(active_rows_h)),
            );
            let rows_scroll_salt = ("table-rows-vscroll", data.page_id);
            if !mobile {
                let rows_scroll_id = ui.make_persistent_id(egui::Id::new(rows_scroll_salt));
                crate::ui::selection::suppress_marquee_for_scrollbar(ui, rows_scroll_id, 1);
            }
            let scrollbar_held = !mobile && crate::ui::selection::marquee_blocked_by_scrollbar(ui);
            if scrollbar_held {
                marquee_anchor = None;
                marquee_active = false;
                marquee_base.clear();
            } else if !mobile
                && primary_pressed
                && let Some(pos) = pointer_pos
                && ui.rect_contains_pointer(rows_area)
                && !rows_content.contains(pos)
            {
                marquee_anchor = Some(pos);
                marquee_active = false;
                marquee_base = if is_ctrl {
                    selected_rows.clone()
                } else {
                    std::collections::HashSet::new()
                };
            }

            if !mobile && primary_down && let (Some(anchor), Some(pos)) = (marquee_anchor, pointer_pos) {
                let delta = (pos - anchor).length();
                if !marquee_active && delta > 6.0 {
                    marquee_active = true;
                    if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
                        ui.ctx().memory_mut(|m| m.surrender_focus(focused));
                    }
                }
            }

            let selection_rect = if marquee_active
                && let (Some(anchor), Some(pos)) = (marquee_anchor, pointer_pos)
            {
                let rect = egui::Rect::from_two_pos(anchor, pos);
                let painter = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new(("table-marquee-painter", data.page_id)),
                ));
                painter.rect_filled(
                    rect,
                    2.0,
                    Color32::from_rgba_unmultiplied(
                        palette.accent.r(),
                        palette.accent.g(),
                        palette.accent.b(),
                        30,
                    ),
                );
                painter.rect_stroke(
                    rect,
                    2.0,
                    egui::Stroke::new(1.2_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
                let edge_zone = 28.0;
                if pos.y < rows_area.top() + edge_zone {
                    let speed = ((rows_area.top() + edge_zone - pos.y) * 0.45).clamp(2.0, 18.0);
                    ui.scroll_with_delta(egui::vec2(0.0, speed));
                } else if pos.y > rows_area.bottom() - edge_zone {
                    let speed =
                        ((pos.y - (rows_area.bottom() - edge_zone)) * 0.45).clamp(2.0, 18.0);
                    ui.scroll_with_delta(egui::vec2(0.0, -speed));
                }
                ui.ctx().request_repaint();
                Some(rect)
            } else {
                None
            };

            let pending_focus_record: Option<crate::domain::model::PageId> =
                ui.ctx().data(|d| d.get_temp(focus_record_key));
            let mut mobile_renaming: Option<crate::domain::model::PageId> = if mobile {
                ui.ctx().data(|d| d.get_temp(rename_record_key)).flatten()
            } else {
                None
            };
            if !has_name && let Some(pending_id) = pending_focus_record && !busy {
                ui.ctx().data_mut(|state| state.remove::<PageId>(focus_record_key));
                intents.push(Intent::Open(pending_id, None));
            }
            if mobile && has_name && let Some(pending_id) = pending_focus_record {
                mobile_renaming = Some(pending_id);
                ui.ctx().data_mut(|d| {
                    d.insert_temp(rename_record_key, Some(pending_id));
                });
            }
            let pending_focus_row_idx = pending_focus_record
                .or(navigation.pending_record())
                .and_then(|target_id| rows.iter().position(|r| r.page.id == target_id));

            let mut vscroll = egui::ScrollArea::vertical()
                .id_salt(rows_scroll_salt)
                .drag_to_scroll(mobile && !reorder_drag_active && !horizontal_dragging)
                .max_height(active_rows_h)
                .min_scrolled_height(active_rows_h)
                .auto_shrink([false, !fixed_height]);
            if let Some(focus_idx) = pending_focus_row_idx {
                let target_bottom = (focus_idx + 1) as f32 * row_h;
                let offset = (target_bottom - active_rows_h).max(0.0);
                vscroll = vscroll.vertical_scroll_offset(offset);
            }
            let mut row_hit_areas = Vec::new();
            let rows_scroll = vscroll.show_rows(ui, row_h, rows.len(), |ui, visible| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                for row_pos in visible {
                    let row = rows[row_pos];
                    let row_id = row.page.id;
                    let row_cursor = ui.cursor().min;
                    let row_rect = egui::Rect::from_min_size(
                        row_cursor,
                        egui::vec2(table_width, row_h),
                    );
                    row_hit_areas.push((row_id, row_rect.intersect(ui.clip_rect())));
                    if let Some(sel_rect) = selection_rect {
                        if sel_rect.intersects(row_rect) {
                            selected_rows.insert(row_id);
                        } else if !marquee_base.contains(&row_id) {
                            selected_rows.remove(&row_id);
                        }
                    }
                    let is_row_selected = selected_rows.contains(&row_id);
                    let row_hovered = ui.rect_contains_pointer(row_rect);
                    let sel_box_rect = name_left.map_or(egui::Rect::NOTHING, |left| {
                        egui::Rect::from_center_size(
                            egui::pos2(left + 8.0, row_cursor.y + 10.0),
                            egui::vec2(14.0, 14.0),
                        )
                    });

                    if !mobile
                        && primary_clicked
                        && !marquee_active
                        && let Some(pos) = pointer_pos
                        && row_rect.contains(pos)
                        && !sel_box_rect.contains(pos)
                    {
                        if is_ctrl {
                            if selected_rows.contains(&row_id) {
                                selected_rows.remove(&row_id);
                            } else {
                                selected_rows.insert(row_id);
                                anchor_row = Some(row_id);
                            }
                            if let Some(f) = ui.ctx().memory(|m| m.focused()) {
                                ui.ctx().memory_mut(|m| m.surrender_focus(f));
                            }
                        } else if is_shift {
                            let anchor = anchor_row.unwrap_or(row_id);
                            let p1 = rows.iter().position(|r| r.page.id == anchor).unwrap_or(0);
                            let p2 = rows.iter().position(|r| r.page.id == row_id).unwrap_or(0);
                            let start = p1.min(p2);
                            let end = p1.max(p2);
                            selected_rows.clear();
                            for r in &rows[start..=end] {
                                selected_rows.insert(r.page.id);
                            }
                            if let Some(f) = ui.ctx().memory(|m| m.focused()) {
                                ui.ctx().memory_mut(|m| m.surrender_focus(f));
                            }
                        }
                    }
                    if secondary_clicked
                        && !marquee_active
                        && let Some(pos) = pointer_pos
                        && row_rect.contains(pos)
                        && !selected_rows.contains(&row_id)
                    {
                        selected_rows.clear();
                        selected_rows.insert(row_id);
                        anchor_row = Some(row_id);
                    }

                    let is_gesture_target = mobile
                        && gesture.is_some_and(|g| {
                            g.row_id == row_id
                                && matches!(
                                    g.phase,
                                    MobileRowGesturePhase::LongPressed
                                        | MobileRowGesturePhase::Reordering
                                )
                        });
                    let focused_before = ui.memory(|memory| memory.focused());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                        for (index, &(column, width)) in columns.iter().enumerate() {
                            let first = index == 0;
                            if column_placeholder == Some(column) {
                                table_cell(ui, width, row_h, palette, first, true, |_, _| {});
                                continue;
                            }
                            match column {
                                TableColumn::Name => {
                        table_cell(
                            ui,
                            width,
                            row_h,
                            palette,
                            first,
                            is_row_selected || is_gesture_target,
                            |ui, cell_hovered| {
                                let hovered = row_hovered || cell_hovered;
                                let name_cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(name_left.unwrap_or(table_left), row_cursor.y),
                                    egui::vec2(width, row_h),
                                );

                                if mobile {
                                    let icon = if row.page.icon.is_empty() {
                                        "📄"
                                    } else {
                                        &row.page.icon
                                    };
                                    if touch_selecting {
                                        let mut checked = is_row_selected;
                                        if ui
                                            .add_sized(
                                                [32.0, 32.0],
                                                egui::Checkbox::without_text(&mut checked),
                                            )
                                            .changed()
                                        {
                                            if checked {
                                                selected_rows.insert(row_id);
                                                anchor_row = Some(row_id);
                                            } else {
                                                selected_rows.remove(&row_id);
                                            }
                                        }
                                        ui.add_space(4.0);
                                    }
                                    let new_icon = ui
                                        .allocate_ui_with_layout(
                                            egui::vec2(28.0, row_h),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                crate::ui::icon_picker_button(
                                                    ui,
                                                    ("table-row-icon", row.page.id),
                                                    icon,
                                                    16.0,
                                                    None,
                                                )
                                            },
                                        )
                                        .inner;
                                    if let Some(new_icon) = new_icon {
                                        intents.push(Intent::Action(
                                            Action::SetDatabaseRecordIcon {
                                                page: row.page.id,
                                                icon: new_icon,
                                            },
                                        ));
                                    }
                                    ui.add_space(4.0);
                                    let title = drafts
                                        .titles
                                        .entry(row.page.id)
                                        .or_insert_with(|| row.page.title.clone());
                                    let title_edit_id =
                                        egui::Id::new(("table-row-title-edit", row.page.id));
                                    let avail_title_w =
                                        (name_cell_rect.right() - ui.cursor().min.x - 6.0)
                                            .max(40.0);

                                    if mobile_renaming == Some(row.page.id) {
                                        let edit_w = (avail_title_w - 38.0).max(30.0);
                                        let resp = ui.add_enabled(
                                            !busy,
                                            egui::TextEdit::singleline(title)
                                                .id(title_edit_id)
                                                .hint_text(
                                                    RichText::new(EMPTY_RECORD_NAME)
                                                        .color(palette.muted),
                                                )
                                                .desired_width(edit_w)
                                                .font(FontId::proportional(14.0)),
                                        );
                                        let just_focused = pending_focus_record == Some(row.page.id);
                                        if just_focused && !busy {
                                            resp.request_focus();
                                            let mut state = egui::text_edit::TextEditState::load(
                                                ui.ctx(),
                                                resp.id,
                                            )
                                            .unwrap_or_default();
                                            let char_count = title.chars().count();
                                            state.cursor.set_char_range(Some(CCursorRange::two(
                                                CCursor::new(0),
                                                CCursor::new(char_count),
                                            )));
                                            state.store(ui.ctx(), resp.id);
                                            ui.ctx().data_mut(|d| {
                                                d.remove::<crate::domain::model::PageId>(
                                                    focus_record_key,
                                                );
                                            });
                                            ui.ctx().request_repaint();
                                        }
                                        if resp.changed() {
                                            intents.push(Intent::PageTitleChanged(
                                                row.page.id,
                                                title.clone(),
                                            ));
                                        }
                                        let done_btn = ui.add_sized(
                                            [34.0, 34.0],
                                            egui::Button::new("✓"),
                                        );
                                        let finished = done_btn.clicked()
                                            || (!just_focused && resp.lost_focus())
                                            || (!just_focused
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                        if finished {
                                            mobile_renaming = None;
                                            ui.ctx().data_mut(|d| {
                                                d.insert_temp::<Option<crate::domain::model::PageId>>(
                                                    rename_record_key,
                                                    None,
                                                );
                                            });
                                        }
                                    } else {
                                        let display_text = if title.is_empty() {
                                            EMPTY_RECORD_NAME
                                        } else {
                                            title.as_str()
                                        };
                                        let text_color = if title.is_empty() {
                                            palette.muted
                                        } else {
                                            palette.text
                                        };
                                        let (title_rect, tap_resp) = ui.allocate_exact_size(
                                            egui::vec2(avail_title_w, row_h - 4.0),
                                            egui::Sense::click(),
                                        );
                                        let mut job = egui::text::LayoutJob::simple_singleline(
                                            display_text.to_owned(),
                                            FontId::proportional(14.0),
                                            text_color,
                                        );
                                        job.wrap.max_width = (title_rect.width() - 4.0).max(1.0);
                                        job.wrap.max_rows = 1;
                                        job.wrap.break_anywhere = true;
                                        let galley = ui.fonts(|f| f.layout_job(job));
                                        let text_pos = egui::pos2(
                                            title_rect.left() + 2.0,
                                            title_rect.center().y - galley.size().y * 0.5,
                                        );
                                        ui.painter()
                                            .with_clip_rect(title_rect.intersect(ui.clip_rect()))
                                            .galley(text_pos, galley, text_color);

                                        if !busy
                                            && !touch_selecting
                                            && !menu_was_open_at_start
                                            && gesture.is_none()
                                            && primary_pressed_top
                                            && pointer_pos_top.is_some_and(|p| title_rect.contains(p))
                                        {
                                            gesture = Some(MobileRowGesture {
                                                row_id,
                                                press_pos: pointer_pos_top.unwrap(),
                                                press_time: now,
                                                phase: MobileRowGesturePhase::Pending,
                                            });
                                            ui.ctx().request_repaint_after(
                                                std::time::Duration::from_secs_f64(
                                                    MOBILE_LONG_PRESS_SECS,
                                                ),
                                            );
                                        }

                                        if tap_resp.clicked()
                                            && !busy
                                            && !long_press_consumed
                                            && !menu_was_open_at_start
                                        {
                                            if touch_selecting {
                                                if is_row_selected {
                                                    selected_rows.remove(&row_id);
                                                } else {
                                                    selected_rows.insert(row_id);
                                                    anchor_row = Some(row_id);
                                                }
                                            } else {
                                                intents.push(Intent::Open(row.page.id, None));
                                            }
                                        }
                                    }
                                    return;
                                }

                                let mut sel_box_hit: Option<egui::Rect> = None;
                                if hovered || is_row_selected {
                                    sel_box_hit = Some(sel_box_rect.expand(2.0));
                                    let sel_resp = ui.interact(
                                        sel_box_rect,
                                        ui.id().with(("row-sel", row.page.id)),
                                        egui::Sense::click(),
                                    );
                                    let check_stroke = egui::Stroke::new(
                                        1.0_f32,
                                        if is_row_selected {
                                            palette.accent
                                        } else {
                                            palette.muted
                                        },
                                    );
                                    ui.painter().rect_stroke(
                                        sel_box_rect,
                                        3.0,
                                        check_stroke,
                                        egui::StrokeKind::Inside,
                                    );
                                    if is_row_selected {
                                        ui.painter().rect_filled(
                                            sel_box_rect.shrink(2.5),
                                            2.0,
                                            palette.accent,
                                        );
                                    }
                                    if sel_resp.clicked() && !marquee_active {
                                        if let Some(f) = ui.ctx().memory(|m| m.focused()) {
                                            ui.ctx().memory_mut(|m| m.surrender_focus(f));
                                        }
                                        if is_ctrl || !is_shift {
                                            if selected_rows.contains(&row_id) {
                                                selected_rows.remove(&row_id);
                                            } else {
                                                selected_rows.insert(row_id);
                                                anchor_row = Some(row_id);
                                            }
                                        } else if is_shift {
                                            let anchor = anchor_row.unwrap_or(row_id);
                                            let p1 = rows
                                                .iter()
                                                .position(|r| r.page.id == anchor)
                                                .unwrap_or(0);
                                            let p2 = rows
                                                .iter()
                                                .position(|r| r.page.id == row_id)
                                                .unwrap_or(0);
                                            let start = p1.min(p2);
                                            let end = p1.max(p2);
                                            selected_rows.clear();
                                            for r in &rows[start..=end] {
                                                selected_rows.insert(r.page.id);
                                            }
                                        }
                                    }
                                }
                                ui.add_space(18.0);

                                let icon_start_x = ui.cursor().min.x;
                                let icon = if row.page.icon.is_empty() {
                                    "📄"
                                } else {
                                    &row.page.icon
                                };
                                let new_icon = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(TABLE_RECORD_ICON_WIDTH, TABLE_ROW_HEIGHT),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            crate::ui::icon_picker_button(
                                                ui,
                                                ("table-row-icon", row.page.id),
                                                icon,
                                                13.0,
                                                None,
                                            )
                                        },
                                    )
                                    .inner;
                                if let Some(new_icon) = new_icon {
                                    intents.push(Intent::Action(Action::SetDatabaseRecordIcon {
                                        page: row.page.id,
                                        icon: new_icon,
                                    }));
                                }
                                let icon_hit_rect = egui::Rect::from_min_max(
                                    egui::pos2(icon_start_x, name_cell_rect.top()),
                                    egui::pos2(ui.cursor().min.x + 2.0, name_cell_rect.bottom()),
                                );
                                let icon_drag = ui.interact(
                                    icon_hit_rect,
                                    ui.id().with(("table-row-icon-drag", row.page.id)),
                                    egui::Sense::drag(),
                                );
                                icon_drag.dnd_set_drag_payload(
                                    crate::ui::page_transfer::PageDragPayload {
                                        pages: if selected_rows.contains(&row.page.id) {
                                            rows.iter()
                                                .filter(|row| selected_rows.contains(&row.page.id))
                                                .map(|row| row.page.id)
                                                .collect()
                                        } else {
                                            vec![row.page.id]
                                        },
                                    },
                                );
                                if data.sort_key == "manual" {
                                    icon_drag.on_hover_text("Drag to reorder records");
                                }

                                let title = drafts
                                    .titles
                                    .entry(row.page.id)
                                    .or_insert_with(|| row.page.title.clone());
                                let open_btn_rect = egui::Rect::from_center_size(
                                    egui::pos2(
                                        name_cell_rect.right()
                                            - TABLE_OPEN_PAGE_BUTTON_MARGIN
                                            - TABLE_OPEN_PAGE_BUTTON_SIZE.x * 0.5,
                                        name_cell_rect.center().y,
                                    ),
                                    TABLE_OPEN_PAGE_BUTTON_SIZE,
                                );
                                let width_avail = ui.available_width().max(24.0);

                                let title_edit_id =
                                    egui::Id::new(("table-row-title-edit", row.page.id));

                                let text_color =
                                    if crate::ui::page_transfer::is_cut(ui.ctx(), row.page.id) {
                                        palette.muted
                                    } else {
                                        palette.text
                                    };

                                let display_text = if title.is_empty() {
                                    EMPTY_RECORD_NAME
                                } else {
                                    title.as_str()
                                };
                                let text_width = ui.fonts(|f| {
                                    f.layout_no_wrap(
                                        display_text.to_string(),
                                        FontId::proportional(13.0),
                                        Color32::WHITE,
                                    )
                                    .rect
                                    .width()
                                });
                                let title_edit_w = (text_width + 8.0).clamp(24.0, width_avail);

                                let response = ui.add_enabled(
                                    !busy,
                                    egui::TextEdit::singleline(title)
                                        .id(title_edit_id)
                                        .hint_text(
                                            RichText::new(EMPTY_RECORD_NAME).color(palette.muted),
                                        )
                                        .text_color(text_color)
                                        .desired_width(title_edit_w)
                                        .font(FontId::proportional(13.0))
                                        .frame(false)
                                        .margin(egui::Margin::ZERO),
                                );

                                if pending_focus_record == Some(row.page.id) && !busy {
                                    response.request_focus();
                                    let mut state =
                                        egui::text_edit::TextEditState::load(ui.ctx(), response.id)
                                            .unwrap_or_default();
                                    let char_count = title.chars().count();
                                    let range = CCursorRange::two(
                                        CCursor::new(0),
                                        CCursor::new(char_count),
                                    );
                                    state.cursor.set_char_range(Some(range));
                                    state.store(ui.ctx(), response.id);
                                    ui.ctx().data_mut(|d| {
                                        d.remove::<crate::domain::model::PageId>(focus_record_key);
                                    });
                                    ui.ctx().request_repaint();
                                }

                                navigation.register(ui, row.page.id, None, &response);

                                if response.changed() {
                                    intents
                                        .push(Intent::PageTitleChanged(row.page.id, title.clone()));
                                }

                                response.persistent_context_menu(|ui| {
                                    let rows_to_copy: Vec<&DatabaseRow> =
                                        if selected_rows.contains(&row.page.id) {
                                            rows.iter()
                                                .copied()
                                                .filter(|row| selected_rows.contains(&row.page.id))
                                                .collect()
                                        } else {
                                            vec![row]
                                        };
                                    for (label, cut) in
                                        [("Copy pages  Ctrl+C", false), ("Cut pages  Ctrl+X", true)]
                                    {
                                        if ui.button(label).clicked() {
                                            crate::ui::page_transfer::copy_pages(
                                                ui.ctx(),
                                                rows_to_copy
                                                    .iter()
                                                    .map(|row| row.page.id)
                                                    .collect(),
                                                &rows_to_copy
                                                    .iter()
                                                    .map(|row| row.page.display_title().to_owned())
                                                    .collect::<Vec<_>>(),
                                                cut,
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                    if crate::ui::page_transfer::has_clipboard(ui.ctx()) {
                                        let count = crate::ui::page_transfer::clipboard_page_count(
                                            ui.ctx(),
                                        );
                                        let label = if count == 1 {
                                            "Paste page  Ctrl+V".to_owned()
                                        } else {
                                            format!("Paste {count} pages  Ctrl+V")
                                        };
                                        if ui.button(label).clicked() {
                                            if let Some(action) =
                                                crate::ui::page_transfer::paste_action(
                                                    ui.ctx(),
                                                    Some(data.page_id),
                                                    None,
                                                    None,
                                                )
                                            {
                                                intents.push(Intent::Action(action));
                                            }
                                            ui.close_menu();
                                        }
                                    }
                                    ui.separator();
                                    if selected_rows.contains(&row.page.id)
                                        && selected_rows.len() > 1
                                    {
                                        let count = selected_rows.len();
                                        ui.label(
                                            RichText::new(format!("{count} records selected"))
                                                .small()
                                                .color(palette.muted),
                                        );
                                        ui.separator();
                                        if ui.button(format!("Duplicate {count} records")).clicked()
                                        {
                                            for id in &selected_rows {
                                                intents
                                                    .push(Intent::Action(Action::Duplicate(*id)));
                                            }
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(
                                                RichText::new(format!(
                                                    "Move {count} records to trash"
                                                ))
                                                .color(palette.danger),
                                            )
                                            .clicked()
                                        {
                                            for id in &selected_rows {
                                                intents.push(Intent::Action(Action::Trash(*id)));
                                            }
                                            ui.close_menu();
                                        }
                                    } else {
                                        if ui.button("↗  Open page").clicked() {
                                            intents.push(Intent::Open(row.page.id, None));
                                            ui.close_menu();
                                        }
                                        if ui.button("🗖  Diyalog olarak aç").clicked() {
                                            intents.push(Intent::OpenInDialog(row.page.id));
                                            ui.close_menu();
                                        }
                                        if ui.button("Duplicate").clicked() {
                                            intents.push(Intent::Action(Action::Duplicate(
                                                row.page.id,
                                            )));
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(
                                                RichText::new("Move to trash")
                                                    .color(palette.danger),
                                            )
                                            .clicked()
                                        {
                                            intents
                                                .push(Intent::Action(Action::Trash(row.page.id)));
                                            ui.close_menu();
                                        }
                                    }
                                    ui.separator();
                                    if ui.button("🎨 Temayı düzenle").clicked() {
                                        intents
                                            .push(Intent::OpenSettingsTheme(ThemeSection::Table));
                                        ui.close_menu();
                                    }
                                });

                                let open_button = if cell_hovered {
                                    let mut overlay = ui.new_child(
                                        egui::UiBuilder::new()
                                            .id_salt(("table-row-open-page", row.page.id))
                                            .max_rect(open_btn_rect)
                                            .layout(egui::Layout::centered_and_justified(
                                                egui::Direction::TopDown,
                                            )),
                                    );
                                    let open_resp = overlay
                                        .add(egui::Button::new("↗").sense(egui::Sense::click_and_drag()))
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Open page");
                                    if open_resp.clicked() {
                                        intents.push(Intent::Open(row.page.id, None));
                                    }
                                    Some(open_resp.rect)
                                } else {
                                    None
                                };

                                let is_interactive = pointer_pos.is_some_and(|pos| {
                                    sel_box_hit.is_some_and(|r| r.contains(pos))
                                        || icon_hit_rect.contains(pos)
                                        || response.rect.contains(pos)
                                        || open_button.is_some_and(|rect| rect.contains(pos))
                                });

                                let in_empty_space = pointer_pos
                                    .is_some_and(|pos| name_cell_rect.contains(pos))
                                    && !is_interactive;

                                if in_empty_space && !marquee_active && !busy {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                                    if primary_clicked
                                        && !is_ctrl
                                        && !is_shift
                                        && ui.ctx().dragged_id().is_none()
                                    {
                                        response.request_focus();
                                        let mut state = egui::text_edit::TextEditState::load(
                                            ui.ctx(),
                                            title_edit_id,
                                        )
                                        .unwrap_or_default();
                                        let char_count = title.chars().count();
                                        state.cursor.set_char_range(Some(CCursorRange::two(
                                            CCursor::new(0),
                                            CCursor::new(char_count),
                                        )));
                                        state.store(ui.ctx(), title_edit_id);
                                    }
                                }
                            },
                        );
                                }
                                TableColumn::Created => {
                            table_cell(
                                ui,
                                width,
                                row_h,
                                palette,
                                first,
                                is_row_selected,
                                |ui, _| {
                                    ui.label(
                                        RichText::new(format_date(row.page.created_at))
                                            .font(FontId::proportional(12.0))
                                            .color(palette.muted),
                                    );
                                },
                            );
                                }
                                TableColumn::Property(id) => {
                                    let property = properties[&id];
                            let (cell_rect, response) = table_cell(
                                ui,
                                width,
                                row_h,
                                palette,
                                first,
                                is_row_selected,
                                |ui, _| {
                                    ui.push_id(
                                        ("table-prop-cell", row.page.id, property.id),
                                        |ui| {
                                            let response = property_editor(
                                                ui,
                                                row,
                                                property,
                                                PropertyEditorStyle {
                                                    width: width,
                                                    busy,
                                                    palette,
                                                },
                                                intents,
                                                drafts.values,
                                            );
                                            if table_navigation::is_editable(property) {
                                                navigation.register(
                                                    ui,
                                                    row.page.id,
                                                    Some(property.id),
                                                    &response,
                                                );
                                            }
                                            response
                                        },
                                    )
                                    .inner
                                },
                            );

                            let is_text_editable = matches!(
                                property.kind.as_str(),
                                "text" | "number" | "url" | "email" | "phone"
                            );
                            if is_text_editable && !busy {
                                let in_cell =
                                    pointer_pos.is_some_and(|pos| cell_rect.contains(pos));
                                let in_widget =
                                    pointer_pos.is_some_and(|pos| response.rect.contains(pos));
                                if in_cell && !marquee_active {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                                    if primary_clicked
                                        && !is_ctrl
                                        && !is_shift
                                        && ui.ctx().dragged_id().is_none()
                                        && !in_widget
                                    {
                                        response.request_focus();
                                        let edit_id = egui::Id::new((
                                            "database-property-value",
                                            row.page.id,
                                            property.id,
                                        ));
                                        let mut state =
                                            egui::text_edit::TextEditState::load(ui.ctx(), edit_id)
                                                .unwrap_or_default();
                                        let current_val = drafts
                                            .values
                                            .get(&(row.page.id, property.id))
                                            .or_else(|| row.values.get(&property.id))
                                            .map(String::as_str)
                                            .unwrap_or("");
                                        let char_count = current_val.chars().count();
                                        state.cursor.set_char_range(Some(CCursorRange::two(
                                            CCursor::new(char_count),
                                            CCursor::new(char_count),
                                        )));
                                        state.store(ui.ctx(), edit_id);
                                    }
                                }
                            }
                                }
                            }
                        }
                        if !has_name {
                            table_cell(ui, TABLE_ADD_PROP_WIDTH, row_h, palette, columns.is_empty(),
                                is_row_selected || is_gesture_target, |ui, _| {
                                let response = ui.add_enabled(!busy,
                                    egui::Button::new(if touch_selecting && is_row_selected { "✓" } else { "↗" })
                                        .frame(false)
                                        .sense(if mobile { egui::Sense::click() } else { egui::Sense::click_and_drag() }),
                                ).on_hover_text("Open record");
                                if mobile && !touch_selecting && !menu_was_open_at_start && gesture.is_none()
                                    && primary_pressed_top && response.is_pointer_button_down_on()
                                    && let Some(press_pos) = pointer_pos_top {
                                    gesture = Some(MobileRowGesture {
                                        row_id, press_pos, press_time: now, phase: MobileRowGesturePhase::Pending,
                                    });
                                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(MOBILE_LONG_PRESS_SECS));
                                }
                                if !mobile && response.drag_started() {
                                    response.dnd_set_drag_payload(crate::ui::page_transfer::PageDragPayload {
                                        pages: if is_row_selected {
                                            rows.iter().filter(|row| selected_rows.contains(&row.page.id))
                                                .map(|row| row.page.id).collect()
                                        } else {
                                            vec![row_id]
                                        },
                                    });
                                }
                                if response.clicked() && !long_press_consumed && !menu_was_open_at_start && !is_ctrl && !is_shift {
                                    if touch_selecting {
                                        if !selected_rows.remove(&row_id) {
                                            selected_rows.insert(row_id);
                                            anchor_row = Some(row_id);
                                        }
                                    } else {
                                        intents.push(Intent::Open(row_id, None));
                                    }
                                }
                            });
                        }
                    });
                    if !busy && data.sort_key == "manual" {
                        table_reorder_target(ui, data, row_id, row_rect, palette, intents);
                    }
                    if let Some(focused) = ui.memory(|memory| memory.focused())
                        && (Some(focused) != focused_before
                            || ui.ctx().read_response(focused).is_some_and(|response| {
                                response.layer_id == ui.layer_id()
                                    && row_rect.contains(response.rect.center())
                            }))
                    {
                        ui.ctx().data_mut(|state| {
                            state.insert_temp(
                                egui::Id::new(("database-table-focused-row", data.page_id)),
                                (focused, row_id),
                            );
                        });
                    }
                    paint_table_row_extension(
                        ui,
                        data_right..table_right,
                        row_rect.top()..row_rect.bottom(),
                        palette,
                    );
                }
                if mobile
                    && let Some(g) = gesture
                    && g.phase == MobileRowGesturePhase::Reordering
                    && primary_down_top
                    && let Some(pos) = pointer_pos_top
                {
                    if pos.y < rows_area.top() + 28.0 {
                        ui.scroll_with_delta_animation(
                            egui::vec2(0.0, 8.0),
                            egui::style::ScrollAnimation::none(),
                        );
                        ui.ctx().request_repaint();
                    } else if pos.y > rows_area.bottom() - 28.0 {
                        ui.scroll_with_delta_animation(
                            egui::vec2(0.0, -8.0),
                            egui::style::ScrollAnimation::none(),
                        );
                        ui.ctx().request_repaint();
                    }
                }
            });

            if mobile && let Some(g) = gesture {
                if primary_released_top || !primary_down_top {
                    match g.phase {
                        MobileRowGesturePhase::Pending => {}
                        MobileRowGesturePhase::LongPressed => {
                            row_menu = Some(MobileRowMenu {
                                row_id: g.row_id,
                                anchor: pointer_pos_top.unwrap_or(g.press_pos),
                                opened_pass: pass_nr,
                            });
                            ui.ctx().request_repaint();
                        }
                        MobileRowGesturePhase::Reordering => {
                            if data.sort_key == "manual"
                                && let Some((target, after, _)) = mobile_reorder_target(
                                    &row_hit_areas,
                                    pointer_pos_top.unwrap_or(g.press_pos),
                                )
                                && target != g.row_id
                            {
                                intents.push(Intent::Action(Action::ReorderDatabaseRecords {
                                    database: data.page_id,
                                    records: vec![g.row_id],
                                    target,
                                    after,
                                }));
                            }
                        }
                    }
                    gesture = None;
                } else if g.phase == MobileRowGesturePhase::Reordering
                    && let Some(pos) = pointer_pos_top
                {
                    let clamped_x_left = rows_area.left().max(ui.clip_rect().left());
                    let clamped_x_right = rows_area.right().min(ui.clip_rect().right());
                    let painter = ui.ctx().layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::new(("mobile-table-reorder-overlay", data.page_id)),
                    ));
                    if let Some((_, _, line_y)) = mobile_reorder_target(&row_hit_areas, pos) {
                        let y = line_y.clamp(rows_area.top(), rows_area.bottom());
                        painter.line_segment(
                            [egui::pos2(clamped_x_left, y), egui::pos2(clamped_x_right, y)],
                            egui::Stroke::new(2.5_f32, palette.accent),
                        );
                    }
                    if let Some(dragged_row) = rows.iter().find(|r| r.page.id == g.row_id) {
                        let icon = if dragged_row.page.icon.is_empty() {
                            "📄"
                        } else {
                            &dragged_row.page.icon
                        };
                        let icon = crate::ui::page_icon_text(icon);
                        let label = if dragged_row.page.title.is_empty() {
                            EMPTY_RECORD_NAME
                        } else {
                            dragged_row.page.title.as_str()
                        };
                        let galley = ui.fonts(|f| {
                            f.layout_no_wrap(
                                format!("{icon}  {label}"),
                                FontId::proportional(13.5),
                                palette.text,
                            )
                        });
                        let pill_size = galley.size() + egui::vec2(20.0, 12.0);
                        let pill_pos = egui::pos2(
                            (pos.x + 12.0).min(
                                (ui.ctx().screen_rect().right() - pill_size.x - 8.0).max(8.0),
                            ),
                            (pos.y - pill_size.y - 8.0)
                                .max(ui.ctx().screen_rect().top() + 8.0),
                        );
                        let pill_rect = egui::Rect::from_min_size(pill_pos, pill_size);
                        painter.rect_filled(pill_rect, 8.0, palette.sidebar);
                        painter.rect_stroke(
                            pill_rect,
                            8.0,
                            egui::Stroke::new(1.2_f32, palette.accent),
                            egui::StrokeKind::Inside,
                        );
                        painter.galley(
                            pill_rect.min + egui::vec2(10.0, 6.0),
                            galley,
                            palette.text,
                        );
                    }
                    ui.ctx().request_repaint();
                }
            }

            if primary_pressed_top {
                scrollbar_pressed = ui
                    .ctx()
                    .read_response(rows_scroll.id.with(1_usize))
                    .is_some_and(|response| response.is_pointer_button_down_on());
            }

            let empty_top = (rows_scroll.inner_rect.top() + rows.len() as f32 * row_h
                - rows_scroll.state.offset.y)
                .max(rows_scroll.inner_rect.top());
            let empty_bottom = rows_scroll.inner_rect.bottom();
            if empty_top < empty_bottom {
                let stroke = egui::Stroke::new(1.0_f32, table_border_color(palette));
                let mut boundary_x = table_left;
                for width in std::iter::once(0.0)
                    .chain(columns.iter().map(|&(_, width)| width))
                {
                    boundary_x += width;
                    ui.painter().line_segment(
                        [
                            egui::pos2(boundary_x, empty_top),
                            egui::pos2(boundary_x, empty_bottom),
                        ],
                        stroke,
                    );
                }
            }

            // 3. "+ New" Bottom Row
            let new_row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let add_to = if has_name { Some(TableColumn::Name) } else { columns.first().map(|&(column, _)| column) };
                let widths = columns.iter().map(|&(column, width)| (Some(column), width))
                    .chain(columns.is_empty().then_some((None, TABLE_ADD_PROP_WIDTH)));
                for (index, (column, width)) in widths.enumerate() {
                    table_cell(ui, width, row_h, palette, index == 0, false, |ui, hovered| {
                        if column != add_to { return; }
                        let text_color = if hovered {
                            palette.accent
                        } else {
                            palette.muted
                        };
                        let resp = ui.add_sized(
                            [ui.available_width(), row_h],
                            egui::Button::new(
                                RichText::new(if columns.is_empty() { "+" } else { "+ New" })
                                    .font(FontId::proportional(13.0))
                                    .color(text_color),
                            )
                            .frame(false),
                        );
                        let resp = resp.on_hover_text("New record");
                        if resp.clicked() && !busy {
                            intents
                                .push(Intent::Action(Action::CreateDatabaseRecord(data.page_id)));
                        }

                    });
                }
            });

            paint_table_row_extension(
                ui,
                data_right..table_right,
                new_row.response.rect.top()..new_row.response.rect.bottom(),
                palette,
            );

            if !mobile
                && primary_clicked
                && !is_ctrl
                && !is_shift
                && !marquee_active
                && let Some(pos) = pointer_pos
                && rows_area.contains(pos)
                && pos.y > rows_start_cursor.y + (rows.len() as f32 * row_h)
            {
                selected_rows.clear();
                anchor_row = None;
            }

            if primary_released {
                marquee_anchor = None;
                marquee_active = false;
                marquee_base.clear();
            }

            if !mobile && !selected_rows.is_empty() {
                let count = selected_rows.len();
                ui.add_space(SELECTION_ACTIONS_GAP);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{count} record{} selected",
                            if count == 1 { "" } else { "s" }
                        ))
                        .strong()
                        .color(palette.accent),
                    );
                    if ui.button("Duplicate").clicked() {
                        for id in &selected_rows {
                            intents.push(Intent::Action(Action::Duplicate(*id)));
                        }
                    }
                    if ui
                        .button(RichText::new("Delete").color(palette.danger))
                        .clicked()
                    {
                        for id in &selected_rows {
                            intents.push(Intent::Action(Action::Trash(*id)));
                        }
                        selected_rows.clear();
                        anchor_row = None;
                    }
                    if ui.button("Clear selection").clicked() {
                        selected_rows.clear();
                        anchor_row = None;
                    }
                });
            }

            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(("database-table-row-hit-areas", data.page_id)),
                    row_hit_areas,
                );
                d.insert_temp(marquee_anchor_id, marquee_anchor);
                d.insert_temp(marquee_active_id, marquee_active);
                d.insert_temp(marquee_base_id, marquee_base);
                d.insert_temp(selection_id, selected_rows.clone());
                d.insert_temp(anchor_id, anchor_row);
            });

            // 4. Table Calculation / Footer
            let mut calc_settings_changed = false;
            let footer = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                for (index, &(column, width)) in columns.iter().enumerate() {
                    if column_placeholder == Some(column) {
                        table_footer_cell(ui, width, footer_h, palette, index == 0, |_| {});
                        continue;
                    }
                    match column {
                        TableColumn::Name => table_footer_cell(ui, width, footer_h, palette, index == 0, |ui| {
                    ui.label(
                        RichText::new(format!("Count {}", rows.len()))
                            .font(FontId::proportional(11.0))
                            .color(palette.muted),
                    );

                        }),
                        TableColumn::Property(id) if properties[&id].kind == "number" => {
                        calc_settings_changed |= table_number_footer_cell(
                            ui,
                            &mut settings,
                            (data.page_id, id),
                            &rows,
                            drafts.values,
                            width,
                            footer_h,
                            palette,
                        );

                        }
                        _ => table_footer_cell(ui, width, footer_h, palette, index == 0, |_| {}),
                    }
                }
                if columns.is_empty() {
                    table_footer_cell(ui, TABLE_ADD_PROP_WIDTH, footer_h, palette, true, |_| {});
                }
            });

            paint_table_row_extension(
                ui,
                data_right..table_right,
                footer.response.rect.top()..footer.response.rect.bottom(),
                palette,
            );

            let resize_bottom = if mobile {
                header.bottom()
            } else {
                ui.cursor().min.y.max(table_top + header_h)
            };
            let resize_range = table_top..resize_bottom;
            let height_changed = !full_page
                && !mobile
                && show_vertical_resize_handle(
                    ui,
                    data.page_id,
                    &mut settings.table_height,
                    data_columns_width,
                    active_rows_h,
                    row_h,
                    palette,
                );
            let mut settings_changed = order_changed || header_changed || calc_settings_changed || height_changed;
            let mut boundary_x = table_left;
            for &(column, width) in &columns {
                boundary_x += width;
                let (new_width, pressed) = handle_column_resize(
                    ui, (data.page_id, column),
                    ColumnResize { x: boundary_x, vertical_range: resize_range.clone(), width, minimum_width: column_minimum_width(column) },
                    palette,
                    |ui| match column {
                        TableColumn::Name => auto_fit_name_column(ui, &rows),
                        TableColumn::Created => auto_fit_created_column(ui, &rows),
                        TableColumn::Property(id) => auto_fit_property_column(ui, properties[&id], &rows),
                    },
                );
                resize_pressed |= pressed;
                if let Some(width) = new_width {
                    save_column_width(&mut settings, column, width);
                    settings_changed = true;
                }
            }

            if column_scroll_delta != 0.0 {
                ui.scroll_with_delta_animation(
                    egui::vec2(column_scroll_delta, 0.0),
                    egui::style::ScrollAnimation::none(),
                );
                ui.ctx().request_repaint();
            }
            settings_changed.then_some(settings)
        });
    if primary_pressed_top
        && !resize_pressed
        && !scrollbar_pressed
        && !menu_was_open_at_start
        && scroll.content_size.x > scroll.inner_rect.width()
        && ui.rect_contains_pointer(scroll.inner_rect)
        && !ui
            .ctx()
            .read_response(scroll.id.with(0_usize))
            .is_some_and(|response| response.is_pointer_button_down_on())
        && !crate::ui::menus::pointer_in_menu(ui.ctx())
        && let Some(origin) = pointer_pos_top
    {
        ui.ctx().data_mut(|d| d.insert_temp(pan_press_id, origin));
    }

    if mobile {
        if let Some(menu) = row_menu {
            if let Some(target_row) = data.rows.iter().find(|r| r.page.id == menu.row_id) {
                let screen = ui.ctx().screen_rect();
                let menu_pos = egui::pos2(
                    menu.anchor.x.clamp(
                        screen.left() + 8.0,
                        (screen.right() - 196.0).max(screen.left() + 8.0),
                    ),
                    menu.anchor.y.clamp(
                        screen.top() + 56.0,
                        (screen.bottom() - 150.0).max(screen.top() + 56.0),
                    ),
                );
                let area_resp =
                    egui::Area::new(egui::Id::new(("mobile-table-row-menu-area", data.page_id)))
                        .order(egui::Order::Foreground)
                        .fixed_pos(menu_pos)
                        .show(ui.ctx(), |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| {
                                ui.set_min_width(176.0);
                                let display_title = if target_row.page.title.is_empty() {
                                    EMPTY_RECORD_NAME
                                } else {
                                    target_row.page.title.as_str()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(display_title).small().color(palette.muted),
                                    )
                                    .truncate(),
                                );
                                ui.separator();
                                if ui
                                    .add_sized([170.0, 40.0], egui::Button::new("✎  Rename"))
                                    .clicked()
                                {
                                    if has_name {
                                        ui.ctx().data_mut(|d| {
                                            d.insert_temp(rename_record_key, Some(menu.row_id));
                                            d.insert_temp(focus_record_key, menu.row_id);
                                        });
                                    } else {
                                        intents.push(Intent::Open(menu.row_id, None));
                                    }
                                    row_menu = None;
                                }
                                if ui
                                    .add_sized(
                                        [170.0, 40.0],
                                        egui::Button::new(
                                            RichText::new("🗑  Delete").color(palette.danger),
                                        ),
                                    )
                                    .clicked()
                                {
                                    intents.push(Intent::Action(Action::Trash(menu.row_id)));
                                    row_menu = None;
                                }
                            });
                        });
                let outside_tap = menu.opened_pass != pass_nr
                    && primary_pressed_top
                    && pointer_pos_top.is_some_and(|p| !area_resp.response.rect.contains(p));
                let escape_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if outside_tap || escape_pressed {
                    row_menu = None;
                }
            } else {
                row_menu = None;
            }
        }
        let next_active = gesture.is_some_and(|g| {
            matches!(
                g.phase,
                MobileRowGesturePhase::LongPressed | MobileRowGesturePhase::Reordering
            )
        });
        update_global_mobile_table_drag(
            ui.ctx(),
            data.page_id,
            pass_nr,
            next_active || column_drag_active,
        );
        ui.ctx().data_mut(|d| {
            if let Some(g) = gesture {
                d.insert_temp(gesture_id, g);
            } else {
                d.remove::<MobileRowGesture>(gesture_id);
            }
            if let Some(m) = row_menu {
                d.insert_temp(menu_id, m);
            } else {
                d.remove::<MobileRowMenu>(menu_id);
            }
        });

        let mut selected_rows: std::collections::HashSet<crate::domain::model::PageId> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new(("database-selected-rows", data.page_id))))
            .unwrap_or_default();
        if !selected_rows.is_empty() {
            let count = selected_rows.len();
            ui.add_space(SELECTION_ACTIONS_GAP);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                ui.label(
                    RichText::new(format!("{count} selected"))
                        .strong()
                        .color(palette.accent),
                );
                if ui
                    .add(egui::Button::new("Duplicate").min_size(egui::vec2(0.0, 38.0)))
                    .clicked()
                {
                    for id in &selected_rows {
                        intents.push(Intent::Action(Action::Duplicate(*id)));
                    }
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Delete").color(palette.danger))
                            .min_size(egui::vec2(0.0, 38.0)),
                    )
                    .clicked()
                {
                    for id in &selected_rows {
                        intents.push(Intent::Action(Action::Trash(*id)));
                    }
                    selected_rows.clear();
                }
                if ui
                    .add(egui::Button::new("Clear").min_size(egui::vec2(0.0, 38.0)))
                    .clicked()
                {
                    selected_rows.clear();
                }
            });
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(("database-selected-rows", data.page_id)),
                    selected_rows,
                );
            });
        }
    }

    if let Some(settings) = scroll.inner {
        data.view_settings = settings.clone();
        intents.push(Intent::Action(Action::SetDatabaseViewSettings {
            page: data.page_id,
            settings,
        }));
    }
    navigation.finish(ui, intents);
}

struct HeaderColumns<'a> {
    columns: &'a [(TableColumn, f32)],
    properties: &'a std::collections::HashMap<i64, &'a DatabaseProperty>,
    press_id: egui::Id,
    gesture: Option<ColumnGesture>,
    placeholder: Option<TableColumn>,
    mobile: bool,
}

fn column_minimum_width(column: TableColumn) -> f32 {
    match column {
        TableColumn::Name => TABLE_NAME_MIN_WIDTH,
        TableColumn::Created => TABLE_CREATED_MIN_WIDTH,
        TableColumn::Property(_) => TABLE_PROPERTY_MIN_WIDTH,
    }
}

fn save_column_width(settings: &mut DatabaseViewSettings, column: TableColumn, width: f32) {
    match column {
        TableColumn::Name => settings.table_name_width = Some(width),
        TableColumn::Created => settings.table_created_width = Some(width),
        TableColumn::Property(id) => {
            settings.table_column_widths.insert(id, width);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_table_header(
    ui: &mut Ui,
    data: &DatabaseData,
    columns: HeaderColumns<'_>,
    header_h: f32,
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
    settings: &mut DatabaseViewSettings,
) -> egui::InnerResponse<bool> {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let mut changed = false;
        for (index, &(column, width)) in columns.columns.iter().enumerate() {
            let hold = columns
                .gesture
                .map_or(ColumnHold::Idle, |gesture| gesture.hold_for(column));
            let (_, new_width) = table_cell_with_content_id(
                ui,
                width,
                header_h,
                palette,
                index == 0,
                hold == ColumnHold::Consumed,
                Some(egui::Id::new(("column-header", column))),
                |ui, hovered| {
                    if columns.placeholder == Some(column) {
                        return None;
                    }
                    let interaction = if columns.mobile {
                        PropertyHeaderInteraction::Mobile {
                            press_id: columns.press_id,
                            hold,
                        }
                    } else {
                        PropertyHeaderInteraction::Desktop {
                            hovered,
                            press_id: columns.press_id,
                            hold,
                        }
                    };
                    let style = PropertyEditorStyle {
                        width,
                        busy,
                        palette,
                    };
                    if let TableColumn::Property(id) = column {
                        show_property_header(
                            ui,
                            data,
                            columns.properties[&id],
                            style,
                            interaction,
                            intents,
                            drafts,
                        )
                    } else {
                        show_sort_header(ui, data, column, header_h, style, interaction, intents)
                    }
                },
            );
            if let Some(width) = new_width {
                save_column_width(settings, column, width);
                changed = true;
            }
        }
        show_add_property_header(ui, data, header_h, palette, intents);
        changed
    })
}

#[allow(clippy::too_many_arguments)]
fn preview_column_drop(
    ui: &Ui,
    data: &DatabaseData,
    properties: &std::collections::HashMap<i64, &DatabaseProperty>,
    columns: &mut [(TableColumn, f32)],
    settings: &mut DatabaseViewSettings,
    start: egui::Pos2,
    header_height: f32,
    gesture: Option<ColumnGesture>,
    palette: Palette,
    intents: &mut Vec<Intent>,
) -> (Option<TableColumn>, f32, bool) {
    let Some(ColumnGesture::Drag {
        column,
        position,
        released,
    }) = gesture
    else {
        return (None, 0.0, false);
    };
    let Some(source) = columns
        .iter()
        .position(|&(candidate, _)| candidate == column)
    else {
        return (None, 0.0, false);
    };
    let clip = ui.clip_rect().intersect(ui.ctx().screen_rect());
    let drop_area = egui::Rect::from_min_max(
        egui::pos2(clip.left(), start.y - 16.0),
        egui::pos2(clip.right(), start.y + header_height + 30.0),
    )
    .intersect(clip);
    if !drop_area.contains(position) || ui.ctx().layer_id_at(position) != Some(ui.layer_id()) {
        return (None, 0.0, false);
    }

    let mut right = start.x;
    let mut slot = 0;
    for &(_, width) in columns.iter() {
        slot += usize::from(right + width * 0.5 < position.x);
        right += width;
    }
    const EDGE: f32 = 28.0;
    let scroll_delta = if released {
        0.0
    } else if start.x < clip.left() && position.x < clip.left() + EDGE {
        (clip.left() + EDGE - position.x) * 0.45
    } else if right > clip.right() && position.x > clip.right() - EDGE {
        (clip.right() - EDGE - position.x) * 0.45
    } else {
        0.0
    };

    let destination = slot - usize::from(slot > source);
    let settings_changed = released
        && destination != source
        && reorder_table_column(
            data,
            column,
            columns[destination].0,
            destination > source,
            settings,
            intents,
        );

    let (column, width) = columns[source];
    if destination < source {
        columns[destination..=source].rotate_right(1);
    } else {
        columns[source..=destination].rotate_left(1);
    }
    if released {
        return (None, 0.0, settings_changed);
    }
    let ghost = egui::Rect::from_center_size(
        egui::pos2(position.x, start.y + header_height * 0.5),
        egui::vec2(width.min(clip.width()), header_height - 4.0),
    )
    .translate(egui::vec2(0.0, -8.0));
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            ui.id().with("dragged-column"),
        ))
        .with_clip_rect(clip);
    painter.rect_filled(ghost, 5.0, palette.background);
    painter.rect_stroke(
        ghost,
        5.0,
        egui::Stroke::new(1.0_f32, palette.accent),
        egui::StrokeKind::Inside,
    );
    painter.with_clip_rect(ghost.shrink(4.0)).text(
        ghost.center(),
        egui::Align2::CENTER_CENTER,
        match column {
            TableColumn::Name => "Name",
            TableColumn::Created => "Created",
            TableColumn::Property(id) => &properties[&id].name,
        },
        FontId::proportional(12.5),
        palette.text,
    );
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    (Some(column), scroll_delta, false)
}

fn show_sort_header(
    ui: &mut Ui,
    data: &DatabaseData,
    column: TableColumn,
    header_h: f32,
    style: PropertyEditorStyle,
    interaction: PropertyHeaderInteraction,
    intents: &mut Vec<Intent>,
) -> Option<f32> {
    let PropertyEditorStyle {
        width,
        busy,
        palette,
    } = style;
    let (key, label) = match column {
        TableColumn::Name => ("title", "Aa  Name"),
        TableColumn::Created => ("created_at", "🕒  Created"),
        TableColumn::Property(_) => return None,
    };
    let (arrow, color) = if data.sort_key == key {
        (if data.sort_descending { " ▼" } else { " ▲" }, palette.text)
    } else {
        ("", palette.muted)
    };
    let response = ui.add_sized(
        [ui.available_width(), header_h],
        egui::Button::new(
            RichText::new(format!("{label}{arrow}"))
                .font(FontId::proportional(12.5))
                .color(color)
                .strong(),
        )
        .frame(false),
    );
    let (press_id, hold, mobile) = match interaction {
        PropertyHeaderInteraction::Mobile { press_id, hold } => (press_id, hold, true),
        PropertyHeaderInteraction::Desktop { press_id, hold, .. } => (press_id, hold, false),
    };
    track_column_press(&response, press_id, column, busy, mobile);
    if hold == ColumnHold::Idle && response.clicked() {
        toggle_sort(data, key, intents);
    }

    let hide = |ui: &mut Ui, intents: &mut Vec<Intent>| {
        if ui.add_enabled(!busy, egui::Button::new("Hide")).clicked() {
            let mut settings = data.view_settings.clone();
            match column {
                TableColumn::Name => settings.table_show_name = false,
                TableColumn::Created => settings.table_show_created_at = false,
                TableColumn::Property(_) => return,
            }
            intents.push(Intent::Action(Action::SetDatabaseViewSettings {
                page: data.page_id,
                settings,
            }));
            ui.close_menu();
        }
    };
    if mobile {
        let popup_id = response.id.with("column-panel");
        if hold == ColumnHold::OpenPanel || response.secondary_clicked() {
            ui.memory_mut(|memory| memory.open_popup(popup_id));
        }
        crate::ui::menus::popup_below_widget(ui, popup_id, &response, |ui| {
            ui.set_width((ui.ctx().screen_rect().width() - 48.0).clamp(200.0, 260.0));
            let new_width = show_column_width(ui, width, column_minimum_width(column), busy);
            show_column_sort(ui, data, key, intents);
            hide(ui, intents);
            new_width
        })
        .and_then(|response| response.inner)
    } else {
        response
            .on_hover_text("Drag to move · Right click: column options")
            .persistent_context_menu(|ui| {
                show_column_sort(ui, data, key, intents);
                hide(ui, intents);
            });
        None
    }
}

fn show_add_property_header(
    ui: &mut Ui,
    data: &DatabaseData,
    header_h: f32,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    // Hover-only "+ Property" cell on the right of the header on desktop; always visible on mobile.
    let (add_rect, add_resp) = ui.allocate_exact_size(
        egui::vec2(TABLE_ADD_PROP_WIDTH, header_h),
        egui::Sense::hover(),
    );
    let popup_open_id = ui.id().with(("add-prop-popup-open", data.page_id));
    let was_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(popup_open_id))
        .unwrap_or(false);
    let show_add = mobile
        || add_resp.hovered()
        || was_open
        || ui.rect_contains_pointer(add_rect.expand2(egui::vec2(18.0, 12.0)));
    let stroke = egui::Stroke::new(1.0_f32, table_border_color(palette));
    ui.painter()
        .line_segment([add_rect.left_top(), add_rect.left_bottom()], stroke);
    if show_add {
        let fill = if add_resp.hovered() {
            palette.hover
        } else {
            palette.background
        };
        ui.painter().rect_filled(add_rect, 0.0, fill);
        ui.painter()
            .line_segment([add_rect.left_top(), add_rect.right_top()], stroke);
        ui.painter()
            .line_segment([add_rect.left_bottom(), add_rect.right_bottom()], stroke);
        ui.painter()
            .line_segment([add_rect.right_top(), add_rect.right_bottom()], stroke);

        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(add_rect).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        let menu_resp = child_ui.persistent_menu_button(
            RichText::new("+").size(16.0).color(palette.muted).strong(),
            |ui| {
                ui.ctx().data_mut(|d| d.insert_temp(popup_open_id, true));
                add_property_menu(ui, data, intents);
            },
        );
        if menu_resp.inner.is_none() {
            ui.ctx().data_mut(|d| d.insert_temp(popup_open_id, false));
        }
    } else {
        ui.ctx().data_mut(|d| d.insert_temp(popup_open_id, false));
    }
}

fn table_reorder_target(
    ui: &Ui,
    data: &DatabaseData,
    target: crate::domain::model::PageId,
    rect: egui::Rect,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let response = ui.interact(
        rect.intersect(ui.clip_rect()),
        ui.id().with(("table-row-reorder", target)),
        egui::Sense::hover(),
    );
    let Some(payload) = response.dnd_hover_payload::<crate::ui::page_transfer::PageDragPayload>()
    else {
        return;
    };
    if payload.pages.contains(&target)
        || !payload
            .pages
            .iter()
            .all(|id| data.rows.iter().any(|row| row.page.id == *id))
    {
        return;
    }
    let after = ui.input(|input| {
        input
            .pointer
            .interact_pos()
            .is_some_and(|position| position.y >= rect.center().y)
    });
    let y = if after { rect.bottom() } else { rect.top() };
    ui.painter().line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        egui::Stroke::new(2.0_f32, palette.accent),
    );
    if let Some(payload) =
        response.dnd_release_payload::<crate::ui::page_transfer::PageDragPayload>()
    {
        intents.push(Intent::Action(Action::ReorderDatabaseRecords {
            database: data.page_id,
            records: payload.pages.clone(),
            target,
            after,
        }));
    }
}

fn paint_table_row_extension(
    ui: &Ui,
    horizontal: std::ops::Range<f32>,
    vertical: std::ops::Range<f32>,
    palette: Palette,
) {
    if horizontal.is_empty() {
        return;
    }
    let stroke = egui::Stroke::new(1.0_f32, table_border_color(palette));
    for y in [vertical.start, vertical.end] {
        ui.painter().line_segment(
            [
                egui::pos2(horizontal.start, y),
                egui::pos2(horizontal.end, y),
            ],
            stroke,
        );
    }
}

fn table_cell<R>(
    ui: &mut Ui,
    width: f32,
    height: f32,
    palette: Palette,
    is_first_column: bool,
    is_selected: bool,
    add_contents: impl FnOnce(&mut Ui, bool) -> R,
) -> (egui::Rect, R) {
    table_cell_with_content_id(
        ui,
        width,
        height,
        palette,
        is_first_column,
        is_selected,
        None,
        add_contents,
    )
}

#[allow(clippy::too_many_arguments)]
fn table_cell_with_content_id<R>(
    ui: &mut Ui,
    width: f32,
    height: f32,
    palette: Palette,
    is_first_column: bool,
    is_selected: bool,
    content_id: Option<egui::Id>,
    add_contents: impl FnOnce(&mut Ui, bool) -> R,
) -> (egui::Rect, R) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let hovered = response.hovered() || ui.rect_contains_pointer(rect);
    let fill = if is_selected {
        palette.accent_soft
    } else if hovered {
        palette.hover
    } else {
        palette.background
    };
    ui.painter().rect_filled(rect, 0.0, fill);

    let stroke = egui::Stroke::new(1.0_f32, table_border_color(palette));
    ui.painter()
        .line_segment([rect.left_top(), rect.right_top()], stroke);
    ui.painter()
        .line_segment([rect.left_bottom(), rect.right_bottom()], stroke);
    ui.painter()
        .line_segment([rect.left_top(), rect.left_bottom()], stroke);
    ui.painter()
        .line_segment([rect.right_top(), rect.right_bottom()], stroke);

    if is_selected && is_first_column {
        ui.painter().line_segment(
            [rect.left_top(), rect.left_bottom()],
            egui::Stroke::new(3.0_f32, palette.accent),
        );
    }

    let content_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 8.0, rect.top()),
        egui::pos2(rect.right() - 4.0, rect.bottom()),
    );
    let builder = egui::UiBuilder::new()
        .max_rect(content_rect)
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    // Header popups keep their identity when resizing or scrolling moves the cell.
    let builder = if let Some(id) = content_id {
        builder.id_salt(id)
    } else {
        builder.id_salt(("table-cell-content", rect.min.x as i32))
    };
    let mut child_ui = ui.new_child(builder);
    child_ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    let inner = add_contents(&mut child_ui, hovered);
    (rect, inner)
}
