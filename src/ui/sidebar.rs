use crate::ui::menus::PersistentContextMenu;
use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align2, FontFamily, FontId, RichText, Sense, Stroke, Ui, vec2};

use crate::domain::model::{Page, PageEdit, PageId};
use crate::worker::Action;

use super::menus::PersistentMenuUi;
use super::text;
use super::{Intent, ThemeSection, palette::Palette, primary_button, quiet_button};

fn row_height(mobile: bool) -> f32 {
    if mobile { 48.0 } else { 29.0 }
}

enum TreeRow {
    Section(&'static str),
    Page {
        id: PageId,
        depth: usize,
        expandable: bool,
    },
}

struct MoveTargets {
    source: PageId,
    indices: Vec<usize>,
}

#[derive(Default)]
pub struct Sidebar {
    pub pages: Vec<Page>,
    by_id: HashMap<PageId, usize>,
    children: HashMap<Option<PageId>, Vec<PageId>>,
    expanded: HashSet<PageId>,
    rows: Vec<TreeRow>,
    move_targets: Option<MoveTargets>,
    pub selected_pages: HashSet<PageId>,
    pub anchor_page: Option<PageId>,
    pub anchor_row_index: Option<usize>,
    pub touch_selecting: bool,
}

impl Sidebar {
    pub fn set_pages(&mut self, pages: Vec<Page>) {
        self.pages = pages;
        self.move_targets = None;
        self.by_id = self
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| (page.id, index))
            .collect();
        self.children.clear();
        for page in &self.pages {
            if page.trashed_by.is_none() {
                self.children
                    .entry(page.parent_id)
                    .or_default()
                    .push(page.id);
            }
        }
        self.selected_pages.retain(|id| self.by_id.contains_key(id));
        if let Some(anchor) = self.anchor_page
            && !self.by_id.contains_key(&anchor)
        {
            self.anchor_page = None;
            self.anchor_row_index = None;
        }
        self.rebuild();
    }

    pub fn select_single(&mut self, id: PageId) {
        self.selected_pages.clear();
        self.selected_pages.insert(id);
        self.anchor_page = Some(id);
        self.anchor_row_index = self
            .rows
            .iter()
            .position(|r| matches!(r, TreeRow::Page { id: pid, .. } if *pid == id));
    }

    pub fn page(&self, id: PageId) -> Option<&Page> {
        self.by_id.get(&id).map(|index| &self.pages[*index])
    }

    fn ordered_selected_pages(&self) -> Vec<PageId> {
        let mut seen = HashSet::new();
        let mut pages = Vec::new();
        for row in &self.rows {
            if let TreeRow::Page { id, .. } = row
                && self.selected_pages.contains(id)
                && seen.insert(*id)
            {
                pages.push(*id);
            }
        }
        pages
    }

    fn is_descendant_of(&self, mut candidate: PageId, ancestor: PageId) -> bool {
        let mut steps = 0;
        while let Some(page) = self.page(candidate) {
            if page.id == ancestor {
                return true;
            }
            let Some(parent) = page.parent_id else {
                break;
            };
            candidate = parent;
            steps += 1;
            if steps > self.pages.len() {
                break;
            }
        }
        false
    }

