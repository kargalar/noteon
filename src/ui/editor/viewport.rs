use super::{DatabaseContext, Editor, block, header::Canvas};
use crate::domain::model::{
    BlockId, BlockKind, BulkBlockStyleOp, DropPlacement, InlineFontFamily, PageId,
};
use crate::domain::virtual_layout::VirtualLayout;
use crate::ui::menus::PersistentMenuUi;
use crate::ui::{Intent, palette::Palette};
use crate::worker::{Action, MediaSource};
use eframe::egui::{
    self, Color32, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};

struct RowDrawContext<'a, 'database> {
    viewport: Rect,
    canvas: Canvas,
    palette: Palette,
    generation: u64,
    databases: &'a mut DatabaseContext<'database>,
    intents: &'a mut Vec<Intent>,
    embedded_db_rects: &'a mut Vec<Rect>,
    mobile_block_interaction: Option<MobileBlockInteraction>,
}

const DOCUMENT_SCROLL: &str = "document";
const BLOCK_HOLD_SECS: f64 = 0.35;
const BLOCK_DRAG_SLOP: f32 = 10.0;
const BLOCK_DROP_GAP: f32 = 28.0;
const DOCUMENT_TAIL: f32 = 36.0;

#[derive(Clone, Copy)]
struct BlockDropTarget {
    row: usize,
    column: usize,
    position: usize,
    placement: DropPlacement,
}

#[derive(Clone, Copy)]
pub(super) struct MobileBlockPress {
    block: BlockId,
    origin: Pos2,
    started_at: f64,
    dragging: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MobileBlockInteraction {
    Holding(BlockId),
    Dragging(BlockId),
    OpenMenu(BlockId),
}

impl Editor {
    pub(super) fn show_blocks(
        &mut self,
        ui: &mut Ui,
        canvas: Canvas,
        palette: Palette,
        context: &mut DatabaseContext<'_>,
    ) -> Vec<Intent> {
        let Some((page_id, generation, outline_len)) = self
            .document
            .as_ref()
            .map(|document| (document.page.id, self.generation, document.outline.len()))
        else {
            return Vec::new();
        };
        let mobile = crate::ui::mobile::is_mobile(ui.ctx());
        self.prepare_layout(canvas.document_width, mobile);
        self.measure_changed_blocks(ui, canvas.document_width, context, mobile);
        if !mobile {
            let scroll_id = ui.make_persistent_id(egui::Id::new((DOCUMENT_SCROLL, page_id)));
            crate::ui::selection::suppress_marquee_for_scrollbar(ui, scroll_id, 1);
        }
        let middle_scroll = (!mobile)
            .then(|| middle_button_scroll(ui, page_id, canvas, palette))
            .flatten();
        let block_dragging =
            egui::DragAndDrop::has_payload_of_type::<(PageId, Vec<BlockId>)>(ui.ctx());
        let scroll = self
            .scroll_area(page_id, mobile, outline_len, true)
            .animated(middle_scroll.is_none() && !block_dragging);
        let mut intents = Vec::new();
        let mut embedded_db_rects = Vec::new();
        self.rendered_blocks = 0;
        let output = scroll.show_viewport(ui, |ui, viewport| {
            self.draw_rows(
                ui,
                &mut RowDrawContext {
                    viewport,
                    canvas,
                    palette,
                    generation,
                    databases: context,
                    intents: &mut intents,
                    embedded_db_rects: &mut embedded_db_rects,
                    mobile_block_interaction: None,
                },
            );
            self.apply_vertical_navigation(ui, page_id, canvas.widget_scope);
            if let Some(delta) = middle_scroll {
                ui.scroll_with_delta_animation(
                    vec2(0.0, delta),
                    egui::style::ScrollAnimation::none(),
                );
            }
        });
        self.scroll_offset = output.state.offset.y;
        handle_editor_undo_redo(ui, &mut intents);
        intents
    }

    pub(super) fn show_mobile_document(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        widget_scope: Option<u64>,
        context: &mut DatabaseContext<'_>,
    ) -> Vec<Intent> {
        let Some((page_id, generation, outline_len, full_width)) =
            self.document.as_ref().map(|document| {
                (
                    document.page.id,
                    self.generation,
                    document.outline.len(),
                    document.page.full_width,
                )
            })
        else {
            return Vec::new();
        };
        let outer_rect = ui.max_rect().intersect(ui.clip_rect());
        let inset = if full_width { 0.0 } else { 16.0 };
        let document_width = (ui.available_width() - inset).max(160.0);
        self.prepare_layout(document_width, true);
        self.measure_changed_blocks(ui, document_width, context, true);
        let scroll_area_id = ui
            .make_persistent_id(egui::Id::new((DOCUMENT_SCROLL, page_id)))
            .with("area");
        let swipe_id = egui::Id::new(("mobile-editor-swipe", page_id, widget_scope));
        let tracking_swipe = ui.input(|input| input.pointer.primary_down())
            && ui
                .ctx()
                .data(|data| data.get_temp::<Pos2>(swipe_id).is_some());
        let block_interaction = self.update_mobile_block_press(ui, page_id, widget_scope);
        let drag_to_scroll = block_interaction.is_none()
            && !crate::ui::database::is_mobile_table_drag_active(ui.ctx())
            && !crate::ui::page_properties::is_mobile_sheet_open(ui.ctx());
        let dragging_block = matches!(block_interaction, Some(MobileBlockInteraction::Dragging(_)));
        let scroll = self
            .scroll_area(page_id, true, outline_len, drag_to_scroll)
            .animated(!dragging_block && !tracking_swipe);
        let mut intents = Vec::new();
        self.rendered_blocks = 0;
        let output = scroll.show_viewport(ui, |ui, viewport| {
            let content_top = ui.cursor().min.y;
            let canvas = {
                let document = self
                    .document
                    .as_mut()
                    .expect("document checked before scroll");
                let record_properties = context
                    .record_database_id
                    .and_then(|database_id| context.databases.get(&database_id))
                    .map(|database| (database, page_id));
                let find_q = if self.find.open {
                    Some(self.find.query.as_str())
                } else {
                    None
                };
                let find_title_range = self.find.active_title_range();
                let (mut canvas, header_intents) = super::header::show(
                    ui,
                    document,
                    &mut self.title_focus,
                    super::header::HeaderOptions {
                        palette,
                        widget_scope,
                        highlight: super::find::FindHighlight {
                            query: find_q,
                            active_match: find_title_range,
                        },
                    },
                    super::header::RecordPropertiesContext {
                        record: record_properties,
                        property_drafts: context.property_drafts,
                        title_drafts: context.title_drafts,
                        value_drafts: context.value_drafts,
                    },
                );
                canvas.page_rect = outer_rect;
                intents.extend(header_intents);
                canvas
            };
            let header_height = (ui.cursor().min.y - content_top).max(0.0);
            self.last_header_height = header_height;
            if (self.last_width - canvas.document_width).abs() > 1.0 {
                self.prepare_layout(canvas.document_width, true);
            }
            let blocks_viewport = viewport.translate(vec2(0.0, -header_height));
            let mut embedded_db_rects = Vec::new();
            self.draw_rows(
                ui,
                &mut RowDrawContext {
                    viewport: blocks_viewport,
                    canvas,
                    palette,
                    generation,
                    databases: context,
                    intents: &mut intents,
                    embedded_db_rects: &mut embedded_db_rects,
                    mobile_block_interaction: block_interaction,
                },
            );
            self.apply_vertical_navigation(ui, page_id, widget_scope);
            if block_interaction.is_none() {
                route_mobile_vertical_swipe(
                    ui,
                    outer_rect,
                    scroll_area_id,
                    swipe_id,
                    &embedded_db_rects,
                );
            } else {
                ui.ctx().data_mut(|data| data.remove::<Pos2>(swipe_id));
                if dragging_block {
                    scroll_near_drag_edge(ui, outer_rect);
                }
            }
        });
        self.scroll_offset = output.state.offset.y;
        handle_editor_undo_redo(ui, &mut intents);
        intents
    }

    fn apply_vertical_navigation(&mut self, ui: &Ui, page: PageId, widget_scope: Option<u64>) {
        let navigation_id = egui::Id::new(("block-vertical-navigation", page, widget_scope));
        let navigation = ui
            .ctx()
            .data_mut(|data| data.remove_temp::<(usize, i8)>(navigation_id));
        let Some((position, direction)) = navigation else {
            return;
        };
        let Some(document) = self.document.as_ref() else {
            return;
        };
        let target = if direction > 0 {
            position
                .checked_add(1)
                .filter(|next| *next < document.outline.len())
        } else {
            position.checked_sub(1)
        };
        let Some(target) = target else {
            return;
        };
        self.focus_position = Some(target);
        self.focus_at_end = false;
        self.focus_cursor = Some(if direction > 0 {
            0
        } else {
            document.outline[target].chars
        });
        self.jump_to = Some(target);
    }

