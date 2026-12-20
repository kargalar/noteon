use crate::ui::menus::{PersistentContextMenu, PersistentMenuUi};
use eframe::egui::{self, Color32, FontId, RichText, Stroke, Ui, vec2};

use crate::domain::model::{PageId, PageProperty, PropertyOption};
use crate::ui::{Intent, palette::Palette};
use crate::worker::Action;

use super::appearance::{
    option_base_color, option_pill_colors, resolve_option_color, show_color_palette_grid,
};
use super::set_value;

pub struct OptionSearchState {
    pub query: String,
    pub enter_pressed: bool,
    pub escape_pressed: bool,
    pub response: egui::Response,
}

pub fn show_option_search_input(
    ui: &mut Ui,
    state_id: egui::Id,
    width: f32,
) -> OptionSearchState {
    let query_id = state_id.with("query");
    let focused_id = state_id.with("auto-focused");
    let mut query = ui
        .ctx()
        .data(|d| d.get_temp::<String>(query_id))
        .unwrap_or_default();
    let already_focused = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(focused_id))
        .unwrap_or(false);

    let response = ui.add(
        egui::TextEdit::singleline(&mut query)
            .id(state_id.with("input"))
            .hint_text("Search or create…")
            .desired_width(width),
    );
    if !already_focused {
        response.request_focus();
        ui.ctx().data_mut(|d| d.insert_temp(focused_id, true));
    }
    if response.changed() {
        ui.ctx().data_mut(|d| d.insert_temp(query_id, query.clone()));
    }
    let enter_pressed = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let escape_pressed = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));

    OptionSearchState {
        query,
        enter_pressed,
        escape_pressed,
        response,
    }
}

pub fn reset_option_search_state(ctx: &egui::Context, state_id: egui::Id) {
    ctx.data_mut(|d| {
        d.remove::<String>(state_id.with("query"));
        d.remove::<bool>(state_id.with("auto-focused"));
    });
}

pub fn clear_option_search_query(ctx: &egui::Context, state_id: egui::Id) {
    ctx.data_mut(|d| {
        d.remove::<String>(state_id.with("query"));
    });
}

pub fn filter_options<'a>(
    options: &'a [PropertyOption],
    query: &str,
) -> (Vec<&'a PropertyOption>, Option<&'a PropertyOption>) {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (options.iter().collect(), None);
    }
    let query_lower = trimmed.to_lowercase();
    let mut matching = Vec::new();
    let mut exact = None;
    for option in options {
        let name_lower = option.name.to_lowercase();
        if name_lower == query_lower && exact.is_none() {
            exact = Some(option);
        }
        if name_lower.contains(&query_lower) {
            matching.push(option);
        }
    }
    (matching, exact)
}