    fn bulk_move_targets(&self, sources: &[PageId]) -> Vec<usize> {
        let mut children = HashMap::<PageId, Vec<PageId>>::new();
        for page in &self.pages {
            if let Some(parent) = page.parent_id {
                children.entry(parent).or_default().push(page.id);
            }
        }
        let mut excluded: HashSet<PageId> = sources.iter().copied().collect();
        let mut pending = sources.to_vec();
        while let Some(id) = pending.pop() {
            if let Some(children) = children.get(&id) {
                pending.extend(children.iter().copied().filter(|id| excluded.insert(*id)));
            }
        }
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, page)| page.trashed_by.is_none() && !excluded.contains(&page.id))
            .map(|(index, _)| index)
            .collect()
    }

    fn move_targets(&self, source: &Page) -> MoveTargets {
        // Include the full hierarchy when ruling out moves into a descendant.
        let mut children = HashMap::<PageId, Vec<PageId>>::new();
        for page in &self.pages {
            if let Some(parent) = page.parent_id {
                children.entry(parent).or_default().push(page.id);
            }
        }
        let mut excluded = HashSet::from([source.id]);
        let mut pending = vec![source.id];
        while let Some(id) = pending.pop() {
            if let Some(children) = children.get(&id) {
                pending.extend(children.iter().copied().filter(|id| excluded.insert(*id)));
            }
        }
        if let Some(parent) = source.parent_id {
            excluded.insert(parent);
        }
        let indices = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, page)| page.trashed_by.is_none() && !excluded.contains(&page.id))
            .map(|(index, _)| index)
            .collect();
        MoveTargets {
            source: source.id,
            indices,
        }
    }

    pub fn update_title(&mut self, id: PageId, title: &str, icon: &str) {
        if let Some(index) = self.by_id.get(&id) {
            self.pages[*index].title = title.to_owned();
            self.pages[*index].icon = icon.to_owned();
        }
    }

    pub fn update_page(&mut self, page: &PageEdit) {
        if let Some(index) = self.by_id.get(&page.id) {
            self.pages[*index].title = page.title.clone();
            self.pages[*index].icon = page.icon.clone();
            self.pages[*index].cover = page.cover;
            self.pages[*index].cover_image = page.cover_image.clone();
            self.pages[*index].cover_x = page.cover_x;
            self.pages[*index].cover_y = page.cover_y;
            self.pages[*index].full_width = page.full_width;
        }
    }

    pub fn find_direct_child_by_title(
        &self,
        parent: PageId,
        query: &str,
        excluded: &HashSet<PageId>,
    ) -> Option<PageId> {
        let clean = query.trim_start_matches('↗').trim();
        if clean.is_empty() {
            return None;
        }
        let children = self.children.get(&Some(parent))?;
        for &child_id in children {
            if excluded.contains(&child_id) {
                continue;
            }
            if let Some(page) = self.page(child_id)
                && page.trashed_by.is_none()
                && page.display_title().trim() == clean
            {
                return Some(child_id);
            }
        }
        let clean_lower = clean.to_lowercase();
        for &child_id in children {
            if excluded.contains(&child_id) {
                continue;
            }
            if let Some(page) = self.page(child_id)
                && page.trashed_by.is_none()
                && page.display_title().trim().to_lowercase() == clean_lower
            {
                return Some(child_id);
            }
        }
        None
    }

    pub fn find_by_title(&self, query: &str, current_page: Option<PageId>) -> Option<PageId> {
        let clean = query.trim_start_matches('↗').trim();
        if clean.is_empty() {
            return None;
        }
        let clean_lower = clean.to_lowercase();
        if let Some(curr) = current_page
            && let Some(children) = self.children.get(&Some(curr))
        {
            for &child_id in children {
                if let Some(page) = self.page(child_id)
                    && page.trashed_by.is_none()
                    && page.display_title().trim() == clean
                {
                    return Some(child_id);
                }
            }
            for &child_id in children {
                if let Some(page) = self.page(child_id)
                    && page.trashed_by.is_none()
                    && page.display_title().trim().to_lowercase() == clean_lower
                {
                    return Some(child_id);
                }
            }
        }
        if let Some(page) = self
            .pages
            .iter()
            .find(|p| p.trashed_by.is_none() && p.display_title().trim() == clean)
        {
            return Some(page.id);
        }
        if let Some(page) = self.pages.iter().find(|p| {
            p.trashed_by.is_none() && p.display_title().trim().to_lowercase() == clean_lower
        }) {
            return Some(page.id);
        }
        self.pages
            .iter()
            .find(|p| {
                p.trashed_by.is_none() && p.display_title().to_lowercase().contains(&clean_lower)
            })
            .map(|p| p.id)
    }

    pub fn reveal(&mut self, id: PageId) {
        let mut parent = self.page(id).and_then(|page| page.parent_id);
        let mut visited = HashSet::new();
        while let Some(id) = parent {
            if !visited.insert(id) {
                break;
            }
            self.expanded.insert(id);
            parent = self.page(id).and_then(|page| page.parent_id);
        }
        self.rebuild();
    }

    pub fn ancestors(&self, mut id: PageId) -> Vec<crate::ui::BreadcrumbItem> {
        let mut result = Vec::new();
        let mut visited = HashSet::new();
        while let Some(page) = self.page(id) {
            if let Some(parent_id) = page.parent_id {
                if !visited.insert(parent_id) {
                    break;
                }
                if let Some(parent) = self.page(parent_id) {
                    result.push(crate::ui::BreadcrumbItem {
                        id: parent.id,
                        title: parent.display_title().to_owned(),
                        icon: parent.icon.clone(),
                    });
                    id = parent_id;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        result.reverse();
        result
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        let favorites: Vec<_> = self
            .pages
            .iter()
            .filter(|page| page.favorite && page.trashed_by.is_none())
            .map(|page| page.id)
            .collect();
        if !favorites.is_empty() {
            self.rows.push(TreeRow::Section("FAVORITES"));
            self.rows
                .extend(favorites.into_iter().map(|id| TreeRow::Page {
                    id,
                    depth: 0,
                    expandable: false,
                }));
        }
        self.rows.push(TreeRow::Section("WORKSPACE"));
        let mut stack: Vec<_> = self
            .children
            .get(&None)
            .into_iter()
            .flatten()
            .rev()
            .map(|id| (*id, 0))
            .collect();
        let mut visited = HashSet::new();
        while let Some((id, depth)) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            let children = self.children.get(&Some(id));
            self.rows.push(TreeRow::Page {
                id,
                depth,
                expandable: children.is_some_and(|items| !items.is_empty()),
            });
            if self.expanded.contains(&id)
                && let Some(children) = children
            {
                stack.extend(children.iter().rev().map(|child| (*child, depth + 1)));
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        selected: Option<PageId>,
        trash: bool,
        palette: Palette,
        pinned: bool,
    ) -> Vec<Intent> {
        let mut intents = Vec::new();
        let mobile = super::mobile::is_mobile(ui.ctx());
        if mobile {
            show_mobile_header(ui, self, trash, palette, &mut intents);
        } else {
            show_header(ui, palette, pinned, &mut intents);
        }
        self.show_tree(ui, selected, trash, palette, &mut intents);
        if mobile {
            show_mobile_footer(ui, palette, &mut intents);
        } else {
            show_footer(ui, trash, palette, &mut intents);
        }
        intents
    }

    fn show_tree(
        &mut self,
        ui: &mut Ui,
        selected: Option<PageId>,
        trash: bool,
        palette: Palette,
        intents: &mut Vec<Intent>,
    ) {
        let mobile = super::mobile::is_mobile(ui.ctx());
        let row_h = row_height(mobile);
        let footer = if mobile { 54.0 } else { 83.0 };
        let mut toggle = None;
        let pointer_pressed =
            ui.input(|i| i.pointer.primary_pressed() || i.pointer.secondary_pressed());
        let press_pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
        let mut page_hit = false;
        let mut move_targets = self.move_targets.take();

        if !trash && !self.selected_pages.is_empty() && !ui.ctx().wants_keyboard_input() {
            if let Some(cut) = crate::ui::page_transfer::clipboard_shortcut(ui) {
                let pages = self.ordered_selected_pages();
                let titles: Vec<_> = pages
                    .iter()
                    .map(|id| {
                        self.page(*id)
                            .map_or_else(|| "Untitled".to_owned(), |p| p.display_title().to_owned())
                    })
                    .collect();
                crate::ui::page_transfer::copy_pages(ui.ctx(), pages, &titles, cut);
            }
            let paste_target = if self.selected_pages.len() == 1 {
                self.selected_pages.iter().copied().next()
            } else {
                self.anchor_page
            };
            if let Some(action) =
                crate::ui::page_transfer::take_paste_into(ui, paste_target, None, None)
            {
                intents.push(Intent::Action(action));
            }
            let delete_pressed = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
            });
            if delete_pressed {
                let ids: Vec<_> = self.selected_pages.iter().copied().collect();
                if ids.len() == 1 {
                    intents.push(Intent::Action(Action::Trash(ids[0])));
                } else {
                    intents.push(Intent::Action(Action::TrashPages(ids)));
                }
                self.selected_pages.clear();
                self.anchor_page = None;
                self.anchor_row_index = None;
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.selected_pages.clear();
                self.anchor_page = None;
                self.anchor_row_index = None;
            }
        }
        egui::ScrollArea::vertical()
            .id_salt("page-tree")
            .drag_to_scroll(mobile)
            .max_height((ui.available_height() - footer).max(80.0))
            .auto_shrink([false, false])
            .show_rows(ui, row_h, self.rows.len(), |ui, range| {
                for index in range {
                    match &self.rows[index] {
                        TreeRow::Section(title) => {
                            let (rect, header_response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), row_h),
                                Sense::hover(),
                            );
                            let text = egui::text::LayoutJob::single_section(
                                (*title).to_owned(),
                                egui::TextFormat {
                                    font_id: FontId::proportional(11.0),
                                    color: palette.muted,
                                    extra_letter_spacing: 1.0,
                                    ..Default::default()
                                },
                            );
                            let label = ui.painter().layout_job(text);
                            let y = rect.center().y - label.size().y * 0.5;
                            ui.painter().galley(
                                egui::pos2(rect.left() + 6.0, y),
                                label,
                                palette.muted,
                            );
                            if *title == "WORKSPACE" && !trash {
                                if let Some(payload) = header_response
                                    .dnd_hover_payload::<crate::ui::page_transfer::PageDragPayload>(
                                    )
                                    && payload.pages.iter().any(|id| {
                                        self.page(*id).is_some_and(|p| p.parent_id.is_some())
                                    })
                                {
                                    ui.painter().rect_stroke(
                                        rect.shrink(1.0),
                                        4.0,
                                        Stroke::new(2.0_f32, palette.accent),
                                        egui::StrokeKind::Inside,
                                    );
                                    if let Some(payload) = header_response
                                        .dnd_release_payload::<crate::ui::page_transfer::PageDragPayload>()
                                    {
                                        intents.push(Intent::Action(Action::TransferPages {
                                            pages: payload.pages.clone(),
                                            parent: None,
                                            position: None,
                                            replace_block: None,
                                            selected_blocks: Vec::new(),
                                            copy: false,
                                        }));
                                    }
                                }
                                if crate::ui::page_transfer::has_clipboard(ui.ctx()) {
                                    header_response.persistent_context_menu(|ui| {
                                        let count =
                                            crate::ui::page_transfer::clipboard_page_count(ui.ctx());
                                        let label = if count == 1 {
                                            "Paste page to top level".to_owned()
                                        } else {
                                            format!("Paste {count} pages to top level")
                                        };
                                        if ui.button(label).clicked() {
                                            if let Some(action) =
                                                crate::ui::page_transfer::paste_action(
                                                    ui.ctx(),
                                                    None,
                                                    None,
                                                    None,
                                                )
                                            {
                                                intents.push(Intent::Action(action));
                                            }
                                            ui.close_menu();
                                        }
                                    });
                                }
                            }
                        }
                        TreeRow::Page {
                            id,
                            depth,
                            expandable,
                        } => {
                            if let Some(page) = self.page(*id) {
                                let is_page_selected = !trash
                                    && (self.selected_pages.contains(id)
                                        || (!self.touch_selecting && self.selected_pages.is_empty() && selected == Some(*id)));
                                let row = PageRow {
                                    page,
                                    depth: *depth,
                                    expandable: *expandable,
                                    expanded: self.expanded.contains(id),
                                    active: is_page_selected,
                                    index,
                                };
                                let res = row.show(ui, palette, intents, self, &mut move_targets);
                                if let Some(pos) = press_pos
                                    && res.rect.contains(pos) {
                                        page_hit = true;
                                    }
                                if res.clicked || res.middle_clicked || res.toggled {
                                    page_hit = true;
                                }
                                if res.toggled {
                                    toggle = Some(*id);
                                } else if res.middle_clicked {
                                    intents.push(Intent::OpenInTab(*id));
                                } else if res.clicked {
                                    if res.is_ctrl || self.touch_selecting {
                                        if self.selected_pages.contains(id) {
                                            self.selected_pages.remove(id);
                                        } else {
                                            self.selected_pages.insert(*id);
                                            self.anchor_page = Some(*id);
                                            self.anchor_row_index = Some(index);
                                        }
                                    } else if res.is_shift {
                                        let anchor_idx = self.anchor_row_index.or_else(|| {
                                            self.anchor_page.and_then(|aid| {
                                                self.rows.iter().position(|r| {
                                                    matches!(r, TreeRow::Page { id: pid, .. } if *pid == aid)
                                                })
                                            })
                                        }).or_else(|| {
                                            selected.and_then(|sid| {
                                                self.rows.iter().position(|r| {
                                                    matches!(r, TreeRow::Page { id: pid, .. } if *pid == sid)
                                                })
                                            })
                                        }).unwrap_or(index);

                                        let start = anchor_idx.min(index);
                                        let end = anchor_idx.max(index);
                                        self.selected_pages.clear();
                                        for i in start..=end {
                                            if let TreeRow::Page { id: page_id, .. } = self.rows[i] {
                                                self.selected_pages.insert(page_id);
                                            }
                                        }
                                    } else {
                                        self.selected_pages.clear();
                                        self.selected_pages.insert(*id);
                                        self.anchor_page = Some(*id);
                                        self.anchor_row_index = Some(index);
                                        intents.push(Intent::Open(*id, None));
                                    }
                                }
                            }
                        }
                    }
                }
            });
        self.move_targets = move_targets;
        if pointer_pressed
            && !page_hit
            && !self.touch_selecting
            && !ui.ctx().memory(|m| m.any_popup_open())
            && !crate::ui::menus::pointer_in_menu(ui.ctx())
        {
            self.selected_pages.clear();
            self.anchor_page = None;
            self.anchor_row_index = None;
        }
        if let Some(id) = toggle {
            if !self.expanded.remove(&id) {
                self.expanded.insert(id);
            }
            self.rebuild();
        }
    }
}

