use crate::ui::menus::PersistentMenuUi;
use chrono::{Datelike, Duration, Local, NaiveDate};
use eframe::egui::{self, Color32, FontId, RichText, Stroke, Ui, vec2};

use crate::domain::model::{PageId, PageProperty};
use crate::ui::{Intent, palette::Palette};

use super::set_value;

pub(super) fn show_date_editor(
    ui: &mut Ui,
    page: PageId,
    property: &PageProperty,
    _busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let has_date = !property.value.is_empty();
    let pill_bg = if has_date {
        palette.accent_soft
    } else {
        Color32::TRANSPARENT
    };
    let btn_label = if has_date {
        format!("📅  {}", format_iso_date_pretty(&property.value))
    } else {
        "📅  Empty".to_owned()
    };

    ui.scope(|ui| {
        ui.style_mut().visuals.widgets.inactive.weak_bg_fill = pill_bg;
        ui.style_mut().visuals.widgets.inactive.bg_fill = pill_bg;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = if has_date {
            Stroke::new(1.0_f32, palette.accent.linear_multiply(0.3))
        } else {
            Stroke::NONE
        };
        ui.spacing_mut().button_padding = vec2(8.0, 3.0);

        let cal_salt = ("page-prop-cal", page, property.id);
        let menu_resp = ui.persistent_menu_button(
            RichText::new(btn_label)
                .font(FontId::proportional(12.5))
                .color(if has_date {
                    palette.text
                } else {
                    palette.muted
                }),
            |ui| {
                if let Some(chosen) =
                    show_date_picker_popup(ui, cal_salt, &property.value, palette)
                {
                    set_value(intents, page, property.id, chosen);
                    reset_date_picker_state(ui.ctx(), cal_salt);
                    ui.close_menu();
                }
            },
        );
        if menu_resp.inner.is_none() {
            reset_date_picker_state(ui.ctx(), cal_salt);
        }
        menu_resp
            .response
            .on_hover_text("Click to select or type a date");
    });
}

pub fn reset_date_picker_state(ctx: &egui::Context, id_salt: impl std::hash::Hash + Copy) {
    let base = egui::Id::new(("date-picker-state", id_salt));
    ctx.data_mut(|d| {
        d.remove::<String>(base.with("draft"));
        d.remove::<bool>(base.with("auto-focused"));
        d.remove::<bool>(base.with("invalid"));
        d.remove::<(i32, u32)>(base.with("nav-ym"));
    });
}

pub fn parse_manual_date(input: &str, today: NaiveDate) -> Option<NaiveDate> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Pure digits: YYYYMMDD, DDMMYYYY, or DDMMYY
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        if trimmed.len() == 8 {
            let first4: i32 = trimmed[0..4].parse().ok()?;
            if (1900..=2100).contains(&first4) {
                let m: u32 = trimmed[4..6].parse().ok()?;
                let d: u32 = trimmed[6..8].parse().ok()?;
                if let Some(date) = NaiveDate::from_ymd_opt(first4, m, d) {
                    return Some(date);
                }
            }
            let d: u32 = trimmed[0..2].parse().ok()?;
            let m: u32 = trimmed[2..4].parse().ok()?;
            let y: i32 = trimmed[4..8].parse().ok()?;
            return NaiveDate::from_ymd_opt(y, m, d);
        }
        if trimmed.len() == 6 {
            let d: u32 = trimmed[0..2].parse().ok()?;
            let m: u32 = trimmed[2..4].parse().ok()?;
            let yy: i32 = trimmed[4..6].parse().ok()?;
            let y = 2000 + yy;
            return NaiveDate::from_ymd_opt(y, m, d);
        }
        return None;
    }

    // Separated by '.', '/', '-', or whitespace
    let parts: Vec<&str> = trimmed
        .split(['.', '/', '-', ' '])
        .filter(|part| !part.is_empty())
        .collect();
    match parts.as_slice() {
        [a, b, c] => {
            if a.len() == 4 {
                // YYYY-MM-DD / YYYY.MM.DD / YYYY/MM/DD
                let y: i32 = a.parse().ok()?;
                let m: u32 = b.parse().ok()?;
                let d: u32 = c.parse().ok()?;
                NaiveDate::from_ymd_opt(y, m, d)
            } else {
                // DD.MM.YYYY / DD/MM/YYYY / DD-MM-YYYY / DD.MM.YY
                let d: u32 = a.parse().ok()?;
                let m: u32 = b.parse().ok()?;
                let raw_y: i32 = c.parse().ok()?;
                let y = if c.len() <= 2 { 2000 + raw_y } else { raw_y };
                NaiveDate::from_ymd_opt(y, m, d)
            }
        }
        [a, b] => {
            // DD.MM / DD/MM -> current year
            let d: u32 = a.parse().ok()?;
            let m: u32 = b.parse().ok()?;
            NaiveDate::from_ymd_opt(today.year(), m, d)
        }
        _ => None,
    }
}

