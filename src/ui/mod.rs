use crate::ui::menus::PersistentMenuUi;
pub mod assistant_panel;
mod block_clipboard;
pub mod database;
pub mod editor;
pub mod history_preview;
pub mod menus;
pub mod mobile;
mod monochrome_icons;
mod other_icons;
pub(crate) mod page_comments;
pub mod page_properties;
pub mod page_transfer;
pub mod palette;
mod property_names;
pub mod search;
mod selection;
pub mod sidebar;
pub mod text;
pub mod theme;

use crate::domain::model::{Block, PageEdit, PageId};
use crate::worker::Action;
use eframe::egui::{self, Color32, FontId, Response, RichText, Ui, Vec2};

pub enum Intent {
    Open(PageId, Option<usize>),
    OpenPageLink(PageId),
    CopyPageLink(PageId),
    OpenTitle(String),
    OpenInTab(PageId),
    OpenInDialog(PageId),
    ClosePageDialog,
    OpenUrl(String),
    OpenFileExplorer(String),
    DockPage(PageId, u64, DockSide),
    ClosePageTab(PageId),
    Action(Action),
    BlockChanged(Block),
    PageChanged(PageEdit),
    TogglePageWidth(PageId),
    PageTitleChanged(PageId, String),
    SavePageComment {
        page: PageId,
        comment: Option<i64>,
        body: String,
    },
    LoadDocument(PageId),
    LoadDatabase(PageId),
    LoadBlocks {
        page: PageId,
        generation: u64,
        start: usize,
    },
    Search,
    ToggleAssistant,
    FindInPage,
    FindOnPage(PageId),
    ToggleSidebarPin,
    ToggleTheme,
    SetTheme(bool),
    SetBackground(egui::Color32),
    SetAccent(egui::Color32),
    SetFontScale(f32),
    Trash,
    Settings,
    Sync,
    SyncPage(PageId),
    OpenSettingsTheme(ThemeSection),
    SetCustomThemeColor {
        key: CustomColorKey,
        value: Option<egui::Color32>,
    },
    ResetCustomThemeSection(ThemeSection),
    ResetAllCustomTheme,
    Help,
    RetrySave,
    Back,
    Forward,
    Undo,
    Redo,
    PreviewPageHistory {
        page: PageId,
        entry_id: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeSection {
    General,
    Sidebar,
    Editor,
    Header,
    Gallery,
    Board,
    Table,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomColorKey {
    Sidebar,
    Text,
    Muted,
    Border,
    AccentSoft,
    Hover,
    Code,
    GalleryCard,
    GalleryBorder,
    BoardCard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreadcrumbItem {
    pub id: PageId,
    pub title: String,
    pub icon: String,
}

pub fn quiet_button(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let min_size = if mobile::is_mobile(ui.ctx()) {
        Vec2::new(40.0, 40.0)
    } else {
        Vec2::new(28.0, 28.0)
    };
    ui.scope(|ui| {
        let inactive = &mut ui.visuals_mut().widgets.inactive;
        inactive.weak_bg_fill = Color32::TRANSPARENT;
        inactive.bg_stroke = egui::Stroke::NONE;
        ui.add(
            egui::Button::new(RichText::new(text).color(color))
                .frame(true)
                .min_size(min_size),
        )
    })
    .inner
}

pub fn primary_button(text: &str, palette: Palette) -> impl egui::Widget + use<> {
    let label = RichText::new(text).color(palette.primary_text).strong();
    move |ui: &mut Ui| {
        ui.scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            let hover = if palette.primary_text == Color32::from_gray(0x17) {
                palette.accent.lerp_to_gamma(Color32::WHITE, 0.45)
            } else {
                palette.accent.lerp_to_gamma(Color32::BLACK, 0.18)
            };
            widgets.inactive.weak_bg_fill = palette.accent;
            widgets.inactive.bg_stroke = egui::Stroke::NONE;
            widgets.hovered.weak_bg_fill = hover;
            widgets.hovered.bg_stroke = egui::Stroke::NONE;
            widgets.active.weak_bg_fill = palette.accent;
            widgets.active.bg_stroke = egui::Stroke::new(2.0_f32, palette.primary_text);
            let response = ui.add(egui::Button::new(label).frame(true));
            if response.has_focus() {
                ui.painter().rect_stroke(
                    response.rect.expand(2.0),
                    10,
                    egui::Stroke::new(1.0_f32, palette.accent),
                    egui::StrokeKind::Outside,
                );
            }
            response
        })
        .inner
    }
}

pub fn small_label(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(
        RichText::new(text)
            .font(FontId::proportional(11.0))
            .color(color),
    );
}

use crate::ui::palette::Palette;

pub(crate) fn page_icon_text(value: &str) -> &str {
    if value.starts_with(monochrome_icons::PREFIX) {
        monochrome_icons::text(value)
    } else {
        other_icons::text(value)
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum IconTab {
    Color,
    Monochrome,
    Other,
}

pub fn show_icon_picker_content(
    ui: &mut Ui,
    id_salt: &impl std::hash::Hash,
    current_icon: &str,
    selected_icon: &mut Option<String>,
) {
    let mobile = mobile::is_mobile(ui.ctx());
    let screen = ui.ctx().screen_rect();
    if mobile {
        let picker_w = (screen.width() - 36.0).clamp(240.0, 340.0);
        ui.set_min_width(picker_w);
    } else {
        ui.set_min_width(280.0);
    }

    let tab_id = egui::Id::new(("icon-picker-tab", id_salt));
    let mut active_tab = ui
        .ctx()
        .data(|data| data.get_temp::<IconTab>(tab_id))
        .unwrap_or(if current_icon.starts_with(monochrome_icons::PREFIX) {
            IconTab::Monochrome
        } else if current_icon.starts_with("other:") {
            IconTab::Other
        } else {
            IconTab::Color
        });
    let previous_tab = active_tab;

    ui.horizontal(|ui| {
        for (tab, label) in [
            (IconTab::Color, "Renkli"),
            (IconTab::Monochrome, "Renksiz"),
            (IconTab::Other, "Other"),
        ] {
            if ui.selectable_label(active_tab == tab, label).clicked() {
                active_tab = tab;
                ui.ctx().data_mut(|data| data.insert_temp(tab_id, tab));
            }
        }
    });

    ui.add_space(4.0);

    let search_id = egui::Id::new(("icon-picker-search", id_salt));
    let mut query = ui
        .ctx()
        .data(|data| data.get_temp::<String>(search_id))
        .unwrap_or_default();
    let search = ui.add(
        egui::TextEdit::singleline(&mut query)
            .hint_text("İkon ara…")
            .desired_width(f32::INFINITY),
    );
    let query_changed = search.changed();
    let query_clean = query.trim().replace('İ', "i").to_lowercase();
    if query_changed {
        ui.ctx().data_mut(|data| data.insert_temp(search_id, query));
    }

    let group_id = tab_id.with("other-group");
    let mut group = ui
        .ctx()
        .data(|data| data.get_temp::<Option<other_icons::Group>>(group_id))
        .flatten();
    let previous_group = group;
    if active_tab == IconTab::Other {
        ui.horizontal_wrapped(|ui| {
            for (choice, label) in std::iter::once((None, "Tümü")).chain(
                other_icons::Group::ALL
                    .into_iter()
                    .map(|group| (Some(group), group.label())),
            ) {
                if ui.selectable_label(choice == group, label).clicked() {
                    group = choice;
                    ui.ctx().data_mut(|data| data.insert_temp(group_id, group));
                }
            }
        });
    }

    let matching_icons: Vec<(&str, &str)> = match active_tab {
        IconTab::Other => other_icons::all()
            .filter(|icon| {
                group.is_none_or(|group| icon.group == group)
                    && (query_clean.is_empty() || icon.matches(&query_clean))
            })
            .map(|icon| (icon.name, icon.value))
            .collect(),
        IconTab::Color | IconTab::Monochrome => {
            let icons = if active_tab == IconTab::Color {
                crate::config::COLOR_ICONS
            } else {
                crate::config::MONOCHROME_ICONS
            };
            icons
                .iter()
                .copied()
                .filter(|(name, icon)| matches_icon(name, icon, &query_clean))
                .collect()
        }
    };

    if matching_icons.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("İkon bulunamadı").color(ui.visuals().weak_text_color()));
    } else {
        let btn_size = if mobile { 40.0 } else { 30.0 };
        let img_size = if mobile { 26.0 } else { 22.0 };
        let gap = if mobile { 4.0 } else { 3.0 };
        let columns = (((ui.available_width() + gap) / (btn_size + gap)) as usize)
            .clamp(1, if mobile { 6 } else { 8 });
        let icon_font_size = match (active_tab, mobile) {
            (IconTab::Monochrome, true) => 20.0,
            (IconTab::Monochrome, false) => 17.0,
            (_, true) => 22.0,
            (_, false) => 19.0,
        };
        let max_scroll_h = if mobile {
            (screen.height() * 0.45).clamp(180.0, 300.0)
        } else {
            280.0
        };
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("icon-picker-results", id_salt, active_tab))
            .max_height(max_scroll_h)
            .auto_shrink([false, false]);
        if query_changed || previous_tab != active_tab || previous_group != group {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            scroll.show_rows(
                ui,
                btn_size,
                matching_icons.len().div_ceil(columns),
                |ui, rows| {
                    for row in rows {
                        ui.horizontal(|ui| {
                            let start = row * columns;
                            let end = (start + columns).min(matching_icons.len());
                            for &(name, icon) in &matching_icons[start..end] {
                                let image = (active_tab != IconTab::Monochrome)
                                    .then(|| emoji_image_source(icon))
                                    .flatten();
                                let button = if let Some(source) = image {
                                    egui::Button::image(
                                        egui::Image::new(source)
                                            .fit_to_exact_size(egui::vec2(img_size, img_size)),
                                    )
                                } else {
                                    let mut text =
                                        RichText::new(page_icon_text(icon)).size(icon_font_size);
                                    if let Some(color) = other_icons::color(ui, icon) {
                                        text = text.color(color);
                                    }
                                    egui::Button::new(text)
                                };
                                let response = ui.add_sized(
                                    [btn_size, btn_size],
                                    button.selected(icon == current_icon),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        name,
                                    )
                                });
                                if response.on_hover_text(name).clicked() {
                                    *selected_icon = Some(icon.to_owned());
                                    ui.ctx().data_mut(|data| data.remove::<String>(search_id));
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                },
            );
        });
    }

    if !current_icon.is_empty() {
        ui.add_space(4.0);
        ui.separator();
        if ui
            .button(
                RichText::new("🗑  İkonu kaldır")
                    .size(12.0)
                    .color(ui.visuals().error_fg_color),
            )
            .clicked()
        {
            *selected_icon = Some(String::new());
            ui.ctx().data_mut(|data| {
                data.insert_temp(search_id, String::new());
            });
            ui.close_menu();
        }
    }

    if search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        ui.close_menu();
    }
}

fn matches_icon(name: &str, icon: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let name = name.replace('İ', "i").to_lowercase();
    query
        .split_whitespace()
        .all(|part| name.contains(part) || icon.contains(part))
}

pub fn emoji_image_source(emoji: &str) -> Option<egui::ImageSource<'static>> {
    let emoji = emoji.trim();
    if emoji.starts_with(monochrome_icons::PREFIX) {
        return None;
    }
    let clean = other_icons::emoji(emoji)?;
    if clean.is_empty() {
        return None;
    }
    if let Some(svg) = twemoji_assets::svg::SvgTwemojiAsset::from_emoji(clean) {
        return Some(egui::ImageSource::Bytes {
            uri: format!("bytes://twemoji/{clean}.svg").into(),
            bytes: egui::load::Bytes::Static(svg.as_bytes()),
        });
    }
    let without_vs = clean.replace('\u{fe0f}', "");
    if let Some(svg) = twemoji_assets::svg::SvgTwemojiAsset::from_emoji(&without_vs) {
        return Some(egui::ImageSource::Bytes {
            uri: format!("bytes://twemoji/{without_vs}.svg").into(),
            bytes: egui::load::Bytes::Static(svg.as_bytes()),
        });
    }
    let with_vs = format!("{clean}\u{fe0f}");
    if let Some(svg) = twemoji_assets::svg::SvgTwemojiAsset::from_emoji(&with_vs) {
        return Some(egui::ImageSource::Bytes {
            uri: format!("bytes://twemoji/{clean}_vs.svg").into(),
            bytes: egui::load::Bytes::Static(svg.as_bytes()),
        });
    }
    None
}

pub(crate) fn page_title_icon_picker_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current_icon: &str,
    font_size: f32,
    color: Color32,
) -> Option<String> {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.bg_stroke = egui::Stroke::NONE;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            state.weak_bg_fill = Color32::TRANSPARENT;
        }
        icon_picker_button(ui, id_salt, current_icon, font_size, Some(color))
    })
    .inner
}