fn show_mobile_header(
    ui: &mut Ui,
    sidebar: &mut Sidebar,
    trash: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(
                egui::Button::new(RichText::new("+ Page").color(palette.primary_text).strong())
                    .fill(palette.accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(10)
                    .min_size(vec2(84.0, 40.0)),
            )
            .clicked()
        {
            intents.push(Intent::Action(Action::CreatePage(None)));
        }
        if ui
            .add(
                egui::Button::new("▦ Database")
                    .corner_radius(10)
                    .min_size(vec2(96.0, 40.0)),
            )
            .clicked()
        {
            intents.push(Intent::Action(Action::CreateDatabase(None)));
        }
        if !trash
            && !sidebar.pages.is_empty()
            && ui
                .add(
                    egui::Button::new(if sidebar.touch_selecting {
                        "Done"
                    } else {
                        "☑ Select"
                    })
                    .corner_radius(10)
                    .min_size(vec2(76.0, 40.0)),
                )
                .clicked()
        {
            sidebar.touch_selecting = !sidebar.touch_selecting;
            sidebar.selected_pages.clear();
            sidebar.anchor_page = None;
            sidebar.anchor_row_index = None;
        }
    });
    if sidebar.touch_selecting && !trash {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(egui::Button::new("Select all").min_size(vec2(0.0, 38.0)))
                .clicked()
            {
                sidebar.selected_pages = sidebar
                    .pages
                    .iter()
                    .filter(|page| page.trashed_by.is_none())
                    .map(|page| page.id)
                    .collect();
            }
            ui.add_enabled_ui(!sidebar.selected_pages.is_empty(), |ui| {
                ui.persistent_menu_button(
                    RichText::new(format!("Actions ({})", sidebar.selected_pages.len())),
                    |ui| {
                        show_bulk_page_menu(ui, sidebar, palette, intents);
                    },
                );
            });
        });
    }
    ui.add_space(4.0);
    ui.separator();
}

