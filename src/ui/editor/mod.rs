mod block;
mod cache;
pub mod find;
mod header;
pub mod links;
pub(crate) mod media;
mod viewport;

use crate::domain::model::{Block, BlockId, BlockKind, DatabaseData, Document, PageId};
use crate::domain::virtual_layout::VirtualLayout;
use crate::ui::{Intent, palette::Palette, text};
use crate::worker::Action;
pub use cache::BlockCache;
use eframe::egui::{Pos2, RichText, Ui};
pub(crate) use header::{PageActionLayout, PageActions, show_page_navigation, show_page_path};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Editor {
    pub document: Option<Document>,
    pub cache: BlockCache,
    pub layout: VirtualLayout,
    pub generation: u64,
    pub jump_to: Option<usize>,
    pub focus_position: Option<usize>,
    pub focus_at_end: bool,
    pub(crate) focus_cursor: Option<usize>,
    pub rendered_blocks: usize,
    pub visual_rows: Vec<Vec<usize>>,
    pub position_to_row: Vec<usize>,
    pub selected_blocks: HashSet<BlockId>,
    pub anchor_block: Option<BlockId>,
    pub find: find::PageFind,
    pub(super) marquee_anchor: Option<Pos2>,
    pub(super) marquee_base_selection: HashSet<BlockId>,
    pub(super) marquee_active: bool,
    pub(super) bulk_menu_pos: Option<Pos2>,
    pub touch_selecting: bool,
    pub last_focused_block: Option<(BlockId, usize)>,
    column_resize_preview: HashMap<(i64, usize), (f32, f32)>,
    pub title_focus: bool,
    pub history: Vec<crate::domain::model::PageHistorySummary>,
    last_width: f32,
    last_mobile: bool,
    last_header_height: f32,
    scroll_offset: f32,
    reset_scroll: bool,
    mobile_block_press: Option<viewport::MobileBlockPress>,
}

pub struct DatabaseContext<'a> {
    pub record_database_id: Option<PageId>,
    pub databases: &'a mut HashMap<PageId, DatabaseData>,
    pub loading: &'a mut HashSet<PageId>,
    pub property_drafts: &'a mut HashMap<i64, (String, String)>,
    pub title_drafts: &'a mut HashMap<PageId, String>,
    pub value_drafts: &'a mut HashMap<(PageId, i64), String>,
    pub visible: &'a mut HashSet<PageId>,
    pub sidebar: Option<&'a crate::ui::sidebar::Sidebar>,
}

impl<'a> DatabaseContext<'a> {
    pub fn find_page_icon(&self, title: &str, current_page: Option<PageId>) -> Option<&str> {
        self.sidebar.and_then(|s| {
            s.find_by_title(title, current_page)
                .and_then(|id| s.page(id))
                .map(|p| p.icon.as_str())
                .filter(|icon| !icon.trim().is_empty())
        })
    }
}

impl Editor {
    pub fn bind(&mut self, document: Document, generation: u64, focus: Option<usize>) {
        let same_page = self
            .document
            .as_ref()
            .is_some_and(|old| old.page.id == document.page.id);
        if same_page {
            let valid_ids: HashSet<_> = document.outline.iter().map(|stub| stub.id).collect();
            self.selected_blocks.retain(|id| valid_ids.contains(id));
            self.marquee_base_selection
                .retain(|id| valid_ids.contains(id));
            if let Some(anchor) = self.anchor_block
                && !valid_ids.contains(&anchor)
            {
                self.anchor_block = None;
            }
            if self.selected_blocks.is_empty() {
                self.bulk_menu_pos = None;
            }
        } else {
            self.selected_blocks.clear();
            self.anchor_block = None;
            self.marquee_anchor = None;
            self.marquee_base_selection.clear();
            self.marquee_active = false;
            self.bulk_menu_pos = None;
            self.touch_selecting = false;
            self.last_focused_block = None;
        }
        if !same_page {
            self.find = find::PageFind::default();
            self.last_header_height = 0.0;
        } else {
            self.find.refresh();
        }
        self.title_focus = !same_page && document.page.title.is_empty();
        self.document = Some(document);
        self.column_resize_preview.clear();
        self.mobile_block_press = None;
        self.cache = BlockCache::default();
        self.generation = generation;
        self.focus_position = focus;
        self.focus_at_end = false;
        self.focus_cursor = None;
        self.jump_to = focus.or(if same_page { None } else { Some(0) });
        self.last_width = 0.0;
        self.reset_scroll = same_page && focus.is_none();
    }