pub(super) fn show_single_option_editor(
    ui: &mut Ui,
    page: PageId,
    property: &PageProperty,
    _busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let is_empty = property.value.is_empty();
    let current_color = resolve_option_color(property.option_color(&property.value));
    let (pill_bg, pill_border, pill_text) = if is_empty {
        (Color32::TRANSPARENT, Color32::TRANSPARENT, palette.muted)
    } else {
        option_pill_colors(palette, &property.kind, &property.value, current_color)
    };
    let display_label = if is_empty {
        "Empty".to_owned()
    } else if property.kind == "status" {
        format!("●  {}", property.value)
    } else {
        property.value.clone()
    };
    let search_id = ui.id().with(("page-prop-single-search", page, property.id));

    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(8.0, 3.0);
        ui.style_mut().visuals.widgets.inactive.weak_bg_fill = pill_bg;
        ui.style_mut().visuals.widgets.inactive.bg_fill = pill_bg;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = if is_empty {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, pill_border)
        };
        let menu_resp = ui.persistent_menu_button(
            RichText::new(display_label)
                .font(FontId::proportional(12.5))
                .color(pill_text),
            |ui| {
                let mobile = crate::ui::mobile::is_mobile(ui.ctx());
                let min_w = if mobile {
                    (ui.ctx().screen_rect().width() - 48.0).clamp(190.0, 270.0)
                } else {
                    215.0
                };
                ui.set_min_width(min_w);

                let search = show_option_search_input(ui, search_id, (min_w - 16.0).max(120.0));
                if search.escape_pressed {
                    reset_option_search_state(ui.ctx(), search_id);
                    ui.close_menu();
                    return;
                }
                let trimmed = search.query.trim();
                let (matching, exact) = filter_options(&property.options, trimmed);

                let create_and_select = |intents: &mut Vec<Intent>, name: String| {
                    let mut opts = property.options.clone();
                    if !opts.iter().any(|o| o.name == name) {
                        opts.push(PropertyOption::new(&name));
                        intents.push(Intent::Action(Action::SetPagePropertyOptions {
                            page,
                            property: property.id,
                            options: opts,
                        }));
                    }
                    set_value(intents, page, property.id, name);
                };

                if search.enter_pressed && !trimmed.is_empty() {
                    if let Some(target) = exact.or_else(|| matching.first().copied()) {
                        set_value(intents, page, property.id, target.name.clone());
                    } else {
                        create_and_select(intents, trimmed.to_owned());
                    }
                    reset_option_search_state(ui.ctx(), search_id);
                    ui.close_menu();
                    return;
                }

                ui.add_space(2.0);
                if trimmed.is_empty()
                    && !is_empty
                    && ui
                        .selectable_label(false, RichText::new("—  Clear").color(palette.muted))
                        .clicked()
                {
                    set_value(intents, page, property.id, String::new());
                    reset_option_search_state(ui.ctx(), search_id);
                    ui.close_menu();
                }

                if property.options.is_empty() && trimmed.is_empty() {
                    ui.label(
                        RichText::new("No options yet. Type to create one.")
                            .small()
                            .italics()
                            .color(palette.muted),
                    );
                }

                for (idx, option) in matching.iter().enumerate() {
                    ui.push_id(("single-opt-item", idx, &option.name), |ui| {
                        let selected = property.value == option.name;
                        let opt_color = resolve_option_color(option.color.as_deref());
                        let (_, _, opt_text_col) =
                            option_pill_colors(palette, &property.kind, &option.name, opt_color);
                        let dot_color =
                            option_base_color(palette, &property.kind, &option.name, opt_color);
                        ui.horizontal(|ui| {
                            ui.persistent_menu_button(
                                RichText::new("●")
                                    .font(FontId::proportional(13.0))
                                    .color(dot_color),
                                |ui| {
                                    show_color_palette_grid(ui, palette, opt_color, |new_color| {
                                        let mut opts = property.options.clone();
                                        if let Some(target) =
                                            opts.iter_mut().find(|o| o.name == option.name)
                                        {
                                            target.color = new_color;
                                            intents.push(Intent::Action(
                                                Action::SetPagePropertyOptions {
                                                    page,
                                                    property: property.id,
                                                    options: opts,
                                                },
                                            ));
                                        }
                                    });
                                },
                            )
                            .response
                            .on_hover_text("Change color");

                            let item_text = if property.kind == "status" {
                                format!("●  {}", option.name)
                            } else {
                                option.name.clone()
                            };
                            if ui
                                .selectable_label(
                                    selected,
                                    RichText::new(item_text).color(opt_text_col),
                                )
                                .clicked()
                            {
                                set_value(intents, page, property.id, option.name.clone());
                                reset_option_search_state(ui.ctx(), search_id);
                                ui.close_menu();
                            }

                            if !mobile {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("✕")
                                                        .font(FontId::proportional(11.0))
                                                        .color(palette.danger),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text(format!(
                                                "Delete '{}' option",
                                                option.name
                                            ))
                                            .clicked()
                                        {
                                            intents.push(Intent::Action(
                                                Action::RemovePagePropertyOption {
                                                    page,
                                                    property: property.id,
                                                    option: option.name.clone(),
                                                },
                                            ));
                                        }
                                    },
                                );
                            }
                        });
                    });
                }

                if !trimmed.is_empty() && exact.is_none() {
                    if !matching.is_empty() {
                        ui.separator();
                    }
                    if ui
                        .selectable_label(
                            false,
                            RichText::new(format!("+ Create \"{trimmed}\""))
                                .color(palette.accent),
                        )
                        .clicked()
                    {
                        create_and_select(intents, trimmed.to_owned());
                        reset_option_search_state(ui.ctx(), search_id);
                        ui.close_menu();
                    }
                }
            },
        );
        if menu_resp.inner.is_none() {
            reset_option_search_state(ui.ctx(), search_id);
        }
    });
}