fn show_mobile_footer(ui: &mut Ui, palette: Palette, intents: &mut Vec<Intent>) {
    ui.separator();
    let half_w = ((ui.available_width() - 8.0) / 2.0).max(80.0);
    ui.horizontal(|ui| {
        if ui
            .add_sized(
                [half_w, 42.0],
                egui::Button::new(RichText::new("🗑  Trash").color(palette.muted)),
            )
            .clicked()
        {
            intents.push(Intent::Trash);
        }
        if ui
            .add_sized(
                [half_w, 42.0],
                egui::Button::new(RichText::new("⚙  Settings").color(palette.muted)),
            )
            .clicked()
        {
            intents.push(Intent::Settings);
        }
    });
}

fn show_header(ui: &mut Ui, palette: Palette, pinned: bool, intents: &mut Vec<Intent>) {
    ui.horizontal(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        ui.painter().rect_filled(icon_rect, 8.0, palette.accent);
        ui.painter().text(
            icon_rect.center() - vec2(0.0, 0.5),
            Align2::CENTER_CENTER,
            "n",
            FontId::new(15.0, FontFamily::Name("noteon-bold".into())),
            palette.primary_text,
        );
        ui.label(RichText::new("Noteon").heading());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (pin_color, pin_tip) = if pinned {
                (palette.accent, "Unpin sidebar (auto-hide)")
            } else {
                (palette.muted, "Pin sidebar")
            };
            if !cfg!(target_os = "android")
                && quiet_button(ui, "◫", pin_color)
                    .on_hover_text(pin_tip)
                    .clicked()
            {
                intents.push(Intent::ToggleSidebarPin);
            }
        });
    });
    ui.add_space(12.0);
    if ui
        .add_sized(
            [ui.available_width(), 31.0],
            primary_button("+  New page", palette),
        )
        .clicked()
    {
        intents.push(Intent::Action(Action::CreatePage(None)));
    }
    if !cfg!(target_os = "android") {
        let search = egui::Button::new(RichText::new("⌕  Search").color(palette.text))
            .shortcut_text("Ctrl+K");
        if ui.add_sized([ui.available_width(), 30.0], search).clicked() {
            intents.push(Intent::Search);
        }
    }
    ui.add_space(10.0);
    ui.separator();
}