    pub fn bind_with_focus(
        &mut self,
        document: Document,
        generation: u64,
        focus: Option<usize>,
        focus_at_end: bool,
    ) {
        let same_page = self
            .document
            .as_ref()
            .is_some_and(|old| old.page.id == document.page.id);
        self.bind(document, generation, focus);
        if same_page && focus.is_some() && !focus_at_end {
            self.jump_to = None;
            self.reset_scroll = true;
        }
        self.focus_at_end = focus_at_end;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn receive_find_matches(
        &mut self,
        revision: u64,
        matches: Vec<crate::domain::search::PageFindMatch>,
    ) {
        if self.find.receive_matches(revision, matches) {
            self.scroll_to_find_match();
        }
    }

    fn scroll_to_find_match(&mut self) {
        self.find.apply_scroll_to_match(
            &mut self.jump_to,
            &mut self.reset_scroll,
            &mut self.scroll_offset,
        );
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        breadcrumbs: &[crate::ui::BreadcrumbItem],
    ) -> Vec<Intent> {
        self.show_with_properties(ui, palette, breadcrumbs, None, &mut Default::default())
    }

    pub fn show_with_properties(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        breadcrumbs: &[crate::ui::BreadcrumbItem],
        record_properties: Option<(&crate::domain::model::DatabaseData, i64)>,
        value_drafts: &mut std::collections::HashMap<(i64, i64), String>,
    ) -> Vec<Intent> {
        let mut databases = HashMap::new();
        let mut database_loading = HashSet::new();
        let mut property_drafts = HashMap::new();
        let mut title_drafts = HashMap::new();
        let mut visible_databases = HashSet::new();
        self.show_with_widget_scope(
            ui,
            palette,
            Some(breadcrumbs),
            None,
            &mut DatabaseContext {
                record_database_id: record_properties.map(|(database, _)| database.page_id),
                databases: &mut databases,
                loading: &mut database_loading,
                property_drafts: &mut property_drafts,
                title_drafts: &mut title_drafts,
                value_drafts,
                visible: &mut visible_databases,
                sidebar: None,
            },
        )
    }

    pub fn show_with_properties_in_tab(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        breadcrumbs: &[crate::ui::BreadcrumbItem],
        record_properties: Option<(&crate::domain::model::DatabaseData, i64)>,
        value_drafts: &mut std::collections::HashMap<(i64, i64), String>,
        tab_instance: u64,
    ) -> Vec<Intent> {
        let mut databases = HashMap::new();
        let mut database_loading = HashSet::new();
        let mut property_drafts = HashMap::new();
        let mut title_drafts = HashMap::new();
        let mut visible_databases = HashSet::new();
        self.show_with_widget_scope(
            ui,
            palette,
            Some(breadcrumbs),
            Some(tab_instance),
            &mut DatabaseContext {
                record_database_id: record_properties.map(|(database, _)| database.page_id),
                databases: &mut databases,
                loading: &mut database_loading,
                property_drafts: &mut property_drafts,
                title_drafts: &mut title_drafts,
                value_drafts,
                visible: &mut visible_databases,
                sidebar: None,
            },
        )
    }

    pub fn show_with_database_context_in_tab(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        breadcrumbs: &[crate::ui::BreadcrumbItem],
        tab_instance: u64,
        context: &mut DatabaseContext<'_>,
    ) -> Vec<Intent> {
        self.show_with_widget_scope(ui, palette, Some(breadcrumbs), Some(tab_instance), context)
    }

    pub(crate) fn show_document_in_tab(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        tab_instance: u64,
        context: &mut DatabaseContext<'_>,
    ) -> Vec<Intent> {
        self.show_with_widget_scope(ui, palette, None, Some(tab_instance), context)
    }

    fn show_with_widget_scope(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        breadcrumbs: Option<&[crate::ui::BreadcrumbItem]>,
        widget_scope: Option<u64>,
        context: &mut DatabaseContext<'_>,
    ) -> Vec<Intent> {
        let pane = ui.max_rect().intersect(ui.clip_rect());
        let Some(document) = self.document.as_mut() else {
            return empty_workspace(ui, palette);
        };
        let page_id = document.page.id;
        let title_id = header::title_widget_id(page_id, widget_scope);
        if ui.memory(|memory| memory.has_focus(title_id))
            && crate::ui::selection::consume_select_all(ui)
        {
            header::select_title_text(ui, title_id, &document.page.title);
            self.selected_blocks.clear();
            self.anchor_block = None;
            self.bulk_menu_pos = None;
        }
        let selection_id = ui
            .id()
            .with(("page-block-selection", page_id, widget_scope));
        if crate::ui::selection::select_all(ui, selection_id, false) {
            self.selected_blocks = document.outline.iter().map(|stub| stub.id).collect();
            self.anchor_block = document.outline.first().map(|stub| stub.id);
            self.focus_position = None;
            self.title_focus = false;
        }
        let mobile = crate::ui::mobile::is_mobile(ui.ctx());
        let mut intents = Vec::new();
        if let Some(breadcrumbs) = breadcrumbs {
            header::show_page_bar(
                ui,
                &document.page,
                palette,
                breadcrumbs,
                true,
                &self.history,
                &mut intents,
            );
        }
        intents.extend(if mobile {
            if self.touch_selecting {
                let outline_ids: Vec<_> = document.outline.iter().map(|stub| stub.id).collect();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(
                            eframe::egui::Button::new("Done")
                                .min_size(eframe::egui::vec2(0.0, 38.0)),
                        )
                        .clicked()
                    {
                        self.touch_selecting = false;
                        self.selected_blocks.clear();
                        self.bulk_menu_pos = None;
                    }
                    if ui
                        .add(
                            eframe::egui::Button::new("Select all")
                                .min_size(eframe::egui::vec2(0.0, 38.0)),
                        )
                        .clicked()
                    {
                        self.selected_blocks = outline_ids.iter().copied().collect();
                    }
                    let actions = ui.add_enabled(
                        !self.selected_blocks.is_empty(),
                        eframe::egui::Button::new(format!(
                            "Actions ({})",
                            self.selected_blocks.len()
                        ))
                        .min_size(eframe::egui::vec2(0.0, 38.0)),
                    );
                    if actions.clicked() {
                        self.bulk_menu_pos = Some(actions.rect.left_bottom());
                    }
                });
                ui.weak("Tap block handles (⠿) to select them.");
            }
            self.show_mobile_document(ui, palette, widget_scope, context)
        } else {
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
            let (canvas, mut intents) = header::show(
                ui,
                document,
                &mut self.title_focus,
                header::HeaderOptions {
                    palette,
                    widget_scope,
                    highlight: find::FindHighlight {
                        query: find_q,
                        active_match: find_title_range,
                    },
                },
                header::RecordPropertiesContext {
                    record: record_properties,
                    property_drafts: context.property_drafts,
                    title_drafts: context.title_drafts,
                    value_drafts: context.value_drafts,
                },
            );
            intents.extend(self.show_blocks(ui, canvas, palette, context));
            intents
        });
        if !ui.ctx().wants_keyboard_input()
            && crate::ui::selection::is_active(ui, selection_id)
            && let Some(document) = &self.document
        {
            let first_selected = document
                .outline
                .iter()
                .position(|stub| self.selected_blocks.contains(&stub.id));
            let position = first_selected.unwrap_or(document.outline.len());
            let replace_empty = first_selected
                .filter(|_| self.selected_blocks.len() == 1)
                .and_then(|position| self.cache.blocks.get(&position))
                .filter(|block| block.kind == BlockKind::Text && block.content.is_empty())
                .map(|block| block.id);
            let selection = || {
                document
                    .outline
                    .iter()
                    .filter(|stub| self.selected_blocks.contains(&stub.id))
                    .map(|stub| stub.id)
                    .collect()
            };
            if let Some(action) =
                crate::ui::block_clipboard::take_paste(ui, page_id, position, replace_empty)
                    .or_else(|| {
                        crate::ui::page_transfer::take_paste(
                            ui,
                            page_id,
                            Some(position),
                            replace_empty,
                        )
                    })
            {
                let action = if first_selected.is_none() || replace_empty.is_some() {
                    action
                } else {
                    match action {
                        Action::PasteBlocks { blocks, .. } => Action::ReplaceBlocks {
                            page: page_id,
                            selected_blocks: selection(),
                            blocks,
                        },
                        Action::TransferPages {
                            pages,
                            parent,
                            position,
                            replace_block,
                            copy,
                            ..
                        } => Action::TransferPages {
                            pages,
                            parent,
                            position,
                            replace_block,
                            selected_blocks: selection(),
                            copy,
                        },
                        _ => unreachable!("only block and page clipboard actions are returned"),
                    }
                };
                intents.push(Intent::Action(action));
            } else if first_selected.is_some() {
                let sources = crate::ui::block_clipboard::take_media_sources(ui);
                if !sources.is_empty() {
                    intents.push(Intent::Action(Action::ReplaceBlocksWithMedia {
                        page: page_id,
                        selected_blocks: selection(),
                        sources,
                    }));
                } else if let Some(text) = crate::ui::block_clipboard::take_text_paste(ui, false) {
                    let blocks = crate::domain::markdown::parse_pasted_blocks(&text)
                        .into_iter()
                        .map(|(kind, content, checked)| {
                            Block::from_clipboard(page_id, kind, content, checked)
                        })
                        .collect();
                    intents.push(Intent::Action(Action::ReplaceBlocks {
                        page: page_id,
                        selected_blocks: selection(),
                        blocks,
                    }));
                }
            } else {
                intents.extend(
                    crate::ui::block_clipboard::take_media_paste(ui, page_id, position, None)
                        .into_iter()
                        .map(Intent::Action),
                );
            }
        }
        if self.find.show_bar(ui, page_id, widget_scope, palette) {
            self.scroll_to_find_match();
        }
        self.show_block_selection_bar(ui, pane, page_id, widget_scope, palette);
        intents
    }
}

fn empty_workspace(ui: &mut Ui, palette: Palette) -> Vec<Intent> {
    let mut intents = Vec::new();
    ui.vertical_centered(|ui| {
        ui.add_space(150.0);
        ui.label(RichText::new(text::EMPTY_TITLE).size(30.0).strong());
        ui.add_space(10.0);
        ui.label(RichText::new(text::EMPTY_DESCRIPTION).color(palette.muted));
        ui.add_space(22.0);
        if ui.button("+ Create a new page").clicked() {
            intents.push(Intent::Action(Action::CreatePage(None)));
        }
    });
    intents
}