    fn update_mobile_block_press(
        &mut self,
        ui: &Ui,
        page: PageId,
        widget_scope: Option<u64>,
    ) -> Option<MobileBlockInteraction> {
        let press = self.mobile_block_press.take()?;
        let drag_id = block::block_widget_id("row", press.block, widget_scope);
        let (position, down, released, cancelled, elapsed) = ui.input(|input| {
            let pointer = &input.pointer;
            (
                pointer.interact_pos(),
                pointer.primary_down(),
                pointer.button_released(egui::PointerButton::Primary),
                pointer.primary_pressed()
                    || input.key_pressed(Key::Escape)
                    || input.multi_touch().is_some()
                    || input.events.iter().any(|event| {
                        matches!(
                            event,
                            egui::Event::Touch {
                                phase: egui::TouchPhase::Cancel,
                                ..
                            }
                        )
                    }),
                input.time - press.started_at,
            )
        });
        let drag_cancelled = press.dragging
            && !egui::DragAndDrop::has_payload_of_type::<(PageId, Vec<BlockId>)>(ui.ctx());
        if cancelled || drag_cancelled || position.is_none() || (!down && !released) {
            if press.dragging {
                egui::DragAndDrop::clear_payload(ui.ctx());
                if ui.ctx().is_being_dragged(drag_id) {
                    ui.ctx().stop_dragging();
                }
            }
            return None;
        }
        if press.dragging {
            if down {
                self.mobile_block_press = Some(press);
            }
            return Some(MobileBlockInteraction::Dragging(press.block));
        }

        let moved = position.is_some_and(|pos| pos.distance(press.origin) > BLOCK_DRAG_SLOP);
        if elapsed < BLOCK_HOLD_SECS {
            if down && !moved {
                self.mobile_block_press = Some(press);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        BLOCK_HOLD_SECS - elapsed,
                    ));
            }
            return None;
        }
        if moved || released {
            if let Some(focus) = ui.memory(|mem| mem.focused()) {
                ui.memory_mut(|mem| mem.surrender_focus(focus));
            }
        }
        if moved {
            egui::DragAndDrop::set_payload(ui.ctx(), (page, vec![press.block]));
            if down {
                ui.ctx().set_dragged_id(drag_id);
                self.mobile_block_press = Some(MobileBlockPress {
                    dragging: true,
                    ..press
                });
            }
            Some(MobileBlockInteraction::Dragging(press.block))
        } else if released {
            Some(MobileBlockInteraction::OpenMenu(press.block))
        } else {
            self.mobile_block_press = Some(press);
            Some(MobileBlockInteraction::Holding(press.block))
        }
    }

    fn prepare_layout(&mut self, document_width: f32, mobile: bool) {
        let Some(document) = &self.document else {
            return;
        };
        if (self.last_width - document_width).abs() > 1.0 || self.last_mobile != mobile {
            self.visual_rows.clear();
            self.position_to_row = vec![0; document.outline.len()];
            let mut row_heights = Vec::new();
            let mut position = 0;
            while position < document.outline.len() {
                let stub = &document.outline[position];
                let mut row = vec![position];
                if !mobile && let Some(group) = stub.column_group {
                    while let Some(next) = document.outline.get(position + row.len()) {
                        if next.column_group != Some(group) {
                            break;
                        }
                        row.push(position + row.len());
                    }
                }
                let row_index = row_heights.len();
                self.visual_rows.push(row.clone());
                self.position_to_row[position] = row_index;
                let widths = row_column_widths(&row, &document.outline, document_width);
                let columns = row_columns(&row, &document.outline);
                let height = columns
                    .iter()
                    .enumerate()
                    .map(|(column, positions)| {
                        positions
                            .iter()
                            .map(|position| {
                                self.position_to_row[*position] = row_index;
                                estimate_height(&document.outline[*position], widths[column])
                            })
                            .sum::<f32>()
                    })
                    .fold(0.0, f32::max);
                row_heights.push(height);
                position += row.len();
            }
            self.layout = VirtualLayout::new(row_heights);
            self.last_width = document_width;
            self.last_mobile = mobile;
            self.cache
                .needs_measure
                .extend(self.cache.blocks.keys().copied());
        }
    }

    fn measure_changed_blocks(
        &mut self,
        ui: &Ui,
        document_width: f32,
        databases: &DatabaseContext<'_>,
        mobile: bool,
    ) {
        // Measure once per load/edit/resize, never walk all resident text each frame.
        // Database and media geometry can change independently as async loads finish.
        self.cache
            .needs_measure
            .extend(self.cache.blocks.iter().filter_map(|(position, block)| {
                (block.kind == BlockKind::Database
                    || (mobile && matches!(block.kind, BlockKind::Image | BlockKind::Video)))
                .then_some(*position)
            }));
        let header_offset = if mobile { self.last_header_height } else { 0.0 };
        let block_scroll = (self.scroll_offset - header_offset).max(0.0);
        let anchor = self.layout.row_at(block_scroll);
        let within_row = block_scroll - self.layout.top(anchor);
        let rows: std::collections::HashSet<_> = self
            .cache
            .needs_measure
            .drain()
            .filter_map(|position| self.position_to_row.get(position).copied())
            .collect();
        let mut measured = false;
        if let Some(document) = &self.document {
            for row_index in rows {
                let row = &self.visual_rows[row_index];
                let widths = row_column_widths(row, &document.outline, document_width);
                let columns = row_columns(row, &document.outline);
                let height = columns
                    .iter()
                    .enumerate()
                    .map(|(column, positions)| {
                        positions
                            .iter()
                            .map(|position| {
                                block_height(
                                    ui,
                                    *position,
                                    widths[column],
                                    &document.outline,
                                    &self.cache,
                                    databases,
                                )
                            })
                            .sum::<f32>()
                    })
                    .fold(0.0, f32::max);
                if (self.layout.height(row_index) - height).abs() > 1.0 {
                    self.layout.set(row_index, height);
                    measured = true;
                }
            }
        }
        if measured && !self.layout.is_empty() && (!mobile || self.scroll_offset >= header_offset) {
            self.scroll_offset = header_offset + self.layout.top(anchor) + within_row;
            self.reset_scroll = true;
        }
    }

    fn scroll_area(
        &mut self,
        page_id: PageId,
        mobile: bool,
        outline_len: usize,
        drag_to_scroll: bool,
    ) -> egui::ScrollArea {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt((DOCUMENT_SCROLL, page_id))
            .drag_to_scroll(mobile && drag_to_scroll)
            .auto_shrink([false, false]);
        if let Some(position) = self.jump_to {
            if outline_len == 0 || position >= outline_len {
                if position == 0 {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                self.jump_to = None;
            } else if mobile && position == 0 {
                scroll = scroll.vertical_scroll_offset(0.0);
                self.jump_to = None;
            } else {
                let row = self
                    .position_to_row
                    .get(position)
                    .copied()
                    .unwrap_or(position);
                let header_offset = if mobile { self.last_header_height } else { 0.0 };
                scroll = scroll.vertical_scroll_offset(header_offset + self.layout.top(row));
                if self.cache.blocks.contains_key(&position)
                    && (!mobile || self.last_header_height > 0.0)
                {
                    self.jump_to = None;
                }
            }
        } else if self.reset_scroll {
            scroll = scroll.vertical_scroll_offset(self.scroll_offset);
            self.reset_scroll = false;
        }
        scroll
    }

    fn block_drop_target(
        &self,
        ui: &Ui,
        databases: &DatabaseContext<'_>,
        origin: Pos2,
        width: f32,
        pointer: Pos2,
        mobile: bool,
    ) -> Option<BlockDropTarget> {
        let document = self.document.as_ref()?;
        if self.layout.is_empty() || !(origin.x..=origin.x + width).contains(&pointer.x) {
            return None;
        }
        let row = self.layout.row_at((pointer.y - origin.y).max(0.0));
        let row_top = origin.y + self.layout.top(row);
        let row_positions = &self.visual_rows[row];
        let columns = row_columns(row_positions, &document.outline);
        let widths = row_column_widths(row_positions, &document.outline, width);
        let mut left = origin.x;
        for (column, (positions, width)) in columns.iter().zip(widths).enumerate() {
            let right = left + width;
            if (left..=right).contains(&pointer.x) {
                let mut top = row_top;
                for (index, &position) in positions.iter().enumerate() {
                    let height = block_height(
                        ui,
                        position,
                        width,
                        &document.outline,
                        &self.cache,
                        databases,
                    );
                    let bottom = top + height;
                    if pointer.y <= bottom || index + 1 == positions.len() {
                        let after = pointer.y >= top + height * 0.5;
                        let side_zone = width * 0.22;
                        let placement = if !mobile
                            && (top..=bottom).contains(&pointer.y)
                            && pointer.x <= left + side_zone
                        {
                            DropPlacement::Left
                        } else if !mobile
                            && (top..=bottom).contains(&pointer.y)
                            && pointer.x >= right - side_zone
                        {
                            DropPlacement::Right
                        } else if document.outline[position].column_group.is_some()
                            && !ui.input(|input| input.modifiers.shift)
                        {
                            if after {
                                DropPlacement::AfterInColumn
                            } else {
                                DropPlacement::BeforeInColumn
                            }
                        } else if after {
                            DropPlacement::After
                        } else {
                            DropPlacement::Before
                        };
                        return Some(BlockDropTarget {
                            row,
                            column,
                            position,
                            placement,
                        });
                    }
                    top = bottom;
                }
            }
            left = right + COLUMN_GAP;
        }
        None
    }

    fn draw_rows(&mut self, ui: &mut Ui, context: &mut RowDrawContext<'_, '_>) {
        let viewport = context.viewport;
        let canvas = context.canvas;
        let palette = context.palette;
        let generation = context.generation;
        let databases = &mut *context.databases;
        let intents = &mut *context.intents;
        let Canvas {
            page_rect,
            width,
            document_width,
            inset,
            widget_scope,
        } = canvas;
        let Some(document) = &self.document else {
            return;
        };
        let page_id = document.page.id;
        let mut touched = Vec::new();
        let origin = ui.cursor().min + vec2(inset, 0.0);
        let mobile = crate::ui::mobile::is_mobile(ui.ctx());
        ui.set_min_width(width - 14.0);
        let visible_content = page_rect.intersect(ui.clip_rect());
        // Use the document geometry for hit testing so an open gap cannot move its own target.
        let mut block_drop = None;
        if let Some(payload) = egui::DragAndDrop::payload::<(PageId, Vec<BlockId>)>(ui.ctx())
            && payload.0 == page_id
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && visible_content.contains(pointer)
            && ui.is_enabled()
            && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
        {
            if !mobile {
                scroll_near_drag_edge(ui, visible_content);
            }
            if let Some(target) =
                self.block_drop_target(ui, databases, origin, document_width, pointer, mobile)
                && !payload.1.contains(&document.outline[target.position].id)
            {
                if ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary)) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    intents.push(Intent::Action(Action::ArrangeBlocks {
                        page: page_id,
                        sources: payload.1.clone(),
                        target: document.outline[target.position].id,
                        placement: target.placement,
                    }));
                } else {
                    block_drop = Some(target);
                }
            }
        }
        let mut vertical_gap = 0.0;
        let start = if self.layout.is_empty() {
            0
        } else {
            self.layout.row_at((viewport.min.y - 70.0).max(0.0))
        };
        let end = if self.layout.is_empty() {
            0
        } else {
            (self.layout.row_at(viewport.max.y + 90.0) + 1).min(self.layout.len())
        };
        let bulk_selection_active =
            !self.selected_blocks.is_empty() || self.marquee_active || self.touch_selecting;
        let new_block_press = if mobile
            && ui.is_enabled()
            && !bulk_selection_active
            && !ui.memory(|memory| memory.any_popup_open())
            && !crate::ui::menus::pointer_in_menu(ui.ctx())
        {
            ui.input(|input| {
                input
                    .pointer
                    .interact_pos()
                    .filter(|_| input.pointer.primary_pressed() && input.pointer.primary_down())
                    .map(|pos| (pos, input.time))
            })
        } else {
            None
        };
        let ordered_selected_blocks: Vec<BlockId> = if self.selected_blocks.is_empty() {
            Vec::new()
        } else {
            document
                .outline
                .iter()
                .map(|stub| stub.id)
                .filter(|id| self.selected_blocks.contains(id))
                .collect()
        };
        let page_media: Vec<super::media::MediaGalleryItem> = self
            .cache
            .blocks
            .values()
            .filter_map(|block| {
                if !matches!(block.kind, BlockKind::Image | BlockKind::Video) {
                    return None;
                }
                let path = std::path::Path::new(&block.content);
                path.is_file().then(|| super::media::MediaGalleryItem {
                    path: path.to_path_buf(),
                    is_video: block.kind == BlockKind::Video,
                })
            })
            .collect();
        let mut visible_handles = Vec::new();
        let mut visible_blocks = Vec::new();
        let append_id = ui.id().with(("append-block", page_id, widget_scope));
        let mut append_areas = Vec::new();
        for row_index in start..end {
            let row = self.visual_rows[row_index].clone();
            let row_drop = block_drop.filter(|target| target.row == row_index);
            let top = self.layout.top(row_index) + vertical_gap;
            let rect = Rect::from_min_size(
                origin + vec2(0.0, top),
                vec2(document_width, self.layout.height(row_index)),
            );
            let columns = row_columns(&row, &document.outline);
            let mut ratios: Vec<_> = columns
                .iter()
                .map(|positions| {
                    document.outline[positions[0]]
                        .column_width
                        .max(MIN_COLUMN_RATIO)
                })
                .collect();
            if !mobile && let Some(group) = document.outline[row[0]].column_group {
                for boundary in 0..columns.len().saturating_sub(1) {
                    if let Some((left, right)) = self.column_resize_preview.get(&(group, boundary))
                    {
                        ratios[boundary] = *left;
                        ratios[boundary + 1] = *right;
                    }
                }
            }
            let side_drop = row_drop.filter(|target| {
                matches!(target.placement, DropPlacement::Left | DropPlacement::Right)
            });
            let side_gap = if side_drop.is_some() {
                (document_width * 0.14).min(96.0)
            } else {
                0.0
            };
            let widths = widths_for_ratios(&ratios, document_width - side_gap);
            let mut content_top = rect.top();
            if row_drop.is_some_and(|target| target.placement == DropPlacement::Before) {
                paint_block_drop_gap(ui, rect.min, vec2(document_width, BLOCK_DROP_GAP), palette);
                content_top += BLOCK_DROP_GAP;
                vertical_gap += BLOCK_DROP_GAP;
            }
            let mut rendered_height: f32 = 0.0;
            let mut base_height: f32 = 0.0;
            let mut x = rect.left();
            let first_column_tail = append_areas.len();
            for (column, positions) in columns.iter().enumerate() {
                let block_width = widths[column];
                let mut column_height = 0.0;
                let column_drop = row_drop.filter(|target| target.column == column);
                let mut in_column_gap = 0.0;
                if side_drop.is_some_and(|target| {
                    target.column + usize::from(target.placement == DropPlacement::Right) == column
                }) {
                    paint_block_drop_gap(
                        ui,
                        pos2(x, content_top),
                        vec2(side_gap, rect.height()),
                        palette,
                    );
                    x += side_gap;
                }
                for position in positions.iter().copied() {
                    let target_placement = column_drop
                        .filter(|target| target.position == position)
                        .map(|target| target.placement);
                    if target_placement == Some(DropPlacement::BeforeInColumn) {
                        paint_block_drop_gap(
                            ui,
                            pos2(x, content_top + column_height),
                            vec2(block_width, BLOCK_DROP_GAP),
                            palette,
                        );
                        column_height += BLOCK_DROP_GAP;
                        in_column_gap = BLOCK_DROP_GAP;
                    }
                    let height = block_height(
                        ui,
                        position,
                        block_width,
                        &document.outline,
                        &self.cache,
                        databases,
                    );
                    let block_rect = Rect::from_min_size(
                        pos2(x, content_top + column_height),
                        vec2(block_width, height),
                    );
                    let mut rendered_block_height = height;
                    let block_id = document.outline[position].id;
                    let is_selected = self.selected_blocks.contains(&block_id);
                    visible_handles.push((
                        block_id,
                        Rect::from_min_size(
                            block_rect.min,
                            vec2(
                                if mobile {
                                    block::HANDLE_WIDTH
                                } else {
                                    block::HANDLE_WIDTH - 3.0
                                },
                                if mobile { 36.0 } else { 27.0 },
                            ),
                        ),
                    ));
                    visible_blocks.push((block_id, block_rect, position));
                    let is_mobile_drag_source = matches!(
                        context.mobile_block_interaction,
                        Some(MobileBlockInteraction::Holding(id) | MobileBlockInteraction::Dragging(id))
                            if id == block_id
                    );
                    if is_selected || is_mobile_drag_source {
                        let highlight_rect = block_rect.shrink2(vec2(1.0, 1.0));
                        ui.painter().rect_stroke(
                            highlight_rect,
                            6.0,
                            Stroke::new(
                                3.0_f32,
                                Color32::from_rgba_unmultiplied(
                                    palette.accent.r(),
                                    palette.accent.g(),
                                    palette.accent.b(),
                                    55,
                                ),
                            ),
                            egui::StrokeKind::Middle,
                        );
                        ui.painter().rect_stroke(
                            highlight_rect,
                            6.0,
                            Stroke::new(
                                1.5_f32,
                                Color32::from_rgba_unmultiplied(
                                    palette.accent.r(),
                                    palette.accent.g(),
                                    palette.accent.b(),
                                    210,
                                ),
                            ),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if let Some(block) = self.cache.blocks.get_mut(&position) {
                        if let Some((pos, started_at)) = new_block_press
                            && ui.rect_contains_pointer(block_rect)
                            && (block.kind != BlockKind::Database
                                || pos.x < block_rect.left() + block::HANDLE_WIDTH)
                        {
                            self.mobile_block_press = Some(MobileBlockPress {
                                block: block_id,
                                origin: pos,
                                started_at,
                                dragging: false,
                            });
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_secs_f64(
                                    BLOCK_HOLD_SECS,
                                ));
                        }
                        self.rendered_blocks += 1;
                        let focus = self.focus_position == Some(position);
                        let focus_cursor = self
                            .focus_cursor
                            .or_else(|| self.focus_at_end.then(|| block.content.chars().count()));
                        let page_link_icon = if block.kind == BlockKind::Text
                            && block.content.trim_start().starts_with('↗')
                        {
                            let target = block
                                .content
                                .trim_start()
                                .trim_start_matches("↗ ")
                                .trim_start_matches('↗')
                                .trim();
                            databases.find_page_icon(target, Some(block.page_id))
                        } else {
                            None
                        };
                        let find_active = self.find.active_range_for_block(block.id);
                        let find_q = if self.find.open {
                            Some(self.find.query.as_str())
                        } else {
                            None
                        };
                        let linked_page = databases.sidebar.and_then(|sidebar| {
                            (block.kind == BlockKind::PageLink)
                                .then(|| block.content.parse::<PageId>().ok())
                                .flatten()
                                .and_then(|id| sidebar.page(id))
                        });
                        let open_block_menu = context.mobile_block_interaction
                            == Some(MobileBlockInteraction::OpenMenu(block_id));
                        if block::show(
                            ui,
                            block_rect,
                            block,
                            focus,
                            focus_cursor,
                            is_selected,
                            bulk_selection_active,
                            &ordered_selected_blocks,
                            palette,
                            widget_scope,
                            intents,
                            page_link_icon,
                            linked_page,
                            find_q,
                            find_active,
                            &page_media,
                            open_block_menu,
                        ) {
                            self.cache.needs_measure.insert(position);
                        }
                        if block.kind == BlockKind::Database
                            && let Ok(database_id) = block.content.parse::<PageId>()
                        {
                            databases.visible.insert(database_id);
                            if let Some(database) = databases.databases.get_mut(&database_id) {
                                let database_width = block_rect.width() - block::HANDLE_WIDTH;
                                let desired_h =
                                    crate::ui::database::desired_embedded_height_for_width(
                                        ui,
                                        database,
                                        database_width,
                                    );
                                let database_rect = Rect::from_min_max(
                                    block_rect.min + vec2(block::HANDLE_WIDTH, 0.0),
                                    pos2(block_rect.max.x, block_rect.min.y + desired_h),
                                );
                                context.embedded_db_rects.push(database_rect);
                                let response = ui.scope_builder(
                                    egui::UiBuilder::new().max_rect(database_rect),
                                    |ui| {
                                        ui.push_id(("embedded-database", block.id), |ui| {
                                            egui::Frame::NONE.show(ui, |ui| {
                                                ui.set_min_width(ui.available_width());
                                                ui.set_min_height((desired_h - 16.0).max(120.0));
                                                crate::ui::database::show_embedded(
                                                    ui,
                                                    database,
                                                    palette,
                                                    intents,
                                                    &mut crate::ui::database::Drafts {
                                                        properties: databases.property_drafts,
                                                        titles: databases.title_drafts,
                                                        values: databases.value_drafts,
                                                    },
                                                );
                                            });
                                        });
                                    },
                                );
                                rendered_block_height = rendered_block_height
                                    .max(response.response.rect.bottom() - block_rect.top());
                            } else {
                                if !databases.loading.contains(&database_id) {
                                    intents.push(Intent::LoadDatabase(database_id));
                                }
                                ui.scope_builder(
                                    egui::UiBuilder::new().max_rect(Rect::from_min_max(
                                        block_rect.min + vec2(block::HANDLE_WIDTH, 0.0),
                                        block_rect.max,
                                    )),
                                    |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.add_space(100.0);
                                            ui.spinner();
                                            ui.label("Loading database…");
                                        });
                                    },
                                );
                            }
                        }
                        if focus {
                            self.focus_position = None;
                            self.focus_at_end = false;
                            self.focus_cursor = None;
                        }
                        if ui.memory(|m| {
                            m.has_focus(block::block_widget_id("block", block_id, widget_scope))
                        }) {
                            self.last_focused_block = Some((block_id, position));
                        }
                        touched.push(position);
                    } else {
                        if let Some(load_start) = self.cache.request(position) {
                            intents.push(Intent::LoadBlocks {
                                page: page_id,
                                generation,
                                start: load_start,
                            });
                        }
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                block_rect.min + vec2(35.0, 12.0),
                                vec2(block_width * 0.55, 9.0),
                            ),
                            4.0,
                            palette.hover,
                        );
                    }
                    column_height += rendered_block_height;
                    if target_placement == Some(DropPlacement::AfterInColumn) {
                        paint_block_drop_gap(
                            ui,
                            pos2(x, content_top + column_height),
                            vec2(block_width, BLOCK_DROP_GAP),
                            palette,
                        );
                        column_height += BLOCK_DROP_GAP;
                        in_column_gap = BLOCK_DROP_GAP;
                    }
                }
                rendered_height = rendered_height.max(column_height);
                base_height = base_height.max(column_height - in_column_gap);
                if columns.len() > 1 {
                    append_areas.push((
                        append_id.with((row_index, column)),
                        Rect::from_min_size(
                            pos2(x, content_top + column_height),
                            vec2(block_width, 0.0),
                        ),
                    ));
                }
                x += block_width;
                let position = positions[0];
                if !mobile && column + 1 < columns.len() {
                    let separator =
                        Rect::from_min_size(pos2(x, content_top), vec2(COLUMN_GAP, rect.height()));
                    let response = ui
                        .interact(
                            separator,
                            ui.id().with(("column-resize", row_index, column)),
                            Sense::drag(),
                        )
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            separator.center(),
                            vec2(2.0, separator.height().min(42.0)),
                        ),
                        1.0,
                        if response.dragged() || response.hovered() {
                            palette.accent
                        } else {
                            palette.border
                        },
                    );
                    if response.dragged() || response.drag_stopped() {
                        let total = widths.iter().sum::<f32>().max(1.0);
                        let delta = response.drag_delta().x / total * ratios.iter().sum::<f32>();
                        let pair_total = ratios[column] + ratios[column + 1];
                        let minimum_column = MIN_COLUMN_RATIO.min(pair_total * 0.5);
                        let left = (ratios[column] + delta)
                            .clamp(minimum_column, pair_total - minimum_column);
                        let right = pair_total - left;
                        if let Some(group) = document.outline[position].column_group {
                            self.column_resize_preview
                                .insert((group, column), (left, right));
                            if response.drag_stopped() {
                                intents.push(Intent::Action(Action::ResizeColumns {
                                    page: page_id,
                                    group,
                                    boundary: column,
                                    left_width: left,
                                    right_width: right,
                                }));
                            }
                        }
                    }
                    x += COLUMN_GAP;
                }
            }
            if side_drop.is_some_and(|target| {
                target.placement == DropPlacement::Right && target.column + 1 == columns.len()
            }) {
                paint_block_drop_gap(
                    ui,
                    pos2(x, content_top),
                    vec2(side_gap, rendered_height),
                    palette,
                );
            }
            for (_, tail) in &mut append_areas[first_column_tail..] {
                tail.max.y = content_top + rendered_height;
            }
            vertical_gap += rendered_height - base_height;
            if row_drop.is_some_and(|target| target.placement == DropPlacement::After) {
                paint_block_drop_gap(
                    ui,
                    pos2(rect.left(), content_top + rendered_height),
                    vec2(document_width, BLOCK_DROP_GAP),
                    palette,
                );
                vertical_gap += BLOCK_DROP_GAP;
            }
            if side_drop.is_none() {
                self.layout.set(row_index, base_height);
            } else {
                vertical_gap += rendered_height - rect.height();
            }
        }
        let block_bottom = origin.y + self.layout.total() + vertical_gap;
        // set_min_height measures from the current cursor, which has already advanced past rows.
        ui.expand_to_include_rect(Rect::from_min_size(
            pos2(origin.x, block_bottom + DOCUMENT_TAIL),
            egui::Vec2::ZERO,
        ));
        let document_right = origin.x + document_width;
        let (content_left, content_right) = if document.page.full_width {
            append_areas.extend([
                (
                    append_id.with("left"),
                    Rect::from_min_max(
                        pos2(visible_content.left(), origin.y),
                        pos2(origin.x, block_bottom),
                    ),
                ),
                (
                    append_id.with("right"),
                    Rect::from_min_max(
                        pos2(document_right, origin.y),
                        pos2(visible_content.right(), block_bottom),
                    ),
                ),
            ]);
            (visible_content.left(), visible_content.right())
        } else {
            (origin.x, document_right)
        };
        append_areas.push((
            append_id,
            Rect::from_min_max(
                pos2(content_left, block_bottom),
                pos2(content_right, visible_content.bottom()),
            ),
        ));

        let append_sense = if mobile {
            Sense::click()
        } else {
            Sense::click_and_drag()
        };
        let mut append_clicked = false;
        for (id, area) in append_areas {
            let area = area.intersect(visible_content);
            if area.is_positive() {
                let response = ui.interact(area, id, append_sense);
                append_clicked |= response.clicked()
                    && response
                        .interact_pointer_pos()
                        .is_some_and(|position| area.contains(position));
                if ui.rect_contains_pointer(area) {
                    response.on_hover_cursor(egui::CursorIcon::Text);
                }
            }
        }
        if append_clicked
            && !self.marquee_active
            && !self.touch_selecting
            && self.selected_blocks.is_empty()
            && ui.input(|input| input.modifiers.is_none())
        {
            intents.push(Intent::Action(Action::AppendEmptyBlock(page_id)));
        }
        let pointer = ui.input(|input| {
            (!input.raw.hovered_files.is_empty() || !input.raw.dropped_files.is_empty())
                .then(|| input.pointer.latest_pos())
                .flatten()
        });
        if let Some(pointer) = pointer
            && page_rect.contains(pointer)
            && ui.is_enabled()
            && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
        {
            let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
            let is_non_media = |path: &std::path::Path| BlockKind::from_media_path(path).is_none();
            let has_non_media = dropped
                .iter()
                .filter_map(|file| file.path.as_deref())
                .any(is_non_media)
                || ui.input(|input| {
                    input
                        .raw
                        .hovered_files
                        .iter()
                        .filter_map(|file| file.path.as_deref())
                        .any(is_non_media)
                });
            let local_y = pointer.y - origin.y;
            let mut position = document.outline.len();
            let mut column_anchor = None;
            let mut line_left = origin.x;
            let mut line_right = origin.x + document_width;
            let mut line_y = origin.y + self.layout.total();
            if local_y < 0.0 || pointer.y < ui.clip_rect().top() {
                position = 0;
                line_y = ui.clip_rect().top();
            } else if local_y < self.layout.total() {
                let row_index = self.layout.row_at(local_y);
                let row = &self.visual_rows[row_index];
                let top = origin.y + self.layout.top(row_index);
                let row_height = self.layout.height(row_index);
                let after = pointer.y > top + row_height * 0.5;
                position = row[0] + usize::from(after) * row.len();
                line_y = top + if after { row_height } else { 0.0 };
                if !has_non_media
                    && document.outline[row[0]].column_group.is_some()
                    && let Some(&(id, rect, index)) = visible_blocks
                        .iter()
                        .filter(|(_, rect, index)| {
                            self.position_to_row[*index] == row_index
                                && (rect.left()..=rect.right()).contains(&pointer.x)
                        })
                        .min_by(|(_, a, _), (_, b, _)| {
                            distance_to_vertical_span(*a, pointer.y)
                                .total_cmp(&distance_to_vertical_span(*b, pointer.y))
                        })
                {
                    let after = pointer.y > rect.center().y;
                    position = index + usize::from(after);
                    column_anchor = Some(id);
                    line_left = rect.left();
                    line_right = rect.right();
                    line_y = if after { rect.bottom() } else { rect.top() };
                }
            }
            let previews = ui.input(|input| {
                input
                    .raw
                    .hovered_files
                    .iter()
                    .filter_map(|file| {
                        let path = file.path.as_deref()?;
                        let kind = BlockKind::from_media_path(path)?;
                        Some(super::media::MediaGalleryItem {
                            path: path.to_path_buf(),
                            is_video: kind == BlockKind::Video,
                        })
                    })
                    .collect::<Vec<_>>()
            });
            if !previews.is_empty() && dropped.is_empty() {
                let line_y = line_y.clamp(ui.clip_rect().top(), ui.clip_rect().bottom());
                ui.painter().line_segment(
                    [pos2(line_left, line_y), pos2(line_right, line_y)],
                    Stroke::new(2.0_f32, palette.accent),
                );
                super::media::paint_drop_previews(ui, pointer, page_rect, palette, &previews);
            }
            for path in dropped.into_iter().filter_map(|file| file.path) {
                if BlockKind::from_media_path(&path).is_some() {
                    intents.push(Intent::Action(Action::ImportMedia {
                        page: page_id,
                        position,
                        column_anchor,
                        source: MediaSource::File(path),
                    }));
                } else {
                    intents.push(Intent::Action(Action::InsertBlock {
                        column_anchor: None,
                        page: page_id,
                        position,
                        kind: crate::domain::model::BlockKind::Text,
                        content: path.to_string_lossy().into_owned(),
                        text_styles: Vec::new(),
                    }));
                }
                position += 1;
            }
        }
        if egui::DragAndDrop::payload::<crate::ui::page_transfer::PageDragPayload>(ui.ctx())
            .is_some()
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && ui.clip_rect().contains(pointer)
            && !visible_blocks.iter().any(|(_, rect, position)| {
                document.outline[*position].kind == BlockKind::Database && rect.contains(pointer)
            })
        {
            let local_y = pointer.y - origin.y;
            let row = self.layout.row_at(local_y.max(0.0));
            let after = !self.layout.is_empty()
                && local_y > self.layout.top(row) + self.layout.height(row) * 0.5;
            let position = self
                .visual_rows
                .get(row)
                .map_or(document.outline.len(), |positions| {
                    positions[0] + if after { positions.len() } else { 0 }
                });
            let line_y = origin.y + self.layout.top(row + usize::from(after));
            let drop_rect = ui.clip_rect();
            let response = ui.interact(drop_rect, ui.id().with("page-block-drop"), Sense::hover());
            if response
                .dnd_hover_payload::<crate::ui::page_transfer::PageDragPayload>()
                .is_some()
            {
                ui.painter().line_segment(
                    [
                        pos2(origin.x, line_y),
                        pos2(origin.x + document_width, line_y),
                    ],
                    Stroke::new(2.0_f32, palette.accent),
                );
                if let Some(payload) =
                    response.dnd_release_payload::<crate::ui::page_transfer::PageDragPayload>()
                {
                    intents.push(Intent::Action(Action::TransferPages {
                        pages: payload.pages.clone(),
                        parent: Some(page_id),
                        position: Some(position),
                        replace_block: None,
                        selected_blocks: Vec::new(),
                        copy: false,
                    }));
                }
            }
        }
        for position in touched {
            self.cache.touch(position);
        }
        self.handle_marquee_and_bulk_selection(
            ui,
            origin,
            document_width,
            page_id,
            generation,
            widget_scope,
            palette,
            databases.sidebar,
            &visible_handles,
            &visible_blocks,
            intents,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_marquee_and_bulk_selection(
        &mut self,
        ui: &mut Ui,
        origin: Pos2,
        document_width: f32,
        page_id: PageId,
        generation: u64,
        widget_scope: Option<u64>,
        palette: Palette,
        sidebar: Option<&crate::ui::sidebar::Sidebar>,
        visible_handles: &[(BlockId, Rect)],
        visible_blocks: &[(BlockId, Rect, usize)],
        intents: &mut Vec<Intent>,
    ) {
        let mobile = crate::ui::mobile::is_mobile(ui.ctx());
        let scrollbar_held = !mobile && crate::ui::selection::marquee_blocked_by_scrollbar(ui);
        let screen_viewport = ui.clip_rect();
        let margin_bounds = Rect::from_min_max(
            pos2(
                screen_viewport.min.x,
                (screen_viewport.min.y - 120.0).max(40.0),
            ),
            screen_viewport.max,
        );
        let bulk_menu_id = egui::Id::new(("bulk-block-menu", page_id, widget_scope));
        let (
            primary_pressed,
            primary_down,
            primary_released,
            secondary_clicked,
            pointer_pos,
            is_ctrl,
            is_shift,
        ) = ui.input(|input| {
            (
                input.pointer.button_pressed(egui::PointerButton::Primary),
                input.pointer.button_down(egui::PointerButton::Primary),
                input.pointer.button_released(egui::PointerButton::Primary),
                input.pointer.button_clicked(egui::PointerButton::Secondary),
                input
                    .pointer
                    .interact_pos()
                    .or_else(|| input.pointer.latest_pos()),
                input.modifiers.command || input.modifiers.ctrl,
                input.modifiers.shift,
            )
        });

        let pointer_inside_bulk_menu = pointer_pos.is_some_and(|pos| {
            let inside_area = ui
                .ctx()
                .memory(|m| m.area_rect(bulk_menu_id))
                .is_some_and(|r| r.expand(6.0).contains(pos));
            let any_popup = ui.ctx().memory(|m| m.any_popup_open())
                || crate::ui::menus::pointer_in_menu(ui.ctx());
            let top_layer = ui.ctx().memory(|m| m.layer_id_at(pos));
            let inside_popup =
                any_popup && top_layer.is_some_and(|l| l.order == egui::Order::Foreground);
            inside_area || (self.bulk_menu_pos.is_some() && inside_popup)
        });
        let pointer_inside_selection_bar = !self.selected_blocks.is_empty()
            && pointer_pos.is_some_and(|pos| {
                ui.ctx()
                    .layer_id_at(pos)
                    .is_some_and(|layer| layer.id == selection_bar_id(page_id, widget_scope))
            });

        if primary_pressed
            && !scrollbar_held
            && let Some(pos) = pointer_pos
            && !pointer_inside_bulk_menu
            && !pointer_inside_selection_bar
            && !crate::ui::menus::pointer_in_menu(ui.ctx())
            && (!self.touch_selecting || screen_viewport.contains(pos))
        {
            self.bulk_menu_pos = None;
            let clicked_handle = visible_handles
                .iter()
                .find(|(_, rect)| rect.contains(pos))
                .map(|(id, _)| *id);
            let clicked_block = visible_blocks
                .iter()
                .find(|(_, rect, _)| rect.contains(pos))
                .map(|(id, _, pos_idx)| (*id, *pos_idx));
            // Database contents manage their own selection; the handle selects the block.
            let selection_target = clicked_handle.or_else(|| {
                clicked_block
                    .filter(|(_, position)| {
                        self.document.as_ref().is_some_and(|document| {
                            document.outline[*position].kind != BlockKind::Database
                        })
                    })
                    .map(|(id, _)| id)
            });
            let starts_marquee = !mobile
                && clicked_handle.is_none()
                && (is_ctrl || !is_shift)
                && (!is_ctrl || clicked_block.is_none())
                && margin_bounds.contains(pos)
                && (pos.x < origin.x + block::HANDLE_WIDTH
                    || pos.x > origin.x + document_width - 4.0
                    || (screen_viewport.contains(pos)
                        && (pos.y < origin.y || pos.y > origin.y + self.layout.total())));

            if self.touch_selecting {
                if let Some(target) = clicked_handle {
                    if !self.selected_blocks.remove(&target) {
                        self.selected_blocks.insert(target);
                    }
                    if let Some(focused) = ui.ctx().memory(|memory| memory.focused()) {
                        ui.ctx()
                            .memory_mut(|memory| memory.surrender_focus(focused));
                    }
                }
            } else if starts_marquee {
                self.marquee_anchor = Some(pos - origin.to_vec2());
                self.marquee_active = false;
                if is_ctrl {
                    // Recompute each drag frame against the selection at the start of the gesture.
                    self.marquee_base_selection
                        .clone_from(&self.selected_blocks);
                } else {
                    self.marquee_base_selection.clear();
                    self.selected_blocks.clear();
                }
            } else if is_ctrl {
                if let Some(target_id) = selection_target {
                    if self.selected_blocks.contains(&target_id) {
                        self.selected_blocks.remove(&target_id);
                    } else {
                        self.selected_blocks.insert(target_id);
                        self.anchor_block = Some(target_id);
                    }
                    if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
                        ui.ctx().memory_mut(|m| m.surrender_focus(focused));
                    }
                }
            } else if is_shift {
                if let Some(target_id) = selection_target {
                    if let Some(document) = &self.document {
                        let anchor_id = self
                            .anchor_block
                            .or_else(|| self.selected_blocks.iter().copied().next())
                            .unwrap_or(target_id);
                        let anchor_pos = document
                            .outline
                            .iter()
                            .position(|stub| stub.id == anchor_id);
                        let target_pos = document
                            .outline
                            .iter()
                            .position(|stub| stub.id == target_id);
                        if let (Some(p1), Some(p2)) = (anchor_pos, target_pos) {
                            let start = p1.min(p2);
                            let end = p1.max(p2);
                            self.selected_blocks.clear();
                            for p in start..=end {
                                let bid = document.outline[p].id;
                                self.selected_blocks.insert(bid);
                                if !self.cache.blocks.contains_key(&p)
                                    && let Some(load_start) = self.cache.request(p)
                                {
                                    intents.push(Intent::LoadBlocks {
                                        page: page_id,
                                        generation,
                                        start: load_start,
                                    });
                                }
                            }
                        } else {
                            self.selected_blocks.clear();
                            self.selected_blocks.insert(target_id);
                            self.anchor_block = Some(target_id);
                        }
                    }
                    if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
                        ui.ctx().memory_mut(|m| m.surrender_focus(focused));
                    }
                }
            } else if !mobile && let Some(handle_id) = clicked_handle {
                if self.selected_blocks.contains(&handle_id) {
                    self.bulk_menu_pos = Some(pos);
                } else {
                    self.selected_blocks.clear();
                    self.selected_blocks.insert(handle_id);
                    self.anchor_block = Some(handle_id);
                    self.bulk_menu_pos = Some(pos);
                }
            } else if mobile || !margin_bounds.contains(pos) || clicked_block.is_none() {
                self.marquee_anchor = None;
                self.marquee_active = false;
                self.selected_blocks.clear();
            }
        }

        if !mobile
            && !scrollbar_held
            && (primary_down || primary_released)
            && let (Some(anchor_rel), Some(pos)) = (self.marquee_anchor, pointer_pos)
        {
            let anchor_screen = origin + anchor_rel.to_vec2();
            if !self.marquee_active && (pos - anchor_screen).length() > 4.0 {
                self.marquee_active = true;
                self.bulk_menu_pos = None;
            }
            if self.marquee_active {
                if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
                    ui.ctx().memory_mut(|m| m.surrender_focus(focused));
                }
                let selection_rect = Rect::from_two_pos(anchor_screen, pos);
                self.update_marquee_selection(
                    origin,
                    document_width,
                    selection_rect,
                    page_id,
                    generation,
                    intents,
                );
                if primary_down {
                    let edge_zone = 32.0;
                    if pos.y < screen_viewport.top() + edge_zone && self.scroll_offset > 0.0 {
                        let speed =
                            ((screen_viewport.top() + edge_zone - pos.y) * 0.45).clamp(2.0, 18.0);
                        ui.scroll_with_delta(vec2(0.0, speed));
                        ui.ctx().request_repaint();
                    } else if pos.y > screen_viewport.bottom() - edge_zone {
                        let speed = ((pos.y - (screen_viewport.bottom() - edge_zone)) * 0.45)
                            .clamp(2.0, 18.0);
                        ui.scroll_with_delta(vec2(0.0, -speed));
                        ui.ctx().request_repaint();
                    }
                    let painter = ui
                        .ctx()
                        .layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new(("marquee-painter", page_id, widget_scope)),
                        ))
                        .with_clip_rect(margin_bounds);
                    painter.rect_filled(
                        selection_rect,
                        3.0,
                        Color32::from_rgba_unmultiplied(
                            palette.accent.r(),
                            palette.accent.g(),
                            palette.accent.b(),
                            28,
                        ),
                    );
                    painter.rect_stroke(
                        selection_rect,
                        3.0,
                        Stroke::new(1.2_f32, palette.accent),
                        egui::StrokeKind::Inside,
                    );
                } else {
                    ui.ctx().request_repaint();
                }
            }
        }

        if primary_released || scrollbar_held {
            self.marquee_anchor = None;
            self.marquee_active = false;
            self.marquee_base_selection.clear();
        }

        if secondary_clicked
            && !pointer_inside_selection_bar
            && !self.selected_blocks.is_empty()
            && let Some(pos) = pointer_pos
            && screen_viewport.contains(pos)
        {
            self.bulk_menu_pos = Some(pos);
        }

        if !self.selected_blocks.is_empty() && !ui.ctx().wants_keyboard_input() {
            let ordered_ids = self.ordered_selected_block_ids();
            let mut clear_selection = false;
            let mut do_delete = false;
            let mut do_duplicate = false;
            let mut do_enter = false;
            let mut do_copy = false;
            let mut do_cut = false;

            ui.input_mut(|input| {
                if input.consume_key(Modifiers::NONE, Key::Escape) {
                    clear_selection = true;
                } else if input.consume_key(Modifiers::NONE, Key::Delete)
                    || input.consume_key(Modifiers::NONE, Key::Backspace)
                {
                    do_delete = true;
                    clear_selection = true;
                } else if input.consume_key(Modifiers::NONE, Key::Enter) {
                    do_enter = true;
                    clear_selection = true;
                } else if input.consume_key(Modifiers::COMMAND, Key::X)
                    || input.consume_key(Modifiers::CTRL, Key::X)
                    || input.events.iter().any(|e| matches!(e, egui::Event::Cut))
                {
                    input.events.retain(|e| !matches!(e, egui::Event::Cut));
                    do_cut = true;
                    clear_selection = true;
                } else if input.consume_key(Modifiers::COMMAND, Key::D)
                    || input.consume_key(Modifiers::CTRL, Key::D)
                {
                    do_duplicate = true;
                } else if input.consume_key(Modifiers::COMMAND, Key::C)
                    || input.consume_key(Modifiers::CTRL, Key::C)
                    || input.events.iter().any(|e| matches!(e, egui::Event::Copy))
                {
                    input.events.retain(|e| !matches!(e, egui::Event::Copy));
                    do_copy = true;
                }
            });

            if do_delete {
                intents.push(Intent::Action(Action::DeleteBlocks {
                    page: page_id,
                    blocks: ordered_ids.clone(),
                }));
            }
            if do_enter
                && let Some(last_id) = ordered_ids.last()
                && let Some(pos) = self
                    .document
                    .as_ref()
                    .and_then(|doc| doc.outline.iter().position(|stub| stub.id == *last_id))
            {
                intents.push(Intent::Action(Action::InsertBlock {
                    column_anchor: self
                        .document
                        .as_ref()
                        .and_then(|doc| doc.outline[pos].column_group.map(|_| *last_id)),
                    page: page_id,
                    position: pos + 1,
                    kind: BlockKind::Text,
                    content: String::new(),
                    text_styles: Vec::new(),
                }));
            }
            if do_cut && !self.copy_selected_blocks(ui.ctx(), sidebar, true) {
                let deletable: Vec<BlockId> = if let Some(sidebar) = sidebar {
                    let mut used = std::collections::HashSet::new();
                    ordered_ids
                        .iter()
                        .copied()
                        .filter(|id| {
                            let Some(block) = self.document.as_ref().and_then(|doc| {
                                doc.outline
                                    .iter()
                                    .position(|stub| stub.id == *id)
                                    .and_then(|pos| self.cache.blocks.get(&pos))
                            }) else {
                                return true;
                            };
                            if block.kind == BlockKind::Text
                                && block.content.trim_start().starts_with('↗')
                                && let Some(child_id) = sidebar.find_direct_child_by_title(
                                    page_id,
                                    &block.content,
                                    &used,
                                )
                            {
                                used.insert(child_id);
                                return false;
                            }
                            true
                        })
                        .collect()
                } else {
                    ordered_ids.clone()
                };
                if !deletable.is_empty() {
                    intents.push(Intent::Action(Action::DeleteBlocks {
                        page: page_id,
                        blocks: deletable,
                    }));
                }
            }
            if do_duplicate {
                intents.push(Intent::Action(Action::DuplicateBlocks {
                    page: page_id,
                    blocks: ordered_ids.clone(),
                }));
            }
            if do_copy {
                self.copy_selected_blocks(ui.ctx(), sidebar, false);
            }
            if clear_selection {
                self.selected_blocks.clear();
                self.bulk_menu_pos = None;
            }
        }

        if self.bulk_menu_pos.is_some() && !self.selected_blocks.is_empty() {
            self.show_bulk_context_menu(ui, bulk_menu_id, page_id, palette, sidebar, intents);
        }
    }

    pub(super) fn show_block_selection_bar(
        &mut self,
        ui: &Ui,
        pane: Rect,
        page: PageId,
        widget_scope: Option<u64>,
        palette: Palette,
    ) {
        let count = self.selected_blocks.len();
        if count == 0 {
            return;
        }

        let mobile = crate::ui::mobile::is_mobile(ui.ctx());
        let button_size = if mobile { 40.0 } else { 28.0 };
        let area = egui::Area::new(selection_bar_id(page, widget_scope))
            .order(ui.layer_id().order)
            .enabled(ui.is_enabled())
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(pane.center_bottom() - vec2(0.0, 14.0))
            .constrain_to(pane)
            .default_size(vec2(168.0, button_size + 10.0))
            .fade_in(false);
        ui.ctx().set_sublayer(ui.layer_id(), area.layer());
        let clear = area
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(palette.sidebar)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .corner_radius(12)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let label = if count == 1 {
                                "1 block selected".to_owned()
                            } else {
                                format!("{count} blocks selected")
                            };
                            ui.label(RichText::new(label).color(palette.text));
                            ui.add(
                                egui::Button::new(
                                    RichText::new("×").size(20.0).color(palette.text),
                                )
                                .min_size(vec2(button_size, button_size))
                                .frame(false),
                            )
                            .on_hover_text("Clear selection")
                            .clicked()
                        })
                        .inner
                    })
                    .inner
            })
            .inner;
        if clear {
            self.selected_blocks.clear();
            self.anchor_block = None;
            self.bulk_menu_pos = None;
            self.touch_selecting = false;
            ui.ctx().request_repaint();
        }
    }

    fn update_marquee_selection(
        &mut self,
        origin: Pos2,
        document_width: f32,
        selection_rect: Rect,
        page_id: PageId,
        generation: u64,
        intents: &mut Vec<Intent>,
    ) {
        let Some(document) = &self.document else {
            return;
        };
        let mut next_selected = self.marquee_base_selection.clone();
        let mut missing_positions = Vec::new();
        for (row_index, row) in self.visual_rows.iter().enumerate() {
            let top = origin.y + self.layout.top(row_index);
            let height = self.layout.height(row_index);
            if top + height < selection_rect.min.y || top > selection_rect.max.y {
                continue;
            }
            let mut ratios: Vec<_> = row
                .iter()
                .map(|position| {
                    document.outline[*position]
                        .column_width
                        .max(MIN_COLUMN_RATIO)
                })
                .collect();
            if let Some(group) = document.outline[row[0]].column_group {
                for boundary in 0..row.len().saturating_sub(1) {
                    if let Some((left, right)) = self.column_resize_preview.get(&(group, boundary))
                    {
                        ratios[boundary] = *left;
                        ratios[boundary + 1] = *right;
                    }
                }
            }
            let widths = widths_for_ratios(&ratios, document_width);
            let mut x = origin.x;
            for (column, position) in row.iter().copied().enumerate() {
                let block_width = widths[column];
                let block_rect = Rect::from_min_size(pos2(x, top), vec2(block_width, height));
                if selection_rect.intersects(block_rect) {
                    let id = document.outline[position].id;
                    if !next_selected.remove(&id) {
                        next_selected.insert(id);
                        if !self.cache.blocks.contains_key(&position) {
                            missing_positions.push(position);
                        }
                    }
                }
                x += block_width + COLUMN_GAP;
            }
        }
        self.selected_blocks = next_selected;
        for position in missing_positions {
            if let Some(load_start) = self.cache.request(position) {
                intents.push(Intent::LoadBlocks {
                    page: page_id,
                    generation,
                    start: load_start,
                });
            }
        }
    }

    fn ordered_selected_block_ids(&self) -> Vec<BlockId> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        document
            .outline
            .iter()
            .filter_map(|stub| self.selected_blocks.contains(&stub.id).then_some(stub.id))
            .collect()
    }

    fn copy_selected_blocks(
        &self,
        context: &egui::Context,
        sidebar: Option<&crate::ui::sidebar::Sidebar>,
        cut: bool,
    ) -> bool {
        let Some(document) = &self.document else {
            return false;
        };
        let mut blocks = Vec::new();
        for (position, stub) in document.outline.iter().enumerate() {
            if self.selected_blocks.contains(&stub.id)
                && let Some(block) = self.cache.blocks.get(&position)
            {
                blocks.push(block.clone());
            }
        }
        if blocks.is_empty() {
            return false;
        }
        if let Some(sidebar) = sidebar {
            let mut used = std::collections::HashSet::new();
            let mut page_ids = Vec::with_capacity(blocks.len());
            let mut titles = Vec::with_capacity(blocks.len());
            let mut all_subpages = true;
            for block in &mut blocks {
                let resolved = if block.kind == BlockKind::PageLink {
                    block
                        .content
                        .parse::<PageId>()
                        .ok()
                        .filter(|id| {
                            !used.contains(id)
                                && sidebar
                                    .page(*id)
                                    .is_some_and(|page| page.trashed_by.is_none())
                        })
                } else if block.kind == BlockKind::Text
                    && block.content.trim_start().starts_with('↗')
                {
                    sidebar.find_direct_child_by_title(document.page.id, &block.content, &used)
                } else {
                    None
                };
                if let Some(child_id) = resolved
                    && let Some(page) = sidebar.page(child_id)
                {
                    used.insert(child_id);
                    page_ids.push(child_id);
                    titles.push(page.display_title().to_string());
                    if block.kind == BlockKind::Text {
                        block.kind = BlockKind::PageLink;
                        block.content = child_id.to_string();
                    }
                } else {
                    all_subpages = false;
                }
            }
            if all_subpages && !page_ids.is_empty() {
                crate::ui::page_transfer::copy_pages(context, page_ids, &titles, cut);
                return true;
            }
        }
        crate::ui::block_clipboard::copy(context, blocks);
        false
    }

    fn show_bulk_context_menu(
        &mut self,
        ui: &mut Ui,
        menu_id: egui::Id,
        page_id: PageId,
        palette: Palette,
        sidebar: Option<&crate::ui::sidebar::Sidebar>,
        intents: &mut Vec<Intent>,
    ) {
        let Some(anchor_pos) = self.bulk_menu_pos else {
            return;
        };
        let ordered_ids = self.ordered_selected_block_ids();
        if ordered_ids.is_empty() {
            self.bulk_menu_pos = None;
            return;
        }
        let count = ordered_ids.len();
        let (has_todo, has_columns, can_group_columns) = self
            .document
            .as_ref()
            .map(|doc| {
                let selected_stubs: Vec<_> = doc
                    .outline
                    .iter()
                    .filter(|stub| self.selected_blocks.contains(&stub.id))
                    .collect();
                let todo = selected_stubs.iter().any(|s| s.kind == BlockKind::Todo);
                let cols = selected_stubs.iter().any(|s| s.column_group.is_some());
                let non_db = selected_stubs
                    .iter()
                    .filter(|s| s.kind != BlockKind::Database)
                    .count();
                (todo, cols, (2..=4).contains(&non_db))
            })
            .unwrap_or((false, false, false));

        let screen = ui.ctx().screen_rect();
        let clamped_pos = pos2(
            anchor_pos
                .x
                .clamp(screen.left() + 8.0, (screen.right() - 250.0).max(8.0)),
            anchor_pos
                .y
                .clamp(screen.top() + 8.0, (screen.bottom() - 320.0).max(8.0)),
        );
        let mut close_menu = false;
        let mut clear_selection = false;

        egui::Area::new(menu_id)
            .order(egui::Order::Foreground)
            .fixed_pos(clamped_pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(220.0);
                    ui.label(
                        RichText::new(if count == 1 {
                            "1 BLOCK SELECTED".to_owned()
                        } else {
                            format!("{count} BLOCKS SELECTED")
                        })
                        .small()
                        .strong()
                        .color(palette.muted),
                    );
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        for (label, tooltip, op) in [
                            ("B", "Bold", BulkBlockStyleOp::ToggleBold),
                            ("I", "Italic", BulkBlockStyleOp::ToggleItalic),
                            ("U", "Underline", BulkBlockStyleOp::ToggleUnderline),
                            ("S", "Strikethrough", BulkBlockStyleOp::ToggleStrikethrough),
                        ] {
                            if ui
                                .button(RichText::new(label).strong())
                                .on_hover_text(tooltip)
                                .clicked()
                            {
                                intents.push(Intent::Action(Action::FormatBlocks {
                                    page: page_id,
                                    blocks: ordered_ids.clone(),
                                    op,
                                }));
                                close_menu = true;
                            }
                        }
                        ui.persistent_menu_button("Font", |ui| {
                            for (label, family) in [
                                ("Default", None),
                                ("Serif", Some(InlineFontFamily::Serif)),
                                ("Monospace", Some(InlineFontFamily::Monospace)),
                            ] {
                                if ui.button(label).clicked() {
                                    intents.push(Intent::Action(Action::FormatBlocks {
                                        page: page_id,
                                        blocks: ordered_ids.clone(),
                                        op: BulkBlockStyleOp::SetFont(family),
                                    }));
                                    close_menu = true;
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.persistent_menu_button(RichText::new("A").strong(), |ui| {
                            ui.label(RichText::new("Text color").small().color(palette.muted));
                            for (name, color) in [
                                ("Default", None),
                                ("Accent", Some(palette.accent.to_array())),
                                ("Gray", Some(palette.muted.to_array())),
                                ("Red", Some(Color32::from_rgb(212, 76, 71).to_array())),
                                ("Orange", Some(Color32::from_rgb(217, 115, 13).to_array())),
                                ("Green", Some(Color32::from_rgb(68, 131, 97).to_array())),
                                ("Blue", Some(Color32::from_rgb(51, 126, 169).to_array())),
                                ("Purple", Some(Color32::from_rgb(144, 101, 176).to_array())),
                            ] {
                                let label = if let Some(rgba) = color {
                                    RichText::new(format!("●  {name}")).color(
                                        Color32::from_rgba_unmultiplied(
                                            rgba[0], rgba[1], rgba[2], rgba[3],
                                        ),
                                    )
                                } else {
                                    RichText::new(format!("○  {name}")).color(palette.text)
                                };
                                if ui.button(label).clicked() {
                                    intents.push(Intent::Action(Action::FormatBlocks {
                                        page: page_id,
                                        blocks: ordered_ids.clone(),
                                        op: BulkBlockStyleOp::SetTextColor(color),
                                    }));
                                    close_menu = true;
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.persistent_menu_button("Highlight", |ui| {
                            ui.label(
                                RichText::new("Background highlight")
                                    .small()
                                    .color(palette.muted),
                            );
                            for (name, color) in [
                                ("None", None),
                                (
                                    "Yellow",
                                    Some(
                                        Color32::from_rgba_unmultiplied(255, 230, 120, 110)
                                            .to_array(),
                                    ),
                                ),
                                (
                                    "Green",
                                    Some(
                                        Color32::from_rgba_unmultiplied(120, 220, 150, 100)
                                            .to_array(),
                                    ),
                                ),
                                (
                                    "Blue",
                                    Some(
                                        Color32::from_rgba_unmultiplied(120, 190, 255, 100)
                                            .to_array(),
                                    ),
                                ),
                                (
                                    "Pink",
                                    Some(
                                        Color32::from_rgba_unmultiplied(245, 145, 185, 100)
                                            .to_array(),
                                    ),
                                ),
                                (
                                    "Purple",
                                    Some(
                                        Color32::from_rgba_unmultiplied(190, 150, 245, 100)
                                            .to_array(),
                                    ),
                                ),
                            ] {
                                if ui.button(name).clicked() {
                                    intents.push(Intent::Action(Action::FormatBlocks {
                                        page: page_id,
                                        blocks: ordered_ids.clone(),
                                        op: BulkBlockStyleOp::SetHighlight(color),
                                    }));
                                    close_menu = true;
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                    if ui.button("✕  Clear text formatting").clicked() {
                        intents.push(Intent::Action(Action::FormatBlocks {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                            op: BulkBlockStyleOp::ClearFormatting,
                        }));
                        close_menu = true;
                    }
                    ui.separator();
                    ui.persistent_menu_button("⇄  Turn into", |ui| {
                        ui.set_min_width(170.0);
                        for kind in BlockKind::ALL {
                            if ui.button(kind.label()).clicked() {
                                intents.push(Intent::Action(Action::SetBlocksKind {
                                    page: page_id,
                                    blocks: ordered_ids.clone(),
                                    kind,
                                }));
                                close_menu = true;
                                ui.close_menu();
                            }
                        }
                    });
                    if has_todo {
                        if ui.button("☑  Mark to-dos as done").clicked() {
                            intents.push(Intent::Action(Action::SetBlocksChecked {
                                page: page_id,
                                blocks: ordered_ids.clone(),
                                checked: true,
                            }));
                            close_menu = true;
                        }
                        if ui.button("☐  Mark to-dos as not done").clicked() {
                            intents.push(Intent::Action(Action::SetBlocksChecked {
                                page: page_id,
                                blocks: ordered_ids.clone(),
                                checked: false,
                            }));
                            close_menu = true;
                        }
                    }
                    if can_group_columns && ui.button("▥  Arrange in columns").clicked() {
                        intents.push(Intent::Action(Action::GroupBlocksInColumns {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                        }));
                        close_menu = true;
                    }
                    if has_columns && ui.button("▤  Separate columns").clicked() {
                        intents.push(Intent::Action(Action::UngroupBlockColumns {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                        }));
                        close_menu = true;
                    }
                    ui.separator();
                    if ui.button("▲  Move up").clicked() {
                        intents.push(Intent::Action(Action::MoveBlocks {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                            direction: -1,
                        }));
                        close_menu = true;
                    }
                    if ui.button("▼  Move down").clicked() {
                        intents.push(Intent::Action(Action::MoveBlocks {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                            direction: 1,
                        }));
                        close_menu = true;
                    }
                    if ui.button("⧉  Duplicate blocks").clicked() {
                        intents.push(Intent::Action(Action::DuplicateBlocks {
                            page: page_id,
                            blocks: ordered_ids.clone(),
                        }));
                        close_menu = true;
                    }
                    if ui.button(crate::ui::text::COPY_BLOCKS).clicked() {
                        self.copy_selected_blocks(ui.ctx(), sidebar, false);
                        close_menu = true;
                    }
                    ui.separator();
                    if ui
                        .button(
                            RichText::new(if count == 1 {
                                "Delete block".to_owned()
                            } else {
                                format!("Delete {count} blocks")
                            })
                            .color(palette.danger),
                        )
                        .clicked()
                    {
                        intents.push(Intent::Action(Action::DeleteBlocks {
                            page: page_id,
                            blocks: ordered_ids,
                        }));
                        close_menu = true;
                        clear_selection = true;
                    }
                });
            });

        if close_menu {
            self.bulk_menu_pos = None;
        }
        if clear_selection {
            self.selected_blocks.clear();
        }
    }
}

const COLUMN_GAP: f32 = 10.0;
const MIN_COLUMN_RATIO: f32 = 0.08;

fn paint_block_drop_gap(ui: &Ui, start: Pos2, size: egui::Vec2, palette: Palette) {
    let rect = Rect::from_min_size(start, size).shrink(3.0);
    if rect.is_positive() {
        ui.painter().rect_filled(rect, 5.0, palette.accent_soft);
        ui.painter().rect_stroke(
            rect,
            5.0,
            Stroke::new(1.0_f32, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
}

fn middle_button_scroll(ui: &Ui, page: PageId, canvas: Canvas, palette: Palette) -> Option<f32> {
    let key = ui.id().with(("middle-scroll", page, canvas.widget_scope));
    let previous = ui.ctx().data_mut(|data| data.remove_temp::<Pos2>(key));
    let (position, toggle, cancel, dt) = ui.input(|input| {
        let pointer = &input.pointer;
        (
            pointer.latest_pos(),
            pointer.button_pressed(egui::PointerButton::Middle),
            pointer.primary_pressed()
                || pointer.secondary_pressed()
                || input.key_pressed(Key::Escape)
                || input.raw_scroll_delta != egui::Vec2::ZERO
                || !input.focused,
            input.stable_dt,
        )
    });
    let position = position.filter(|_| !cancel && ui.is_enabled())?;
    let anchor = if toggle {
        if previous.is_some()
            || !canvas.page_rect.contains(position)
            || ui.ctx().layer_id_at(position) != Some(ui.layer_id())
            || crate::ui::menus::pointer_in_menu(ui.ctx())
        {
            return None;
        }
        position
    } else {
        previous?
    };
    ui.ctx().data_mut(|data| data.insert_temp(key, anchor));
    let delta = position.y - anchor.y;
    let speed = (delta.abs() - 9.0).clamp(0.0, 360.0) * delta.signum() * 5.0;
    if speed != 0.0 {
        ui.ctx().request_repaint();
    }
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(egui::Order::Foreground, key))
        .with_clip_rect(canvas.page_rect);
    let stroke = Stroke::new(1.2_f32, palette.muted);
    painter.circle(anchor, 11.0, palette.background, stroke);
    for direction in [-1.0, 1.0] {
        painter.line(
            vec![
                anchor + vec2(-3.0, direction * 3.0),
                anchor + vec2(0.0, direction * 6.0),
                anchor + vec2(3.0, direction * 3.0),
            ],
            stroke,
        );
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    Some(-speed * dt.min(0.05))
}

fn selection_bar_id(page: PageId, widget_scope: Option<u64>) -> egui::Id {
    egui::Id::new(("block-selection-bar", page, widget_scope))
}

fn handle_editor_undo_redo(ui: &mut Ui, intents: &mut Vec<Intent>) {
    let any_block_changed = intents
        .iter()
        .any(|intent| matches!(intent, Intent::BlockChanged(_) | Intent::Action(_)));
    if !any_block_changed && !ui.ctx().wants_keyboard_input() {
        let redo_pressed = ui.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::COMMAND, Key::Y)
                || i.consume_key(Modifiers::CTRL, Key::Y)
        });
        let undo_pressed = ui.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::Z) || i.consume_key(Modifiers::CTRL, Key::Z)
        });
        if redo_pressed {
            intents.push(Intent::Redo);
        } else if undo_pressed {
            intents.push(Intent::Undo);
        }
    }
}

fn route_mobile_vertical_swipe(
    ui: &mut Ui,
    outer_rect: Rect,
    scroll_area_id: egui::Id,
    swipe_id: egui::Id,
    embedded_db_rects: &[Rect],
) {
    let any_popup = ui.ctx().memory(|m| m.any_popup_open())
        || crate::ui::menus::pointer_in_menu(ui.ctx())
        || super::media::is_fullscreen_open()
        || crate::ui::page_properties::is_mobile_sheet_open(ui.ctx());
    let (primary_pressed, position) = ui.input(|input| {
        let pointer = &input.pointer;
        (
            pointer.primary_pressed(),
            pointer.latest_pos().filter(|_| pointer.primary_down()),
        )
    });
    let dragged = ui.ctx().dragged_id();
    let Some(position) = position.filter(|_| {
        ui.is_enabled()
            && !any_popup
            && dragged != Some(scroll_area_id)
            && !crate::ui::database::is_mobile_table_drag_active(ui.ctx())
    }) else {
        ui.ctx().data_mut(|data| data.remove::<Pos2>(swipe_id));
        return;
    };

    if primary_pressed {
        ui.ctx().data_mut(|data| {
            if outer_rect.contains(position) {
                data.insert_temp(swipe_id, position);
            } else {
                data.remove::<Pos2>(swipe_id);
            }
        });
        return;
    }

    let Some(origin) = ui.ctx().data(|data| data.get_temp::<Pos2>(swipe_id)) else {
        return;
    };
    let distance = position - origin;
    if distance.length() <= 8.0 || distance.y.abs() <= distance.x.abs() * 1.15 {
        return;
    }
    let focused = ui.ctx().memory(|m| m.focused());
    if dragged.is_some()
        && dragged != focused
        && embedded_db_rects.iter().any(|rect| rect.contains(origin))
    {
        return;
    }

    ui.ctx().data_mut(|data| data.remove::<Pos2>(swipe_id));
    if let Some(focused) = focused {
        ui.ctx().memory_mut(|m| m.surrender_focus(focused));
    }
    if ui.ctx().read_response(scroll_area_id).is_some() {
        // The scroll area already ran this frame. Apply the first movement, then hand it the drag.
        ui.scroll_with_delta_animation(vec2(0.0, distance.y), egui::style::ScrollAnimation::none());
        ui.ctx().set_dragged_id(scroll_area_id);
    }
}

fn scroll_near_drag_edge(ui: &mut Ui, viewport: Rect) {
    let Some(position) = ui.input(|input| {
        input
            .pointer
            .latest_pos()
            .filter(|pos| input.pointer.primary_down() && viewport.contains(*pos))
    }) else {
        return;
    };
    let edge = 44.0_f32.min(viewport.height() * 0.25);
    let top = (viewport.top() + edge - position.y).max(0.0);
    let bottom = (position.y - viewport.bottom() + edge).max(0.0);
    if top != bottom {
        ui.scroll_with_delta_animation(
            vec2(0.0, (top - bottom) * 0.2),
            egui::style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }
}

fn distance_to_vertical_span(rect: Rect, y: f32) -> f32 {
    (rect.top() - y).max(y - rect.bottom()).max(0.0)
}

fn row_column_widths(
    row: &[usize],
    outline: &[crate::domain::model::BlockStub],
    document_width: f32,
) -> Vec<f32> {
    let ratios: Vec<_> = row_columns(row, outline)
        .iter()
        .map(|positions| outline[positions[0]].column_width.max(MIN_COLUMN_RATIO))
        .collect();
    widths_for_ratios(&ratios, document_width)
}

fn row_columns(row: &[usize], outline: &[crate::domain::model::BlockStub]) -> Vec<Vec<usize>> {
    let mut columns: Vec<Vec<usize>> = Vec::new();
    for position in row.iter().copied() {
        let column = outline[position].column_index;
        if let Some(positions) = columns.last_mut()
            && outline[positions[0]].column_index == column
        {
            positions.push(position);
        } else {
            columns.push(vec![position]);
        }
    }
    columns
}

fn block_height(
    ui: &Ui,
    position: usize,
    width: f32,
    outline: &[crate::domain::model::BlockStub],
    cache: &super::BlockCache,
    databases: &DatabaseContext<'_>,
) -> f32 {
    if let Some(block) = cache.blocks.get(&position) {
        if block.kind == BlockKind::Database
            && let Ok(database_id) = block.content.parse::<PageId>()
            && let Some(database) = databases.databases.get(&database_id)
        {
            crate::ui::database::desired_embedded_height_for_width(
                ui,
                database,
                width - block::HANDLE_WIDTH,
            )
        } else {
            block::measured_height(ui, block, width)
        }
    } else {
        estimate_height(&outline[position], width)
    }
}

fn widths_for_ratios(ratios: &[f32], document_width: f32) -> Vec<f32> {
    let gaps = COLUMN_GAP * ratios.len().saturating_sub(1) as f32;
    let available = (document_width - gaps).max(48.0);
    let total = ratios
        .iter()
        .map(|ratio| ratio.max(MIN_COLUMN_RATIO))
        .sum::<f32>()
        .max(MIN_COLUMN_RATIO);
    ratios
        .iter()
        .map(|ratio| available * ratio.max(MIN_COLUMN_RATIO) / total)
        .collect()
}

fn estimate_height(stub: &crate::domain::model::BlockStub, width: f32) -> f32 {
    if stub.kind == BlockKind::PageLink {
        return block::PAGE_LINK_BLOCK_HEIGHT;
    }
    if stub.kind == BlockKind::Database {
        return block::DATABASE_BLOCK_HEIGHT;
    }
    if matches!(stub.kind, BlockKind::Image | BlockKind::Video) {
        return block::MEDIA_BLOCK_HEIGHT;
    }
    if stub.kind == BlockKind::Divider {
        return 32.0;
    }
    let columns = ((width - 65.0) / 7.4).max(12.0);
    let lines = (stub.chars as f32 / columns)
        .ceil()
        .max(stub.lines as f32)
        .max(1.0);
    (lines * (stub.kind.font_size() + 4.0) + block::BLOCK_PADDING * 2.0).max(36.0)
}