fn show_footer(ui: &mut Ui, trash: bool, palette: Palette, intents: &mut Vec<Intent>) {
    ui.separator();
    if trash {
        let button = egui::Button::new("▱  Trash")
            .selected(trash)
            .corner_radius(9);
        if ui.add(button).clicked() {
            intents.push(Intent::Trash);
        }
    } else if quiet_button(ui, "▱  Trash", palette.muted).clicked() {
        intents.push(Intent::Trash);
    }
    ui.horizontal(|ui| {
        let settings_btn = quiet_button(ui, "⚙  Settings", palette.muted);
        if settings_btn.clicked() {
            intents.push(Intent::Settings);
        }
        settings_btn.persistent_context_menu(|ui| {
            if ui.button("🎨 Temayı düzenle").clicked() {
                intents.push(Intent::OpenSettingsTheme(ThemeSection::Sidebar));
                ui.close_menu();
            }
        });
        if quiet_button(ui, "Sync", palette.muted).clicked() {
            intents.push(Intent::Sync);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if quiet_button(ui, "?", palette.muted)
                .on_hover_text("Shortcuts and help")
                .clicked()
            {
                intents.push(Intent::Help);
            }
            if quiet_button(ui, "◐", palette.muted)
                .on_hover_text("Toggle theme")
                .clicked()
            {
                intents.push(Intent::ToggleTheme);
            }
        });
    });
}

struct PageRow<'a> {
    page: &'a Page,
    depth: usize,
    expandable: bool,
    expanded: bool,
    active: bool,
    index: usize,
}

struct PageRowResult {
    pub toggled: bool,
    pub clicked: bool,
    pub middle_clicked: bool,
    pub is_ctrl: bool,
    pub is_shift: bool,
    pub rect: egui::Rect,
}

