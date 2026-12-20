use crate::ui::menus::{PersistentContextMenu, PersistentMenuUi};

use eframe::egui::{self, Color32, FontId, RichText, Ui};

use crate::domain::model::{DatabaseData, DatabaseProperty, DatabaseRow, PropertyOption};
use crate::ui::page_properties::{
    clear_option_search_query, filter_options, option_base_color, option_pill_colors,
    property_icon, reset_option_search_state, resolve_option_color, show_color_palette_grid,
    show_option_search_input,
};
use crate::worker::Action;

use crate::ui::{Intent, palette::Palette};

use super::Drafts;
use super::property_menu::show_property_edit_menu;
use super::property_value::{PropertyEditorStyle, property_editor};

pub struct RecordPropertiesTarget {
    pub page_id: i64,
    pub indent: f32,
    pub max_width: f32,
}

fn render_record_multi_select_chips(
    ui: &mut Ui,
    row: &DatabaseRow,
    property: &DatabaseProperty,
    style: PropertyEditorStyle,
    intents: &mut Vec<Intent>,
) {
    let PropertyEditorStyle {
        width: available_width,
        busy,
        palette,
    } = style;
    let value = row.values.get(&property.id).cloned().unwrap_or_default();
    let selected: Vec<String> = value
        .split('|')
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect();

    let record_id = row.page.id;
    let prop_id = property.id;

    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(available_width);
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        ui.style_mut().visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
        ui.style_mut().visuals.widgets.active.bg_stroke = egui::Stroke::NONE;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;

        for (idx, item) in selected.iter().enumerate() {
            ui.push_id(("rec-multi-pill", idx), |ui| {
                let item_color = resolve_option_color(property.option_color(item));
                let (pill_bg, _pill_border, pill_text) =
                    option_pill_colors(palette, "multi-select", item, item_color);
                let pill_btn = egui::Button::new(
                    RichText::new(format!("{item}  ✕"))
                        .font(FontId::proportional(12.0))
                        .color(pill_text),
                )
                .fill(pill_bg)
                .stroke(egui::Stroke::NONE)
                .corner_radius(4);

                let resp = ui.add_enabled(!busy, pill_btn).on_hover_text(format!(
                    "Click to remove '{item}' · Right-click to change color"
                ));
                if resp.clicked() {
                    let mut updated = selected.clone();
                    updated.retain(|candidate| candidate != item);
                    intents.push(Intent::Action(Action::SetDatabaseProperty {
                        page: record_id,
                        property: prop_id,
                        value: updated.join("|"),
                    }));
                }
                resp.persistent_context_menu(|ui| {
                    show_color_palette_grid(ui, palette, item_color, |new_color| {
                        let mut opts = property.options.clone();
                        if let Some(target) = opts.iter_mut().find(|o| o.name == *item) {
                            target.color = new_color;
                            intents.push(Intent::Action(Action::SetDatabasePropertyOptions {
                                property: prop_id,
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
        let search_id = ui
            .id()
            .with(("db-prop-multi-search", record_id, prop_id));
        ui.scope(|ui| {
            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.style_mut().visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
            ui.style_mut().visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
            ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
            let menu_resp = ui.persistent_menu_button(
                RichText::new(trigger_label)
                    .font(FontId::proportional(12.0))
                    .color(palette.muted),
                |ui| {
                    let min_w = 230.0;
                    ui.set_min_width(min_w);

                    let search =
                        show_option_search_input(ui, search_id, (min_w - 16.0).max(120.0));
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
                            intents.push(Intent::Action(Action::SetDatabasePropertyOptions {
                                property: prop_id,
                                options: opts,
                            }));
                        }
                        let mut updated = selected.clone();
                        if !updated.contains(&name) {
                            updated.push(name);
                        }
                        intents.push(Intent::Action(Action::SetDatabaseProperty {
                            page: record_id,
                            property: prop_id,
                            value: updated.join("|"),
                        }));
                    };

                    if search.enter_pressed && !trimmed.is_empty() {
                        if let Some(target) = exact.or_else(|| matching.first().copied()) {
                            let mut updated = selected.clone();
                            if updated.contains(&target.name) {
                                updated.retain(|value| value != &target.name);
                            } else {
                                updated.push(target.name.clone());
                            }
                            intents.push(Intent::Action(Action::SetDatabaseProperty {
                                page: record_id,
                                property: prop_id,
                                value: updated.join("|"),
                            }));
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
                        intents.push(Intent::Action(Action::SetDatabaseProperty {
                            page: record_id,
                            property: prop_id,
                            value: String::new(),
                        }));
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
                        ui.push_id(("rec-multi-opt-item", idx, &option.name), |ui| {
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
                                                        Action::SetDatabasePropertyOptions {
                                                            property: prop_id,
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
                                    intents.push(Intent::Action(Action::SetDatabaseProperty {
                                        page: record_id,
                                        property: prop_id,
                                        value: updated.join("|"),
                                    }));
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
                                                Action::RemoveDatabasePropertyOption {
                                                    property: prop_id,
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

#[expect(
    clippy::too_many_arguments,
    reason = "Preserve the public record properties API"
)]
pub fn show_record_property_rows(
    ui: &mut Ui,
    data: &DatabaseData,
    page_id: i64,
    section_width: f32,
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
) {
    let Some(row) = data.rows.iter().find(|row| row.page.id == page_id) else {
        return;
    };
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    if mobile || section_width < 360.0 {
        let (label_w, value_w) = crate::ui::page_properties::mobile_column_widths(section_width);
        for property in &data.properties {
            let icon = property_icon(&property.kind);
            let row_resp = egui::Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(egui::Margin::symmetric(4, 2))
                .show(ui, |ui| {
                    ui.set_min_width((section_width - 8.0).max(120.0));
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 3.0);
                    ui.push_id(("rec-prop-row-scope", page_id, property.id), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.allocate_ui_with_layout(
                                egui::vec2(label_w, 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(label_w);
                                    ui.scope(|ui| {
                                        ui.style_mut().wrap_mode =
                                            Some(egui::TextWrapMode::Truncate);
                                        ui.style_mut().visuals.widgets.inactive.weak_bg_fill =
                                            Color32::TRANSPARENT;
                                        ui.style_mut().visuals.widgets.inactive.bg_fill =
                                            Color32::TRANSPARENT;
                                        ui.style_mut().visuals.widgets.inactive.bg_stroke =
                                            egui::Stroke::NONE;
                                        ui.spacing_mut().button_padding = egui::vec2(2.0, 3.0);
                                        ui.persistent_menu_button(
                                            RichText::new(format!("{icon}  {}", property.name))
                                                .font(FontId::proportional(12.5))
                                                .color(palette.muted),
                                            |ui| {
                                                show_property_edit_menu(
                                                    ui, property, busy, palette, intents, drafts,
                                                );
                                            },
                                        );
                                    });
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(value_w, 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let style = PropertyEditorStyle {
                                        width: value_w,
                                        busy,
                                        palette,
                                    };
                                    if property.kind == "multi-select" {
                                        render_record_multi_select_chips(
                                            ui, row, property, style, intents,
                                        );
                                    } else {
                                        property_editor(
                                            ui,
                                            row,
                                            property,
                                            style,
                                            intents,
                                            drafts.values,
                                        );
                                    }
                                },
                            );
                        });
                    });
                });
            let r = row_resp.response.rect;
            ui.painter().line_segment(
                [
                    egui::pos2(r.left() + 4.0, r.bottom()),
                    egui::pos2(r.right() - 4.0, r.bottom()),
                ],
                egui::Stroke::new(1.0_f32, palette.border.linear_multiply(0.35)),
            );
            ui.add_space(2.0);
        }
        return;
    }
    let label_w = crate::ui::page_properties::LABEL_COLUMN_WIDTH;
    let value_w = (section_width - label_w - 28.0).max(120.0);

    for property in &data.properties {
        let row_id = ui.id().with(("rec-prop-row", page_id, property.id));
        let is_hovered = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(row_id))
            .unwrap_or(false);
        let row_bg = if is_hovered {
            palette.hover.linear_multiply(0.55)
        } else {
            Color32::TRANSPARENT
        };

        let frame_resp = egui::Frame::new()
            .fill(Color32::TRANSPARENT)
            .inner_margin(egui::Margin::symmetric(0, 1))
            .show(ui, |ui| {
                ui.set_min_width(section_width - 12.0);
                ui.push_id(("rec-prop-row-scope", page_id, property.id), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        // Left container: Record Property Header
                        egui::Frame::new()
                            .fill(row_bg)
                            .corner_radius(5)
                            .inner_margin(egui::Margin::symmetric(6, 3))
                            .show(ui, |ui| {
                                let icon = property_icon(&property.kind);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(label_w - 12.0, 24.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.scope(|ui| {
                                            ui.style_mut().visuals.widgets.inactive.weak_bg_fill =
                                                Color32::TRANSPARENT;
                                            ui.style_mut().visuals.widgets.inactive.bg_fill =
                                                Color32::TRANSPARENT;
                                            ui.style_mut().visuals.widgets.inactive.bg_stroke =
                                                egui::Stroke::NONE;
                                            ui.spacing_mut().button_padding = egui::vec2(4.0, 3.0);

                                            let menu_resp = ui.persistent_menu_button(
                                                RichText::new(format!("{icon}   {}", property.name))
                                                    .font(FontId::proportional(13.0))
                                                    .color(if is_hovered {
                                                        palette.text
                                                    } else {
                                                        palette.muted
                                                    }),
                                                |ui| {
                                                    show_property_edit_menu(
                                                        ui, property, busy, palette, intents,
                                                        drafts,
                                                    );
                                                },
                                            );
                                            menu_resp
                                                .response
                                                .on_hover_text(format!(
                                                    "{} ({}) · Click or right-click to edit property",
                                                    property.name,
                                                    crate::ui::page_properties::type_label(&property.kind)
                                                ))
                                                .persistent_context_menu(|ui| {
                                                    show_property_edit_menu(
                                                        ui, property, busy, palette, intents,
                                                        drafts,
                                                    );
                                                });
                                        });
                                    },
                                );
                            });

                        // Right container: Record Property Value
                        egui::Frame::new()
                            .fill(row_bg)
                            .corner_radius(5)
                            .inner_margin(egui::Margin::symmetric(6, 3))
                            .show(ui, |ui| {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(value_w - 12.0, 24.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let style = PropertyEditorStyle { width: value_w - 12.0, busy, palette };
                                        if property.kind == "multi-select" {
                                            render_record_multi_select_chips(
                                                ui,
                                                row,
                                                property,
                                                style,
                                                intents,
                                            );
                                        } else {
                                            property_editor(
                                                ui,
                                                row,
                                                property,
                                                style,
                                                intents,
                                                drafts.values,
                                            );
                                        }
                                    },
                                );
                            });
                    });
                });
            });

        let hovered_now = ui.rect_contains_pointer(frame_resp.response.rect);
        if hovered_now != is_hovered {
            ui.ctx().request_repaint();
        }
        ui.ctx().data_mut(|d| d.insert_temp(row_id, hovered_now));
    }
}

#[allow(dead_code)]
pub fn show_record_properties(
    ui: &mut Ui,
    data: &DatabaseData,
    target: RecordPropertiesTarget,
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
    drafts: &mut Drafts<'_>,
) {
    let RecordPropertiesTarget {
        page_id,
        indent,
        max_width,
    } = target;
    let section_width = if crate::ui::mobile::is_mobile(ui.ctx()) {
        max_width.clamp(160.0, 680.0)
    } else {
        max_width.clamp(300.0, 680.0)
    };
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.vertical(|ui| {
            ui.set_max_width(section_width);
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
            show_record_property_rows(
                ui,
                data,
                page_id,
                section_width,
                busy,
                palette,
                intents,
                drafts,
            );
        });
    });
}