pub fn show_date_picker_popup(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + Copy,
    current_value: &str,
    palette: Palette,
) -> Option<String> {
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let cal_w = if mobile {
        (ui.ctx().screen_rect().width() - 48.0).clamp(236.0, 290.0)
    } else {
        236.0
    };
    ui.set_min_width(cal_w);
    let today = Local::now().date_naive();
    let parsed_current = NaiveDate::parse_from_str(current_value.trim(), "%Y-%m-%d").ok();

    let state_base = egui::Id::new(("date-picker-state", id_salt));
    let draft_id = state_base.with("draft");
    let focused_id = state_base.with("auto-focused");
    let invalid_id = state_base.with("invalid");
    let nav_id = state_base.with("nav-ym");

    let initial_draft = parsed_current
        .map(|d| d.format("%d.%m.%Y").to_string())
        .unwrap_or_else(|| current_value.trim().to_owned());
    let mut draft = ui
        .ctx()
        .data(|d| d.get_temp::<String>(draft_id))
        .unwrap_or(initial_draft);
    let already_focused = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(focused_id))
        .unwrap_or(false);
    let mut show_invalid = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(invalid_id))
        .unwrap_or(false);

    let default_ym = parsed_current
        .map(|d| (d.year(), d.month()))
        .unwrap_or((today.year(), today.month()));
    let (mut year, mut month) = ui
        .ctx()
        .data(|d| d.get_temp::<(i32, u32)>(nav_id))
        .unwrap_or(default_ym);

    let mut chosen: Option<String> = None;

    // Manual numeric date input at the top
    let input_id = state_base.with("input");
    let mut submit_manual = false;
    let input_resp = ui
        .horizontal(|ui| {
            let text_w = (cal_w - 40.0).max(140.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut draft)
                    .id(input_id)
                    .hint_text("DD.MM.YYYY / YYYY-MM-DD")
                    .desired_width(text_w),
            );
            if ui
                .small_button("✓")
                .on_hover_text("Apply date")
                .clicked()
            {
                submit_manual = true;
            }
            resp
        })
        .inner;

    if !already_focused {
        input_resp.request_focus();
        if !draft.is_empty() {
            let len = draft.chars().count();
            if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), input_id) {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(len),
                    )));
                state.store(ui.ctx(), input_id);
            }
        }
        ui.ctx().data_mut(|d| d.insert_temp(focused_id, true));
    }

    if input_resp.changed() {
        show_invalid = false;
        ui.ctx().data_mut(|d| {
            d.insert_temp(draft_id, draft.clone());
            d.insert_temp(invalid_id, false);
        });
        if let Some(parsed) = parse_manual_date(&draft, today) {
            year = parsed.year();
            month = parsed.month();
        }
    }

    let escape_pressed =
        input_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if escape_pressed {
        reset_date_picker_state(ui.ctx(), id_salt);
        ui.close_menu();
        return None;
    }

    let enter_pressed = input_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if enter_pressed || submit_manual {
        let trimmed = draft.trim();
        if trimmed.is_empty() {
            if !current_value.trim().is_empty() {
                chosen = Some(String::new());
            }
        } else if let Some(parsed) = parse_manual_date(trimmed, today) {
            chosen = Some(parsed.format("%Y-%m-%d").to_string());
        } else {
            show_invalid = true;
            ui.ctx().data_mut(|d| d.insert_temp(invalid_id, true));
            input_resp.request_focus();
        }
    }

    if show_invalid {
        ui.label(
            RichText::new("Invalid date (e.g. 25.12.2026)")
                .font(FontId::proportional(11.0))
                .color(palette.danger),
        );
    }

    ui.add_space(4.0);

    // Quick preset buttons
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let btn_h = if mobile { 34.0 } else { 0.0 };
        if ui
            .add(egui::Button::new("Today").min_size(vec2(0.0, btn_h)))
            .clicked()
        {
            chosen = Some(today.format("%Y-%m-%d").to_string());
        }
        if ui
            .add(egui::Button::new("Tomorrow").min_size(vec2(0.0, btn_h)))
            .clicked()
            && let Some(tom) = today.checked_add_signed(Duration::days(1))
        {
            chosen = Some(tom.format("%Y-%m-%d").to_string());
        }
        if ui
            .add(egui::Button::new("+7d").min_size(vec2(0.0, btn_h)))
            .clicked()
            && let Some(next_w) = today.checked_add_signed(Duration::days(7))
        {
            chosen = Some(next_w.format("%Y-%m-%d").to_string());
        }
        if !current_value.is_empty()
            && ui
                .add(
                    egui::Button::new(RichText::new("Clear").color(palette.danger))
                        .min_size(vec2(0.0, btn_h)),
                )
                .clicked()
        {
            chosen = Some(String::new());
        }
    });

    ui.separator();

    // Month / Year Navigation
    let nav_btn_w = if mobile { 34.0 } else { 0.0 };
    let nav_btn_h = if mobile { 34.0 } else { 0.0 };
    ui.horizontal(|ui| {
        if ui
            .add(egui::Button::new("«").min_size(vec2(nav_btn_w, nav_btn_h)))
            .on_hover_text("Previous year")
            .clicked()
        {
            year -= 1;
        }
        if ui
            .add(egui::Button::new("‹").min_size(vec2(nav_btn_w, nav_btn_h)))
            .on_hover_text("Previous month")
            .clicked()
        {
            if month == 1 {
                month = 12;
                year -= 1;
            } else {
                month -= 1;
            }
        }
        ui.label(
            RichText::new(format!("{} {year}", month_name(month)))
                .font(FontId::proportional(12.5))
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new("»").min_size(vec2(nav_btn_w, nav_btn_h)))
                .on_hover_text("Next year")
                .clicked()
            {
                year += 1;
            }
            if ui
                .add(egui::Button::new("›").min_size(vec2(nav_btn_w, nav_btn_h)))
                .on_hover_text("Next month")
                .clicked()
            {
                if month == 12 {
                    month = 1;
                    year += 1;
                } else {
                    month += 1;
                }
            }
        });
    });
    ui.ctx().data_mut(|d| d.insert_temp(nav_id, (year, month)));

    ui.add_space(2.0);

    let day_w = if mobile { 34.0 } else { 28.0 };
    let day_h = if mobile { 34.0 } else { 24.0 };
    // Calendar Grid
    egui::Grid::new(("cal-grid", id_salt))
        .num_columns(7)
        .spacing([2.0, 2.0])
        .min_col_width(day_w)
        .show(ui, |ui| {
            for wd in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(wd)
                            .font(FontId::proportional(11.0))
                            .color(palette.muted)
                            .strong(),
                    );
                });
            }
            ui.end_row();

            let first_day = NaiveDate::from_ymd_opt(year, month, 1)
                .unwrap_or_else(|| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
            let offset = first_day.weekday().num_days_from_monday() as usize;
            let days_count = days_in_month(year, month);

            let mut cell = 0usize;
            for _ in 0..offset {
                ui.label("");
                cell += 1;
            }
            for day in 1..=days_count {
                let candidate = NaiveDate::from_ymd_opt(year, month, day);
                let is_selected = candidate == parsed_current && parsed_current.is_some();
                let is_today = candidate == Some(today);

                let fill = if is_selected {
                    palette.accent
                } else if is_today {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                };
                let text_col = if is_selected {
                    palette.background
                } else if is_today {
                    palette.accent
                } else {
                    palette.text
                };
                let stroke = if is_today && !is_selected {
                    Stroke::new(1.0_f32, palette.accent)
                } else {
                    Stroke::NONE
                };

                let btn = egui::Button::new(
                    RichText::new(day.to_string())
                        .font(FontId::proportional(11.5))
                        .color(text_col),
                )
                .fill(fill)
                .stroke(stroke)
                .corner_radius(4);

                if ui.add_sized([day_w, day_h], btn).clicked()
                    && let Some(date) = candidate
                {
                    chosen = Some(date.format("%Y-%m-%d").to_string());
                }

                cell += 1;
                if cell.is_multiple_of(7) {
                    ui.end_row();
                }
            }
        });

    chosen
}