impl PageRow<'_> {
    fn show(
        &self,
        ui: &mut Ui,
        palette: Palette,
        intents: &mut Vec<Intent>,
        sidebar: &Sidebar,
        move_targets: &mut Option<MoveTargets>,
    ) -> PageRowResult {
        let mobile = super::mobile::is_mobile(ui.ctx());
        let row_h = row_height(mobile);
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), row_h),
            if mobile {
                Sense::click()
            } else {
                Sense::click_and_drag()
            },
        );
        let display_rect = if mobile {
            let handle =
                egui::Rect::from_min_max(egui::pos2(rect.right() - 44.0, rect.top()), rect.max);
            let handle_resp = ui.interact(handle, response.id.with("page-handle"), Sense::click());
            ui.painter().text(
                handle.center(),
                Align2::CENTER_CENTER,
                "…",
                FontId::proportional(20.0),
                palette.muted,
            );
            if handle_resp.clicked() {
                ui.memory_mut(|memory| memory.open_popup(response.id.with("__context_menu")));
            }
            egui::Rect::from_min_max(rect.min, egui::pos2(handle.left(), rect.bottom()))
        } else {
            let drag_pages = if sidebar.selected_pages.len() > 1
                && sidebar.selected_pages.contains(&self.page.id)
            {
                sidebar.ordered_selected_pages()
            } else {
                vec![self.page.id]
            };
            response.dnd_set_drag_payload(crate::ui::page_transfer::PageDragPayload {
                pages: drag_pages,
            });
            rect
        };
        if self.active || response.hovered() {
            ui.painter().rect_filled(
                rect,
                9,
                if self.active {
                    palette.accent_soft
                } else {
                    palette.hover
                },
            );
        }
        if self.active || response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                9,
                Stroke::new(
                    if response.has_focus() { 2.0_f32 } else { 1.0 },
                    palette.accent,
                ),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(payload) =
            response.dnd_hover_payload::<crate::ui::page_transfer::PageDragPayload>()
            && !payload
                .pages
                .iter()
                .any(|&source| sidebar.is_descendant_of(self.page.id, source))
        {
            let single_sibling = payload.pages.len() == 1
                && sidebar
                    .page(payload.pages[0])
                    .is_some_and(|source| source.parent_id == self.page.parent_id);
            let pointer_y = ui
                .ctx()
                .pointer_interact_pos()
                .map(|point| point.y)
                .unwrap_or(rect.center().y);
            let edge_band = rect.height() * 0.25;
            let reorder_side = if single_sibling && pointer_y < rect.top() + edge_band {
                Some(false)
            } else if single_sibling && pointer_y > rect.bottom() - edge_band {
                Some(true)
            } else {
                None
            };
            if let Some(after) = reorder_side {
                let y = if after {
                    rect.bottom() - 1.0
                } else {
                    rect.top() + 1.0
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.left() + 4.0, y),
                        egui::pos2(rect.right() - 4.0, y),
                    ],
                    Stroke::new(2.0_f32, palette.accent),
                );
                if let Some(payload) =
                    response.dnd_release_payload::<crate::ui::page_transfer::PageDragPayload>()
                {
                    intents.push(Intent::Action(Action::ReorderPage {
                        source: payload.pages[0],
                        target: self.page.id,
                        after,
                    }));
                }
            } else {
                ui.painter().rect_stroke(
                    rect.shrink(1.0),
                    6.0,
                    Stroke::new(2.0_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
                if let Some(payload) =
                    response.dnd_release_payload::<crate::ui::page_transfer::PageDragPayload>()
                {
                    intents.push(Intent::Action(Action::TransferPages {
                        pages: payload.pages.clone(),
                        parent: Some(self.page.id),
                        position: None,
                        replace_block: None,
                        selected_blocks: Vec::new(),
                        copy: false,
                    }));
                }
            }
        }
        let x = if mobile {
            rect.left() + 6.0 + self.depth.min(4) as f32 * 16.0
        } else {
            rect.left() + 9.0 + self.depth.min(7) as f32 * 13.0
        };
        let toggled = self.expansion_arrow(ui, rect, x, row_h, mobile, palette);
        self.paint_title(ui, display_rect, x, mobile, palette);
        let (is_ctrl, is_shift) =
            ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
        let middle_clicked = response.middle_clicked() && !toggled;
        let clicked = response.clicked() && !toggled;
        response
            .on_hover_text(self.page.display_title())
            .persistent_context_menu(|ui| {
                if sidebar.selected_pages.len() > 1
                    && sidebar.selected_pages.contains(&self.page.id)
                {
                    show_bulk_page_menu(ui, sidebar, palette, intents);
                } else {
                    if move_targets
                        .as_ref()
                        .is_some_and(|targets| targets.source != self.page.id)
                    {
                        *move_targets = None;
                    }
                    let targets =
                        move_targets.get_or_insert_with(|| sidebar.move_targets(self.page));
                    show_page_menu(ui, self.page, sidebar, &targets.indices, palette, intents);
                }
            });
        PageRowResult {
            toggled,
            clicked,
            middle_clicked,
            is_ctrl,
            is_shift,
            rect,
        }
    }

    fn expansion_arrow(
        &self,
        ui: &mut Ui,
        rect: egui::Rect,
        x: f32,
        row_h: f32,
        mobile: bool,
        palette: Palette,
    ) -> bool {
        if !self.expandable {
            return false;
        }
        let hit_w = if mobile { 36.0 } else { 16.0 };
        let hit = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(hit_w, row_h));
        let response = ui.interact(hit, ui.id().with(("expand", self.index)), Sense::click());
        ui.painter().text(
            hit.center(),
            Align2::CENTER_CENTER,
            if self.expanded { "⌄" } else { "›" },
            FontId::proportional(if mobile { 20.0 } else { 16.0 }),
            palette.muted,
        );
        response.clicked()
    }

    fn paint_title(&self, ui: &Ui, rect: egui::Rect, x: f32, mobile: bool, palette: Palette) {
        let icon_x = x + if mobile { 38.0 } else { 20.0 };
        if self.page.icon.is_empty() {
            let icon_rect =
                egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), vec2(10.0, 13.0));
            ui.painter().rect_stroke(
                icon_rect,
                2,
                Stroke::new(1.0_f32, palette.muted),
                egui::StrokeKind::Inside,
            );
            ui.painter().line_segment(
                [
                    icon_rect.left_top() + vec2(2.5, 5.0),
                    icon_rect.right_top() + vec2(-2.5, 5.0),
                ],
                Stroke::new(1.0_f32, palette.muted),
            );
        } else {
            if let Some(source) = crate::ui::emoji_image_source(&self.page.icon) {
                let size = 15.0;
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(icon_x, rect.center().y),
                    egui::vec2(size, size),
                );
                egui::Image::new(source).paint_at(ui, icon_rect);
            } else {
                ui.painter().text(
                    egui::pos2(icon_x, rect.center().y),
                    Align2::CENTER_CENTER,
                    crate::ui::page_icon_text(&self.page.icon),
                    FontId::proportional(15.0),
                    super::other_icons::color(ui, &self.page.icon).unwrap_or(if self.active {
                        palette.accent
                    } else {
                        palette.muted
                    }),
                );
            }
        }
        let text_x = icon_x + if mobile { 18.0 } else { 16.0 };
        let text_color = if crate::ui::page_transfer::is_cut(ui.ctx(), self.page.id) {
            palette.muted
        } else {
            palette.text
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            self.page.display_title().into(),
            FontId::proportional(if mobile { 14.5 } else { 13.0 }),
            text_color,
        );
        job.wrap.max_width = (rect.right() - text_x - 7.0).max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.painter().layout_job(job);
        let y = rect.center().y - galley.size().y * 0.5;
        ui.painter()
            .with_clip_rect(rect)
            .galley(egui::pos2(text_x, y), galley, text_color);
    }
}