pub(super) fn show_multi_option_editor(
    ui: &mut Ui,
    page: PageId,
    property: &PageProperty,
    available_width: f32,
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let selected: Vec<String> = property
        .value
        .split('|')
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect();
    let search_id = ui.id().with(("page-prop-multi-search", page, property.id));

    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(available_width);
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        ui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::NONE;
        ui.style_mut().visuals.widgets.active.bg_stroke = Stroke::NONE;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;

        for (idx, item) in selected.iter().enumerate() {
            ui.push_id(("multi-pill", idx), |ui| {
                let item_color = resolve_option_color(property.option_color(item));
                let (pill_bg, _pill_border, pill_text) =
                    option_pill_colors(palette, "multi-select", item, item_color);
                let pill_btn = egui::Button::new(
                    RichText::new(format!("{item}  ✕"))
                        .font(FontId::proportional(12.0))
                        .color(pill_text),
                )
                .fill(pill_bg)
                .stroke(Stroke::NONE)
                .corner_radius(4);

                let resp = ui.add_enabled(!busy, pill_btn).on_hover_text(format!(
                    "Click to remove '{item}' · Right-click to change color"
                ));
                if resp.clicked() {
                    let mut updated = selected.clone();
                    updated.retain(|candidate| candidate != item);
                    set_value(intents, page, property.id, updated.join("|"));
                }
                resp.persistent_context_menu(|ui| {
                    show_color_palette_grid(ui, palette, item_color, |new_color| {
                        let mut opts = property.options.clone();
                        if let Some(target) = opts.iter_mut().find(|o| o.name == *item) {
                            target.color = new_color;
                            intents.push(Intent::Action(Action::SetPagePropertyOptions {
                                page,
                                property: property.id,
                                options: opts,
                            }));
                        }
                    });
                });
            });
        }

        let trigger_label = if selected.is_empty() {
            "+ Add option"
        } else {
            "+ Add"
        };
        ui.scope(|ui| {
            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.style_mut().visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
            ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
            ui.spacing_mut().button_padding = vec2(6.0, 2.0);
            let menu_resp = ui.persistent_menu_button(
                RichText::new(trigger_label)
                    .font(FontId::proportional(12.0))
                    .color(palette.muted),
                |ui| {
                    let min_w = 230.0;
                    ui.set_min_width(min_w);

                    let search = show_option_search_input(ui, search_id, (min_w - 16.0).max(120.0));
                    if search.escape_pressed {
                        reset_option_search_state(ui.ctx(), search_id);
                        ui.close_menu();
                        return;
                    }
                    let trimmed = search.query.trim();
                    let (matching, exact) = filter_options(&property.options, trimmed);

                    let create_and_add = |intents: &mut Vec<Intent>, name: String| {
                        let mut opts = property.options.clone();
                        if !opts.iter().any(|o| o.name == name) {
                            opts.push(PropertyOption::new(&name));
                            intents.push(Intent::Action(Action::SetPagePropertyOptions {
                                page,
                                property: property.id,
                                options: opts,
                            }));
                        }
                        let mut updated = selected.clone();
                        if !updated.contains(&name) {
                            updated.push(name);
                        }
                        set_value(intents, page, property.id, updated.join("|"));
                    };

                    if search.enter_pressed && !trimmed.is_empty() {
                        if let Some(target) = exact.or_else(|| matching.first().copied()) {
                            let mut updated = selected.clone();
                            if updated.contains(&target.name) {
                                updated.retain(|value| value != &target.name);
                            } else {
                                updated.push(target.name.clone());
                            }
                            set_value(intents, page, property.id, updated.join("|"));
                        } else {
                            create_and_add(intents, trimmed.to_owned());
                        }
                        clear_option_search_query(ui.ctx(), search_id);
                        search.response.request_focus();
                        return;
                    }

                    ui.add_space(2.0);
                    if trimmed.is_empty()
                        && !selected.is_empty()
                        && ui
                            .button(RichText::new("Clear all").small().color(palette.muted))
                            .clicked()
                    {
                        set_value(intents, page, property.id, String::new());
                        reset_option_search_state(ui.ctx(), search_id);
                        ui.close_menu();
                    }
                    if property.options.is_empty() && trimmed.is_empty() {
                        ui.label(
                            RichText::new("No options yet. Type to create one.")
                                .small()
                                .italics()
                                .color(palette.muted),
                        );
                    }
                    for (idx, option) in matching.iter().enumerate() {
                        ui.push_id(("multi-opt-item", idx, &option.name), |ui| {
                            let mut checked = selected.contains(&option.name);
                            let opt_color = resolve_option_color(option.color.as_deref());
                            let dot_color =
                                option_base_color(palette, "multi-select", &option.name, opt_color);
                            ui.horizontal(|ui| {
                                ui.persistent_menu_button(
                                    RichText::new("●")
                                        .font(FontId::proportional(13.0))
                                        .color(dot_color),
                                    |ui| {
                                        show_color_palette_grid(
                                            ui,
                                            palette,
                                            opt_color,
                                            |new_color| {
                                                let mut opts = property.options.clone();
                                                if let Some(target) =
                                                    opts.iter_mut().find(|o| o.name == option.name)
                                                {
                                                    target.color = new_color;
                                                    intents.push(Intent::Action(
                                                        Action::SetPagePropertyOptions {
                                                            page,
                                                            property: property.id,
                                                            options: opts,
                                                        },
                                                    ));
                                                }
                                            },
                                        );
                                    },
                                )
                                .response
                                .on_hover_text("Change color");

                                if ui.checkbox(&mut checked, &option.name).changed() {
                                    let mut updated = selected.clone();
                                    if checked {
                                        if !updated.contains(&option.name) {
                                            updated.push(option.name.clone());
                                        }
                                    } else {
                                        updated.retain(|value| value != &option.name);
                                    }
                                    set_value(intents, page, property.id, updated.join("|"));
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("✕")
                                                        .font(FontId::proportional(11.0))
                                                        .color(palette.danger),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text(format!(
                                                "Delete '{}' option",
                                                option.name
                                            ))
                                            .clicked()
                                        {
                                            intents.push(Intent::Action(
                                                Action::RemovePagePropertyOption {
                                                    page,
                                                    property: property.id,
                                                    option: option.name.clone(),
                                                },
                                            ));
                                        }
                                    },
                                );
                            });
                        });
                    }
                    if !trimmed.is_empty() && exact.is_none() {
                        if !matching.is_empty() {
                            ui.separator();
                        }
                        if ui
                            .selectable_label(
                                false,
                                RichText::new(format!("+ Create \"{trimmed}\""))
                                    .color(palette.accent),
                            )
                            .clicked()
                        {
                            create_and_add(intents, trimmed.to_owned());
                            clear_option_search_query(ui.ctx(), search_id);
                            search.response.request_focus();
                        }
                    }
                },
            );
            if menu_resp.inner.is_none() {
                reset_option_search_state(ui.ctx(), search_id);
            }
        });
    });
}