pub fn format_iso_date_pretty(value: &str) -> String {
    let Ok(date) = NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d") else {
        return value.to_owned();
    };
    use chrono::Datelike;
    let today = chrono::Local::now().date_naive();
    if date.year() == today.year() {
        format!("{} {}", date.day(), month_name(date.month()))
    } else {
        format!(
            "{} {} {}",
            date.day(),
            month_name(date.month()),
            date.year()
        )
    }
}

fn month_name(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 30,
    }
}

#[cfg(test)]
mod date_tests {
    use crate::worker::Action;

    use super::*;

    #[test]
    fn parse_manual_date_supports_common_numeric_formats() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();
        let expected = NaiveDate::from_ymd_opt(2026, 12, 25);
        for input in [
            "2026-12-25",
            "2026/12/25",
            "2026.12.25",
            "25.12.2026",
            "25/12/2026",
            "25-12-2026",
            "25.12.26",
            "25.12",
            "25122026",
            "20261225",
            "251226",
        ] {
            assert_eq!(parse_manual_date(input, today), expected, "{input}");
        }
        assert_eq!(
            parse_manual_date("5.3.2026", today),
            NaiveDate::from_ymd_opt(2026, 3, 5)
        );
        for invalid in ["", "32.12.2026", "25.13.2026", "abc", "123"] {
            assert_eq!(parse_manual_date(invalid, today), None, "{invalid}");
        }
    }

    #[test]
    fn date_editor_auto_focuses_manual_input_and_saves_on_enter() {
        let context = egui::Context::default();
        let property = PageProperty {
            id: 42,
            name: "Due".into(),
            kind: "date".into(),
            options: Vec::new(),
            value: String::new(),
        };
        let frame = |events| {
            let mut intents = Vec::new();
            let mut btn_rect = egui::Rect::NOTHING;
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        let resp = ui.horizontal(|ui| {
                            show_date_editor(
                                ui,
                                1,
                                &property,
                                false,
                                Palette::new(false),
                                &mut intents,
                            );
                        });
                        btn_rect = resp.response.rect;
                    });
                },
            );
            (intents, btn_rect)
        };

        let (_, btn_rect) = frame(Vec::new());
        let click_pos = btn_rect.center();
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(
            context.memory(|m| m.focused()).is_some(),
            "date input must auto-focus on click"
        );

        let (typing_intents, _) = frame(vec![egui::Event::Text("25.12.2026".into())]);
        assert!(typing_intents.is_empty());

        let (enter_intents, _) = frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let saved = enter_intents.iter().any(|intent| {
            matches!(
                intent,
                Intent::Action(Action::SetPagePropertyValue { value, .. })
                    if value == "2026-12-25"
            )
        });
        assert!(saved, "pressing Enter with valid manual date must save ISO date");
    }
}