fn show_page_menu(
    ui: &mut Ui,
    page: &Page,
    sidebar: &Sidebar,
    move_targets: &[usize],
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    if ui.button("Sync this page…").clicked() {
        intents.push(Intent::SyncPage(page.id));
        ui.close_menu();
    }
    if ui.button(text::NEW_CHILD).clicked() {
        intents.push(Intent::Action(Action::CreatePage(Some(page.id))));
        ui.close_menu();
    }
    if ui
        .button(if page.favorite {
            "Remove from favorites"
        } else {
            "Add to favorites"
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
    if super::mobile::is_mobile(ui.ctx()) {
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() {
                crate::ui::page_transfer::copy_pages(
                    ui.ctx(),
                    vec![page.id],
                    &[page.display_title().to_owned()],
                    false,
                );
                ui.close_menu();
            }
            if ui.button("Cut").clicked() {
                crate::ui::page_transfer::copy_pages(
                    ui.ctx(),
                    vec![page.id],
                    &[page.display_title().to_owned()],
                    true,
                );
                ui.close_menu();
            }
            if crate::ui::page_transfer::has_clipboard(ui.ctx()) && ui.button("Paste").clicked() {
                if let Some(action) =
                    crate::ui::page_transfer::paste_action(ui.ctx(), Some(page.id), None, None)
                {
                    intents.push(Intent::Action(action));
                }
                ui.close_menu();
            }
        });
    } else {
        if ui.button("Copy page  Ctrl+C").clicked() {
            crate::ui::page_transfer::copy_pages(
                ui.ctx(),
                vec![page.id],
                &[page.display_title().to_owned()],
                false,
            );
            ui.close_menu();
        }
        if ui.button("Cut page  Ctrl+X").clicked() {
            crate::ui::page_transfer::copy_pages(
                ui.ctx(),
                vec![page.id],
                &[page.display_title().to_owned()],
                true,
            );
            ui.close_menu();
        }
        if crate::ui::page_transfer::has_clipboard(ui.ctx()) {
            let count = crate::ui::page_transfer::clipboard_page_count(ui.ctx());
            let label = if count == 1 {
                "Paste page inside  Ctrl+V".to_owned()
            } else {
                format!("Paste {count} pages inside  Ctrl+V")
            };
            if ui.button(label).clicked() {
                if let Some(action) =
                    crate::ui::page_transfer::paste_action(ui.ctx(), Some(page.id), None, None)
                {
                    intents.push(Intent::Action(action));
                }
                ui.close_menu();
            }
        }
    }
    crate::ui::page_transfer::show_page_file_actions(ui, page.id, intents);
    let siblings = sidebar
        .children
        .get(&page.parent_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if let Some(pos) = siblings.iter().position(|&id| id == page.id) {
        if pos > 0 && ui.button("▲  Move up").clicked() {
            intents.push(Intent::Action(Action::ReorderPage {
                source: page.id,
                target: siblings[pos - 1],
                after: false,
            }));
            ui.close_menu();
        }
        if pos + 1 < siblings.len() && ui.button("▼  Move down").clicked() {
            intents.push(Intent::Action(Action::ReorderPage {
                source: page.id,
                target: siblings[pos + 1],
                after: true,
            }));
            ui.close_menu();
        }
    }
    if page.parent_id.is_some() && ui.button("Move to top level").clicked() {
        intents.push(Intent::Action(Action::MovePage(page.id, None)));
        ui.close_menu();
    }
    if !move_targets.is_empty() {
        ui.persistent_menu_button("📁  Move into page…", |ui| {
            show_move_targets(ui, page.id, &sidebar.pages, move_targets, intents);
        });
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
    if ui.button("🎨 Temayı düzenle").clicked() {
        intents.push(Intent::OpenSettingsTheme(ThemeSection::Sidebar));
        ui.close_menu();
    }
}

fn show_move_targets(
    ui: &mut Ui,
    source: PageId,
    pages: &[Page],
    targets: &[usize],
    intents: &mut Vec<Intent>,
) {
    let screen = ui.ctx().screen_rect();
    let row_height = ui.spacing().interact_size.y.max(24.0);
    let height = (screen.height() * 0.5)
        .min(ui.available_height())
        .max(row_height);
    let width = (screen.width() - 32.0).clamp(120.0, 220.0);
    ui.set_width(width);
    egui::ScrollArea::vertical()
        .id_salt("move-destinations")
        .max_height(height)
        .min_scrolled_height(row_height)
        .show_rows(ui, row_height, targets.len(), |ui, visible| {
            for index in visible {
                let target = &pages[targets[index]];
                let label = if target.icon.is_empty() {
                    target.display_title().to_owned()
                } else {
                    format!(
                        "{}  {}",
                        crate::ui::page_icon_text(&target.icon),
                        target.display_title()
                    )
                };
                if ui
                    .add_sized([width, row_height], egui::Button::new(label).truncate())
                    .clicked()
                {
                    intents.push(Intent::Action(Action::MovePage(source, Some(target.id))));
                    ui.close_menu();
                }
            }
        });
}

fn show_bulk_page_menu(
    ui: &mut Ui,
    sidebar: &Sidebar,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let selected_pages = sidebar.ordered_selected_pages();
    let count = selected_pages.len();
    let titles: Vec<_> = selected_pages
        .iter()
        .map(|id| {
            sidebar
                .page(*id)
                .map_or_else(|| "Untitled".to_owned(), |p| p.display_title().to_owned())
        })
        .collect();
    ui.label(
        RichText::new(format!("{count} pages selected"))
            .small()
            .color(palette.muted),
    );
    ui.separator();
    if ui.button(format!("Copy {count} pages  Ctrl+C")).clicked() {
        crate::ui::page_transfer::copy_pages(ui.ctx(), selected_pages.clone(), &titles, false);
        ui.close_menu();
    }
    if ui.button(format!("Cut {count} pages  Ctrl+X")).clicked() {
        crate::ui::page_transfer::copy_pages(ui.ctx(), selected_pages.clone(), &titles, true);
        ui.close_menu();
    }
    if ui.button(format!("Duplicate {count} pages")).clicked() {
        for id in &selected_pages {
            intents.push(Intent::Action(Action::Duplicate(*id)));
        }
        ui.close_menu();
    }
    if ui
        .button(format!("Add {count} pages to favorites"))
        .clicked()
    {
        for id in &selected_pages {
            intents.push(Intent::Action(Action::Favorite(*id)));
        }
        ui.close_menu();
    }
    if selected_pages
        .iter()
        .any(|id| sidebar.page(*id).is_some_and(|p| p.parent_id.is_some()))
        && ui.button(format!("Move {count} pages to top level")).clicked()
    {
        intents.push(Intent::Action(Action::TransferPages {
            pages: selected_pages.clone(),
            parent: None,
            position: None,
            replace_block: None,
            selected_blocks: Vec::new(),
            copy: false,
        }));
        ui.close_menu();
    }
    let targets = sidebar.bulk_move_targets(&selected_pages);
    if !targets.is_empty() {
        ui.persistent_menu_button(format!("📁  Move {count} pages into page…"), |ui| {
            let screen = ui.ctx().screen_rect();
            let row_height = ui.spacing().interact_size.y.max(24.0);
            let height = (screen.height() * 0.5)
                .min(ui.available_height())
                .max(row_height);
            let width = (screen.width() - 32.0).clamp(120.0, 220.0);
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt("bulk-move-destinations")
                .max_height(height)
                .min_scrolled_height(row_height)
                .show_rows(ui, row_height, targets.len(), |ui, visible| {
                    for index in visible {
                        let target = &sidebar.pages[targets[index]];
                        let label = if target.icon.is_empty() {
                            target.display_title().to_owned()
                        } else {
                            format!(
                                "{}  {}",
                                crate::ui::page_icon_text(&target.icon),
                                target.display_title()
                            )
                        };
                        if ui
                            .add_sized([width, row_height], egui::Button::new(label).truncate())
                            .clicked()
                        {
                            intents.push(Intent::Action(Action::TransferPages {
                                pages: selected_pages.clone(),
                                parent: Some(target.id),
                                position: None,
                                replace_block: None,
                                selected_blocks: Vec::new(),
                                copy: false,
                            }));
                            ui.close_menu();
                        }
                    }
                });
        });
    }
    ui.separator();
    if ui
        .button(RichText::new(format!("Move {count} pages to trash")).color(palette.danger))
        .clicked()
    {
        intents.push(Intent::Action(Action::TrashPages(selected_pages)));
        ui.close_menu();
    }
    ui.separator();
    if ui.button("🎨 Temayı düzenle").clicked() {
        intents.push(Intent::OpenSettingsTheme(ThemeSection::Sidebar));
        ui.close_menu();
    }
}