pub fn icon_picker_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    current_icon: &str,
    font_size: f32,
    color: Option<Color32>,
) -> Option<String> {
    let mut selected_icon = None;
    let button_text = if current_icon.is_empty() {
        "▤"
    } else {
        current_icon
    };
    if let Some(source) = emoji_image_source(button_text) {
        let img = egui::Image::new(source).fit_to_exact_size(egui::vec2(font_size, font_size));
        ui.persistent_menu_image_button(img, |ui| {
            show_icon_picker_content(ui, &id_salt, current_icon, &mut selected_icon);
        });
    } else {
        let mut text = RichText::new(page_icon_text(button_text)).size(font_size);
        if let Some(icon_color) = other_icons::color(ui, button_text)
            .or(color.filter(|_| !crate::config::is_color_icon(button_text)))
        {
            text = text.color(icon_color);
        }
        ui.persistent_menu_button(text, |ui| {
            show_icon_picker_content(ui, &id_salt, current_icon, &mut selected_icon);
        });
    }
    selected_icon
}

pub fn add_icon_picker_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    palette: Palette,
) -> (Option<String>, bool, bool) {
    let mut selected_icon = None;
    let text = RichText::new("☺  İkon ekle")
        .size(12.5)
        .color(palette.muted);

    let menu_resp = ui.persistent_menu_button(text, |ui| {
        show_icon_picker_content(ui, &id_salt, "", &mut selected_icon);
    });
    let is_open = menu_resp.inner.is_some();
    let hovered = menu_resp.response.hovered();
    (selected_icon, is_open, hovered)
}
