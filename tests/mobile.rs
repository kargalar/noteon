use std::collections::HashMap;

use eframe::egui;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use noteon::domain::model::{
    Block, BlockKind, BlockStub, DatabaseData, DatabaseProperty, DatabaseRow, DatabaseView,
    DatabaseViewSettings, Document, DropPlacement, Page, PageId, PageProperty, PropertyOption,
};
use noteon::ui::editor::Editor;
use noteon::ui::mobile::set_mobile_mode;
use noteon::ui::palette::Palette;
use noteon::ui::sidebar::Sidebar;
use noteon::ui::{Intent, database, theme};
use noteon::worker::Action;

fn mobile_context() -> egui::Context {
    let context = egui::Context::default();
    theme::configure(&context);
    set_mobile_mode(&context, true);
    context
}

fn mobile_input(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))),
        events,
        ..Default::default()
    }
}

fn mobile_input_at(events: Vec<Event>, time: f64) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))),
        time: Some(time),
        events,
        ..Default::default()
    }
}

fn collect_text_rects(output: &egui::FullOutput, needle: &str) -> Vec<Rect> {
    fn walk(shapes: &[egui::epaint::ClippedShape], needle: &str, out: &mut Vec<Rect>) {
        for clipped in shapes {
            match &clipped.shape {
                egui::Shape::Text(text) => {
                    if text.galley.text() == needle {
                        let rect = Rect::from_min_size(text.pos, text.galley.size());
                        if rect.width() > 0.0 && rect.height() > 0.0 {
                            out.push(rect);
                        }
                    }
                }
                egui::Shape::Vec(children) => {
                    for shape in children {
                        if let egui::Shape::Text(text) = shape
                            && text.galley.text() == needle
                        {
                            let rect = Rect::from_min_size(text.pos, text.galley.size());
                            if rect.width() > 0.0 && rect.height() > 0.0 {
                                out.push(rect);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut rects = Vec::new();
    walk(&output.shapes, needle, &mut rects);
    rects.sort_by(|a, b| {
        a.min
            .y
            .total_cmp(&b.min.y)
            .then_with(|| a.min.x.total_cmp(&b.min.x))
    });
    rects
}

fn has_text_containing(output: &egui::FullOutput, needle: &str) -> bool {
    output.shapes.iter().any(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => text.galley.text().contains(needle),
        egui::Shape::Vec(children) => children.iter().any(|shape| {
            matches!(
                shape,
                egui::Shape::Text(text) if text.galley.text().contains(needle)
            )
        }),
        _ => false,
    })
}

fn click_events(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn touch_event(phase: egui::TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(0),
        phase,
        pos,
        force: None,
    }
}

fn make_page(id: PageId, parent_id: Option<PageId>, title: &str, sort_order: i64) -> Page {
    Page {
        id,
        parent_id,
        title: title.to_owned(),
        icon: String::new(),
        favorite: false,
        trashed_by: None,
        cover: 0,
        cover_image: None,
        cover_x: 0.5,
        cover_y: 0.5,
        sort_order,
        updated_at: 1_700_000_000,
        block_count: 0,
        created_at: 1_700_000_000,
        priority: 0,
        is_database: false,
        full_width: false,
    }
}

fn sample_database(view: DatabaseView) -> DatabaseData {
    let status_prop = DatabaseProperty {
        id: 101,
        name: "Status".to_owned(),
        kind: "status".to_owned(),
        options: vec![
            PropertyOption::new("Todo"),
            PropertyOption::new("In progress"),
            PropertyOption::new("Done"),
        ],
    };
    let amount_prop = DatabaseProperty {
        id: 102,
        name: "Amount".to_owned(),
        kind: "number".to_owned(),
        options: Vec::new(),
    };
    let mut row1_values = HashMap::new();
    row1_values.insert(101, "Todo".to_owned());
    row1_values.insert(102, "10".to_owned());

    let mut row2_values = HashMap::new();
    row2_values.insert(101, "Done".to_owned());
    row2_values.insert(102, "20".to_owned());

    let mut row3_values = HashMap::new();
    row3_values.insert(101, "Todo".to_owned());
    row3_values.insert(102, "30".to_owned());

    DatabaseData {
        page_id: 1,
        comments: Vec::new(),
        title: "Mobile DB".to_owned(),
        icon: String::new(),
        view,
        gallery_columns: 5,
        view_settings: DatabaseViewSettings::default(),
        sort_key: "manual".to_owned(),
        sort_descending: false,
        properties: vec![status_prop, amount_prop],
        rows: vec![
            DatabaseRow {
                page: make_page(10, Some(1), "Alpha Task", 0),
                preview: String::new(),
                values: row1_values,
            },
            DatabaseRow {
                page: make_page(11, Some(1), "Beta Task", 1),
                preview: String::new(),
                values: row2_values,
            },
            DatabaseRow {
                page: make_page(12, Some(1), "Gamma Task", 2),
                preview: String::new(),
                values: row3_values,
            },
        ],
    }
}

fn run_database_frame(
    context: &egui::Context,
    events: Vec<Event>,
    data: &mut DatabaseData,
    prop_drafts: &mut HashMap<i64, (String, String)>,
    title_drafts: &mut HashMap<i64, String>,
    value_drafts: &mut HashMap<(i64, i64), String>,
) -> (egui::FullOutput, Vec<Intent>) {
    run_database_frame_at(
        context,
        events,
        None,
        data,
        prop_drafts,
        title_drafts,
        value_drafts,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_database_frame_at(
    context: &egui::Context,
    events: Vec<Event>,
    time: Option<f64>,
    data: &mut DatabaseData,
    prop_drafts: &mut HashMap<i64, (String, String)>,
    title_drafts: &mut HashMap<i64, String>,
    value_drafts: &mut HashMap<(i64, i64), String>,
) -> (egui::FullOutput, Vec<Intent>) {
    let mut intents = Vec::new();
    let palette = Palette::new(false);
    let raw = match time {
        Some(t) => mobile_input_at(events, t),
        None => mobile_input(events),
    };
    let output = context.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut drafts = database::Drafts {
                properties: prop_drafts,
                titles: title_drafts,
                values: value_drafts,
            };
            database::show(
                ui,
                data,
                None,
                true,
                false,
                palette,
                &mut intents,
                &mut drafts,
            );
        });
    });
    (output, intents)
}

#[test]
fn mobile_table_resizes_columns_from_header_grips() {
    for (boundary, column) in [(140.0, "name"), (240.0, "created"), (320.0, "status")] {
        let context = mobile_context();
        let mut data = sample_database(DatabaseView::Table);
        data.view_settings.table_name_width = Some(140.0);
        data.view_settings.table_created_width = Some(100.0);
        data.view_settings.table_column_widths.insert(101, 80.0);
        let mut props = HashMap::new();
        let mut titles = HashMap::new();
        let mut values = HashMap::new();
        let mut frame = |events| {
            run_database_frame(
                &context,
                events,
                &mut data,
                &mut props,
                &mut titles,
                &mut values,
            )
        };
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        let header = collect_text_rects(&output, "Aa  Name")[0];
        let row = collect_text_rects(&output, "Alpha Task")[0];
        let start = Pos2::new(
            context.style().spacing.window_margin.leftf() + boundary,
            header.center().y,
        );
        let end = start + vec2(24.0, 0.0);
        frame(vec![
            touch_event(egui::TouchPhase::Start, start),
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]);
        frame(vec![
            touch_event(egui::TouchPhase::Move, end),
            Event::PointerMoved(end),
        ]);
        let (output, intents) = frame(vec![
            touch_event(egui::TouchPhase::End, end),
            Event::PointerButton {
                pos: end,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::PointerGone,
        ]);
        assert!(
            intents.iter().any(|intent| match intent {
                Intent::Action(Action::SetDatabaseViewSettings { page: 1, settings }) =>
                    match column {
                        "name" => settings.table_name_width == Some(164.0),
                        "created" => settings.table_created_width == Some(124.0),
                        _ => settings.table_column_widths.get(&101) == Some(&104.0),
                    },
                _ => false,
            }),
            "resize from the {column} grip must save its new width"
        );
        assert_eq!(
            collect_text_rects(&output, "Alpha Task")[0].left(),
            row.left()
        );
    }
}

#[test]
fn mobile_table_holding_a_column_header_opens_its_editor() {
    for (header, width, sort_key) in [
        ("Aa  Name", 140.0, "title"),
        ("🕒  Created", 100.0, "created_at"),
        ("◌  Status", 80.0, "101"),
    ] {
        let context = mobile_context();
        let mut data = sample_database(DatabaseView::Table);
        data.view_settings.table_name_width = Some(140.0);
        data.view_settings.table_created_width = Some(100.0);
        data.view_settings.table_column_widths.insert(101, 80.0);
        let mut props = HashMap::new();
        let mut titles = HashMap::new();
        let mut values = HashMap::new();
        let mut frame = |events, time| {
            run_database_frame_at(
                &context,
                events,
                Some(time),
                &mut data,
                &mut props,
                &mut titles,
                &mut values,
            )
        };
        frame(Vec::new(), 0.0);
        let (output, _) = frame(Vec::new(), 0.05);
        assert!(collect_text_rects(&output, "⋯").is_empty());
        let pos = collect_text_rects(&output, header)[0].center();
        frame(
            vec![
                touch_event(egui::TouchPhase::Start, pos),
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            1.0,
        );
        frame(Vec::new(), 1.4);
        let (held, _) = frame(Vec::new(), 1.45);
        assert!(
            collect_text_rects(&held, "Column width").is_empty(),
            "{header} should wait for release so it can be dragged"
        );
        let (_, release) = frame(
            vec![
                touch_event(egui::TouchPhase::End, pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerGone,
            ],
            1.5,
        );
        let (output, _) = frame(Vec::new(), 1.55);
        assert!(
            !release
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::SetDatabaseSort { .. })))
        );
        assert_eq!(
            has_text_containing(&output, "EDIT PROPERTY"),
            sort_key == "101"
        );
        let width_label = collect_text_rects(&output, &format!("{width:.0} px"))[0];
        let plus = collect_text_rects(&output, "+")
            .into_iter()
            .find(|rect| (rect.center().y - width_label.center().y).abs() < 4.0)
            .expect("width stepper")
            .center();
        let mut width_intents = Vec::new();
        for (index, event) in click_events(plus).into_iter().enumerate() {
            width_intents.extend(frame(vec![event], 1.7 + index as f64 * 0.05).1);
        }
        assert!(
            width_intents.iter().any(|intent| match intent {
                Intent::Action(Action::SetDatabaseViewSettings { page: 1, settings }) => {
                    let next = Some(width + 24.0);
                    match sort_key {
                        "title" => settings.table_name_width == next,
                        "created_at" => settings.table_created_width == next,
                        _ => settings.table_column_widths.get(&101).copied() == next,
                    }
                }
                _ => false,
            }),
            "{header} should save the new width"
        );

        let (output, _) = frame(Vec::new(), 2.0);
        if sort_key == "101" {
            assert!(collect_text_rects(&output, "Status").is_empty());
            assert!(!collect_text_rects(&output, "Rename").is_empty());
        }
        let sort = collect_text_rects(&output, "▼  Sort descending")[0].center();
        let mut sort_intents = Vec::new();
        for (index, event) in click_events(sort).into_iter().enumerate() {
            sort_intents.extend(frame(vec![event], 2.5 + index as f64 * 0.05).1);
        }
        assert!(sort_intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(Action::SetDatabaseSort { page: 1, key, descending: true })
                if key == sort_key
        )));
        if sort_key == "101" {
            frame(
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Secondary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                2.7,
            );
            let (output, _) = frame(
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                2.75,
            );
            let rename = collect_text_rects(&output, "Rename")[0].center();
            for (index, event) in click_events(rename).into_iter().enumerate() {
                frame(vec![event], 2.8 + index as f64 * 0.05);
            }
            frame(vec![Event::Text(" updated".into())], 3.0);
            let (_, intents) = frame(
                vec![Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                3.05,
            );
            assert!(intents.iter().any(|intent| matches!(
                intent,
                Intent::Action(Action::RenameDatabaseProperty { property: 101, name })
                    if name.contains("updated")
            )));
        }
    }
}

#[test]
fn mobile_table_property_drag_requires_a_hold_and_reorders_across_visible_and_offscreen_columns() {
    for (hold, reverse, scroll) in [
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let context = mobile_context();
        let mut data = sample_database(DatabaseView::Table);
        data.sort_key = "title".to_owned();
        data.view_settings.table_name_width = Some(140.0);
        data.view_settings.table_show_created_at = false;
        data.view_settings
            .table_column_widths
            .extend([(101, 100.0), (102, 100.0)]);
        data.properties.push(DatabaseProperty {
            id: 103,
            name: "Extra".to_owned(),
            kind: "text".to_owned(),
            options: Vec::new(),
        });
        let mut props = HashMap::new();
        let mut titles = HashMap::new();
        let mut values = HashMap::new();
        let mut frame = |events, time| {
            run_database_frame_at(
                &context,
                events,
                Some(time),
                &mut data,
                &mut props,
                &mut titles,
                &mut values,
            )
        };
        frame(Vec::new(), 0.0);
        let (initial, _) = frame(Vec::new(), 0.05);
        let status = collect_text_rects(&initial, "◌  Status")[0];
        let start = Pos2::new(if reverse { 285.0 } else { 185.0 }, status.center().y);
        let end = Pos2::new(
            if scroll {
                377.0
            } else if reverse {
                170.0
            } else {
                315.0
            },
            start.y,
        );
        frame(
            vec![
                touch_event(egui::TouchPhase::Start, start),
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            1.0,
        );
        if hold {
            frame(Vec::new(), 1.4);
        }
        let (dragged, drag_intents) = frame(
            vec![
                touch_event(egui::TouchPhase::Move, end),
                Event::PointerMoved(end),
            ],
            if hold { 1.45 } else { 1.1 },
        );
        assert!(drag_intents.is_empty());
        assert!(collect_text_rects(&dragged, "Column width").is_empty());
        if hold {
            if reverse {
                assert!(collect_text_rects(&dragged, "◌  Status")[0].left() > status.left());
            } else {
                assert!(collect_text_rects(&dragged, "◌  Status").is_empty());
            }
        }
        if scroll {
            for step in 0..24 {
                let (_, intents) = frame(Vec::new(), 1.5 + f64::from(step) / 60.0);
                assert!(intents.is_empty());
            }
        }

        let (released, intents) = frame(
            vec![
                touch_event(egui::TouchPhase::End, end),
                Event::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerGone,
            ],
            2.0,
        );
        assert!(collect_text_rects(&released, "Column width").is_empty());
        if hold {
            let (expected_property, expected_target) = if reverse {
                (102, 101)
            } else if scroll {
                (101, 103)
            } else {
                (101, 102)
            };
            assert!(
                matches!(intents.as_slice(), [Intent::Action(Action::ReorderDatabaseProperty {
                database: 1, property, target, after,
            })] if (*property, *target, *after) == (expected_property, expected_target, !reverse))
            );
        } else {
            assert!(intents.is_empty());
            assert!(collect_text_rects(&released, "◌  Status")[0].left() < status.left());
        }
    }
}

#[test]
fn mobile_table_swipes_follow_the_gesture_axis_throughout_the_table() {
    for (origin, delta) in [
        ("Aa  Name", vec2(-26.0, 0.0)),
        ("Alpha Task", vec2(-26.0, -3.0)),
        ("Done", vec2(-26.0, 0.0)),
        ("+ New", vec2(-26.0, 0.0)),
        ("Count 40", vec2(-26.0, 0.0)),
        ("Alpha Task", vec2(-2.0, -24.0)),
    ] {
        let context = mobile_context();
        let mut data = sample_database(DatabaseView::Table);
        data.view_settings.table_show_created_at = false;
        data.properties[0].kind = "text".to_owned();
        for id in 13..50 {
            let mut row = data.rows[0].clone();
            row.page.id = id;
            row.page.title = format!("Task {id}");
            data.rows.push(row);
        }
        let mut props = HashMap::new();
        let mut titles = HashMap::new();
        let mut values = HashMap::new();
        let mut frame = |events| {
            run_database_frame(
                &context,
                events,
                &mut data,
                &mut props,
                &mut titles,
                &mut values,
            )
        };
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        let row = collect_text_rects(&output, "Alpha Task")[0];
        let start = collect_text_rects(&output, origin).last().unwrap().center();
        let end = start + delta;
        frame(vec![
            touch_event(egui::TouchPhase::Start, start),
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]);
        frame(vec![
            touch_event(egui::TouchPhase::Move, end),
            Event::PointerMoved(end),
        ]);
        let (output, _) = frame(Vec::new());
        let shifted = collect_text_rects(&output, "Alpha Task")[0];
        assert!(!has_text_containing(&output, "Column width"));
        if delta.x.abs() > delta.y.abs() {
            assert!(
                shifted.left() < row.left() - 16.0,
                "swiping from {origin} must scroll the table"
            );
            assert_eq!(shifted.top(), row.top());
        } else {
            assert!(
                shifted.top() < row.top() - 16.0,
                "vertical swipe must scroll the rows"
            );
            assert_eq!(shifted.left(), row.left());
        }
        let (_, intents) = frame(vec![
            touch_event(egui::TouchPhase::End, end),
            Event::PointerButton {
                pos: end,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::PointerGone,
        ]);
        assert!(!intents.iter().any(|intent| matches!(
            intent,
            Intent::Open(..)
                | Intent::Action(
                    Action::SetDatabaseViewSettings { .. }
                        | Action::ReorderDatabaseRecords { .. }
                        | Action::CreateDatabaseRecord(_)
                )
        )));
    }
}

#[test]
fn mobile_table_opens_record_on_single_tap_and_exposes_touch_controls() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Table);
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_database_frame(
            &context,
            Vec::new(),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    // Mobile table rows must not render per-row ↗ open buttons or ⋯ row edit buttons.
    assert!(
        collect_text_rects(&output, "↗").is_empty(),
        "mobile table rows must not show ↗ open-page icons"
    );
    let alpha_rect = *collect_text_rects(&output, "Alpha Task")
        .first()
        .expect("Alpha Task label");
    let gamma_rect = *collect_text_rects(&output, "Gamma Task")
        .first()
        .expect("Gamma Task label");
    let row_menu_dots: Vec<_> = collect_text_rects(&output, "⋯")
        .into_iter()
        .filter(|r| {
            r.center().y >= alpha_rect.min.y - 12.0 && r.center().y <= gamma_rect.max.y + 12.0
        })
        .collect();
    assert!(
        row_menu_dots.is_empty(),
        "mobile table rows must not show per-row ⋯ buttons, found {row_menu_dots:?}"
    );
    assert!(
        !collect_text_rects(&output, "+ Prop").is_empty(),
        "expected always-visible + Prop button in mobile database toolbar"
    );
    let filter_buttons = collect_text_rects(&output, "🔍 Filter");
    assert!(
        !filter_buttons.is_empty(),
        "expected always-visible 🔍 Filter button in mobile database toolbar"
    );

    // Single tap on row 10 ("Alpha Task") opens page 10 directly.
    let mut intents = Vec::new();
    for event in click_events(alpha_rect.center()) {
        let (_, frame_intents) = run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        intents.extend(frame_intents);
    }
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(10, None))),
        "single-tapping mobile table row title must open page 10"
    );

    // Single tap on row 11 ("Beta Task") opens page 11 directly.
    let (latest_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let beta_pos = collect_text_rects(&latest_output, "Beta Task")
        .first()
        .expect("Beta Task label")
        .center();
    let mut title_intents = Vec::new();
    for event in click_events(beta_pos) {
        let (_, frame_intents) = run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        title_intents.extend(frame_intents);
    }
    assert!(
        title_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(11, None))),
        "single-tapping mobile table row title must open page 11"
    );

    // Tapping 🔍 Filter opens the mobile table find bar.
    let (latest_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let filter_pos = collect_text_rects(&latest_output, "🔍 Filter")
        .first()
        .expect("Filter button")
        .center();
    for event in click_events(filter_pos) {
        run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
    }
    let (find_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    assert!(
        has_text_containing(&find_output, "Tabloda ara"),
        "tapping 🔍 Filter must display the table search bar"
    );
}

#[test]
fn mobile_table_long_press_release_opens_rename_and_delete_menu_without_opening_page() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Table);
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();

    let mut output = None;
    for i in 0..3 {
        let (frame_output, _) = run_database_frame_at(
            &context,
            Vec::new(),
            Some(i as f64 * 0.05),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");
    let alpha_pos = collect_text_rects(&output, "Alpha Task")
        .first()
        .expect("Alpha Task")
        .center();

    let mut hold_intents = Vec::new();
    let (_, i1) = run_database_frame_at(
        &context,
        vec![
            Event::PointerMoved(alpha_pos),
            Event::PointerButton {
                pos: alpha_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Some(1.0),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    hold_intents.extend(i1);
    let (_, i2) = run_database_frame_at(
        &context,
        vec![Event::PointerMoved(alpha_pos)],
        Some(1.45),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    hold_intents.extend(i2);
    let (_, i3) = run_database_frame_at(
        &context,
        vec![Event::PointerButton {
            pos: alpha_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Some(1.50),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    hold_intents.extend(i3);
    let (release_out, i4) = run_database_frame_at(
        &context,
        Vec::new(),
        Some(1.52),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    hold_intents.extend(i4);
    assert!(
        !hold_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(_, _))),
        "long-press release must not open the row page (emitted {} intents)",
        hold_intents.len()
    );
    assert!(
        !collect_text_rects(&release_out, "✎  Rename").is_empty(),
        "long-press release menu must show ✎  Rename"
    );
    assert!(
        !collect_text_rects(&release_out, "🗑  Delete").is_empty(),
        "long-press release menu must show 🗑  Delete"
    );

    // Tap Rename and type text -> emits PageTitleChanged(10, ...).
    let rename_pos = collect_text_rects(&release_out, "✎  Rename")
        .first()
        .expect("Rename button")
        .center();
    for event in click_events(rename_pos) {
        run_database_frame_at(
            &context,
            vec![event],
            Some(1.60),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
    }
    run_database_frame_at(
        &context,
        Vec::new(),
        Some(1.65),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let (_, rename_intents) = run_database_frame_at(
        &context,
        vec![Event::Text(" v2".to_owned())],
        Some(1.70),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    assert!(
        rename_intents
            .iter()
            .any(|intent| matches!(intent, Intent::PageTitleChanged(10, t) if t.contains("v2"))),
        "tapping Rename and typing must emit PageTitleChanged for row 10 (got {} intents)",
        rename_intents.len()
    );

    // Finish inline rename by tapping ✓.
    let (renaming_out, _) = run_database_frame_at(
        &context,
        Vec::new(),
        Some(1.75),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    if let Some(done_rect) = collect_text_rects(&renaming_out, "✓").first() {
        for event in click_events(done_rect.center()) {
            run_database_frame_at(
                &context,
                vec![event],
                Some(1.80),
                &mut data,
                &mut prop_drafts,
                &mut title_drafts,
                &mut value_drafts,
            );
        }
    }

    // Long-press Beta Task and tap Delete -> emits Action::Trash(11).
    let (latest_out, _) = run_database_frame_at(
        &context,
        Vec::new(),
        Some(2.0),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let beta_pos = collect_text_rects(&latest_out, "Beta Task")
        .first()
        .expect("Beta Task")
        .center();
    run_database_frame_at(
        &context,
        vec![
            Event::PointerMoved(beta_pos),
            Event::PointerButton {
                pos: beta_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Some(2.1),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    run_database_frame_at(
        &context,
        vec![Event::PointerMoved(beta_pos)],
        Some(2.55),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    run_database_frame_at(
        &context,
        vec![Event::PointerButton {
            pos: beta_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Some(2.60),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let (beta_menu_out, _) = run_database_frame_at(
        &context,
        Vec::new(),
        Some(2.62),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let delete_pos = collect_text_rects(&beta_menu_out, "🗑  Delete")
        .first()
        .expect("Delete button")
        .center();
    let mut delete_intents = Vec::new();
    for event in click_events(delete_pos) {
        let (_, fi) = run_database_frame_at(
            &context,
            vec![event],
            Some(2.70),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        delete_intents.extend(fi);
    }
    assert!(
        delete_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(Action::Trash(11)))),
        "tapping Delete in long-press menu must emit Action::Trash(11) (got {} intents)",
        delete_intents.len()
    );
}

#[test]
fn mobile_table_long_press_drag_reorders_only_in_custom_order() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Table);
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();

    let mut output = None;
    for i in 0..3 {
        let (frame_output, _) = run_database_frame_at(
            &context,
            Vec::new(),
            Some(i as f64 * 0.05),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");
    let alpha_pos = collect_text_rects(&output, "Alpha Task")
        .first()
        .expect("Alpha Task")
        .center();
    let gamma_rect = *collect_text_rects(&output, "Gamma Task")
        .first()
        .expect("Gamma Task");
    let drop_pos = Pos2::new(alpha_pos.x, gamma_rect.bottom() + 4.0);

    let mut manual_intents = Vec::new();
    let (_, i1) = run_database_frame_at(
        &context,
        vec![
            Event::PointerMoved(alpha_pos),
            Event::PointerButton {
                pos: alpha_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Some(1.0),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    manual_intents.extend(i1);
    let (_, i2) = run_database_frame_at(
        &context,
        vec![Event::PointerMoved(alpha_pos)],
        Some(1.45),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    manual_intents.extend(i2);
    let (_, i3) = run_database_frame_at(
        &context,
        vec![Event::PointerMoved(drop_pos)],
        Some(1.55),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    manual_intents.extend(i3);
    let (release_out, i4) = run_database_frame_at(
        &context,
        vec![Event::PointerButton {
            pos: drop_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Some(1.60),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    manual_intents.extend(i4);

    assert!(
        manual_intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(Action::ReorderDatabaseRecords {
                database: 1,
                records,
                target: 12,
                after: true,
            }) if records == &vec![10]
        )),
        "long-press drag in custom order must emit ReorderDatabaseRecords (got {} intents)",
        manual_intents.len()
    );
    assert!(
        !manual_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(_, _))),
        "long-press drag reorder must not open the record"
    );
    assert!(
        collect_text_rects(&release_out, "✎  Rename").is_empty(),
        "long-press drag reorder must not open the rename/delete menu"
    );

    // In non-custom sort order ("title"), dragging must NOT reorder records.
    data.sort_key = "title".to_owned();
    let mut non_manual_intents = Vec::new();
    let (_, s1) = run_database_frame_at(
        &context,
        vec![
            Event::PointerMoved(alpha_pos),
            Event::PointerButton {
                pos: alpha_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Some(3.0),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    non_manual_intents.extend(s1);
    let (_, s2) = run_database_frame_at(
        &context,
        vec![Event::PointerMoved(alpha_pos)],
        Some(3.45),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    non_manual_intents.extend(s2);
    let (_, s3) = run_database_frame_at(
        &context,
        vec![Event::PointerMoved(drop_pos)],
        Some(3.55),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    non_manual_intents.extend(s3);
    let (_, s4) = run_database_frame_at(
        &context,
        vec![Event::PointerButton {
            pos: drop_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Some(3.60),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    non_manual_intents.extend(s4);
    assert!(
        !non_manual_intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(Action::ReorderDatabaseRecords { .. })
        )),
        "drag in non-custom sort order must not emit ReorderDatabaseRecords (got {} intents)",
        non_manual_intents.len()
    );
}

#[test]
fn mobile_gallery_single_tap_opens_record_and_clamps_columns() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Gallery);
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_database_frame(
            &context,
            Vec::new(),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    let alpha_rect = *collect_text_rects(&output, "Alpha Task")
        .first()
        .expect("Alpha Task card");
    let gamma_rect = *collect_text_rects(&output, "Gamma Task")
        .first()
        .expect("Gamma Task card");
    assert!(
        gamma_rect.min.y > alpha_rect.max.y,
        "gallery_columns=5 must clamp to <=2 columns on 390px phone so Gamma wraps below Alpha (alpha={alpha_rect:?}, gamma={gamma_rect:?})"
    );

    let mut intents = Vec::new();
    for event in click_events(alpha_rect.center()) {
        let (_, frame_intents) = run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        intents.extend(frame_intents);
    }
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(10, None))),
        "single-tapping a mobile gallery card must emit Intent::Open(10, None)"
    );
}

#[test]
fn mobile_gallery_pinch_accumulates_and_keeps_the_record_closed() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Gallery);
    let page = data.page_id;
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();
    let mut frame = |events| {
        run_database_frame(
            &context,
            events,
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        )
    };
    frame(Vec::new());
    let (output, _) = frame(Vec::new());
    let first = collect_text_rects(&output, "Alpha Task")[0].center();
    let second = |phase, distance| Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos: first + vec2(distance, 0.0),
        force: None,
    };
    let primary = |pressed| Event::PointerButton {
        pos: first,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    use egui::TouchPhase::{End, Move, Start};
    frame(vec![
        touch_event(Start, first),
        Event::PointerMoved(first),
        primary(true),
    ]);
    frame(vec![second(Start, 70.0)]);
    for distance in [75.0, 80.0] {
        assert!(frame(vec![second(Move, distance)]).1.is_empty());
    }
    let (_, intents) = frame(vec![second(Move, 90.0)]);
    assert!(matches!(
        intents.as_slice(),
        [Intent::Action(Action::SetDatabaseGalleryColumns { page: id, columns: 1 })] if *id == page
    ));
    let (_, intents) = frame(vec![second(Move, 65.0)]);
    assert!(matches!(
        intents.as_slice(),
        [Intent::Action(Action::SetDatabaseGalleryColumns { page: id, columns: 2 })] if *id == page
    ));
    frame(vec![second(End, 65.0)]);
    let (_, intents) = frame(vec![
        touch_event(End, first),
        primary(false),
        Event::PointerGone,
    ]);
    assert!(intents.is_empty());
    assert_eq!(data.gallery_columns, 2);
}

#[test]
fn mobile_board_uses_group_tabs_single_tap_and_card_menu() {
    let context = mobile_context();
    let mut data = sample_database(DatabaseView::Board);
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut value_drafts = HashMap::new();

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_database_frame(
            &context,
            Vec::new(),
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    // Initial tab ("Todo") shows Alpha/Gamma, hides Done's Beta Task.
    assert!(!collect_text_rects(&output, "Alpha Task").is_empty());
    assert!(collect_text_rects(&output, "Beta Task").is_empty());

    // Switch to the "Done" group tab.
    let done_tab_pos = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Done") => {
                Some(Rect::from_min_size(text.pos, text.galley.size()).center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|shape| {
                if let egui::Shape::Text(text) = shape
                    && text.galley.text().starts_with("Done")
                {
                    Some(Rect::from_min_size(text.pos, text.galley.size()).center())
                } else {
                    None
                }
            }),
            _ => None,
        })
        .expect("Done tab pill");
    for event in click_events(done_tab_pos) {
        run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
    }
    let (done_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    assert!(
        !collect_text_rects(&done_output, "Beta Task").is_empty(),
        "switching to Done group tab must show Beta Task"
    );
    assert!(
        collect_text_rects(&done_output, "Alpha Task").is_empty(),
        "switching to Done group tab must hide Todo's Alpha Task"
    );

    // Single tap on board card opens the page.
    let beta_pos = collect_text_rects(&done_output, "Beta Task")
        .first()
        .expect("Beta Task card")
        .center();
    let mut open_intents = Vec::new();
    for event in click_events(beta_pos) {
        let (_, frame_intents) = run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
        open_intents.extend(frame_intents);
    }
    assert!(
        open_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(11, None))),
        "single-tapping mobile board card must emit Intent::Open(11, None)"
    );

    // Card ⋯ menu must expose touch-accessible Move to / Duplicate / Move to trash actions.
    let (latest_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    let menu_pos = collect_text_rects(&latest_output, "⋯")
        .first()
        .expect("board card menu button")
        .center();
    for event in click_events(menu_pos) {
        run_database_frame(
            &context,
            vec![event],
            &mut data,
            &mut prop_drafts,
            &mut title_drafts,
            &mut value_drafts,
        );
    }
    let (menu_output, _) = run_database_frame(
        &context,
        Vec::new(),
        &mut data,
        &mut prop_drafts,
        &mut title_drafts,
        &mut value_drafts,
    );
    assert!(!collect_text_rects(&menu_output, "↗  Open page").is_empty());
    assert!(!collect_text_rects(&menu_output, "Duplicate").is_empty());
    assert!(!collect_text_rects(&menu_output, "Move to").is_empty());
    assert!(!collect_text_rects(&menu_output, "Move to trash").is_empty());
}

fn run_editor_frame(
    context: &egui::Context,
    events: Vec<Event>,
    editor: &mut Editor,
) -> (egui::FullOutput, Vec<Intent>) {
    let mut intents = Vec::new();
    let palette = Palette::new(false);
    let output = context.run(mobile_input(events), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            intents = editor.show(ui, palette, &[]);
        });
    });
    (output, intents)
}

fn mobile_block_test_editor(link: bool) -> Editor {
    let mut page = make_page(1, None, "Mobile document", 0);
    let blocks: Vec<_> = (0..24)
        .map(|position| Block {
            id: position as i64 + 1,
            page_id: 1,
            position,
            kind: BlockKind::Text,
            content: if link && position == 0 {
                "↗ Linked destination".to_owned()
            } else {
                format!("Block {position}")
            },
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        })
        .collect();
    page.block_count = blocks.len();
    let outline = blocks
        .iter()
        .map(|block| BlockStub {
            id: block.id,
            kind: BlockKind::Text,
            chars: block.content.chars().count(),
            lines: 1,
            column_group: None,
            column_index: 0,
            column_width: 1.0,
            media_width: 1.0,
        })
        .collect();
    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);
    editor
}

fn run_mobile_block_frame(
    context: &egui::Context,
    editor: &mut Editor,
    time: f64,
    events: Vec<Event>,
) -> (egui::FullOutput, Vec<Intent>) {
    let mut intents = Vec::new();
    let output = context.run(mobile_input_at(events, time), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            intents = editor.show(ui, Palette::new(false), &[]);
        });
    });
    (output, intents)
}

#[test]
fn mobile_subpage_link_opens_from_the_right_side_without_an_edit_button() {
    let context = mobile_context();
    let mut editor = mobile_block_test_editor(true);
    let (output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(collect_text_rects(&output, "✎").is_empty());
    let link = context
        .read_response(egui::Id::new(("page-link-surface", 1_i64)))
        .unwrap()
        .rect;
    let start = link.right_center() - vec2(18.0, 0.0);
    let mut intents = Vec::new();
    for event in click_events(start) {
        intents.extend(run_editor_frame(&context, vec![event], &mut editor).1);
    }
    assert!(intents.iter().any(|intent| {
        matches!(intent, Intent::OpenTitle(title) if title == "Linked destination")
    }));
}

#[test]
fn mobile_block_hold_release_opens_menu_and_hold_drag_reorders() {
    for (hold_time, drag, link) in [(0.45, false, true), (0.9, false, false), (0.9, true, false)] {
        let context = mobile_context();
        let mut editor = mobile_block_test_editor(link);
        let mut frame = |time, events| run_mobile_block_frame(&context, &mut editor, time, events);
        frame(0.0, Vec::new());
        let (output, _) = frame(0.1, Vec::new());
        let source = if link {
            "↗  Linked destination"
        } else {
            "Block 0"
        };
        let start = collect_text_rects(&output, source)[0].center();
        let target = collect_text_rects(&output, "Block 2")[0];
        let end = if drag {
            target.center() + vec2(0.0, 12.0)
        } else {
            start
        };
        frame(
            1.0,
            vec![
                touch_event(egui::TouchPhase::Start, start),
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        frame(1.4, Vec::new());
        let (held_output, held_intents) = frame(1.0 + hold_time, Vec::new());
        assert!(!has_text_containing(&held_output, "BLOCK TYPE"));
        assert!(!has_text_containing(&held_output, "Yukarı taşı"));
        assert!(held_intents.is_empty());
        if drag {
            let (output, intents) = frame(
                2.0,
                vec![
                    touch_event(egui::TouchPhase::Move, end),
                    Event::PointerMoved(end),
                ],
            );
            assert!(!has_text_containing(&output, "BLOCK TYPE"));
            assert_eq!(
                collect_text_rects(&output, "Block 2")[0].top(),
                target.top()
            );
            assert!(
                !intents
                    .iter()
                    .any(|intent| matches!(intent, Intent::Action(Action::ArrangeBlocks { .. })))
            );
        }
        let release_at = if drag { 2.05 } else { 1.0 + hold_time + 0.02 };
        let (_, intents) = frame(
            release_at,
            vec![
                touch_event(egui::TouchPhase::End, end),
                Event::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerGone,
            ],
        );
        let (output, _) = frame(release_at + 0.03, Vec::new());
        assert_eq!(has_text_containing(&output, "BLOCK TYPE"), !drag);
        if link {
            assert!(collect_text_rects(&output, "✏  Düzenle").is_empty());
        }
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::OpenTitle(_)))
        );
        assert_eq!(
            intents
                .iter()
                .filter(|intent| matches!(
                    intent,
                    Intent::Action(Action::ArrangeBlocks {
                        page: 1,
                        sources,
                        target: 3,
                        placement: DropPlacement::After,
                    }) if sources == &[1]
                ))
                .count(),
            usize::from(drag)
        );
    }
}

#[test]
fn mobile_block_touch_scrolls_on_swipe_and_near_drag_edges() {
    for hold in [false, true] {
        let context = mobile_context();
        let mut editor = mobile_block_test_editor(false);
        let mut frame = |time, events| run_mobile_block_frame(&context, &mut editor, time, events);
        frame(0.0, Vec::new());
        let (output, _) = frame(0.1, Vec::new());
        let block = collect_text_rects(&output, "Block 6")[0];
        let start = block.center();
        let end = if hold {
            Pos2::new(start.x, 834.0)
        } else {
            start - vec2(0.0, 100.0)
        };
        frame(
            1.0,
            vec![
                touch_event(egui::TouchPhase::Start, start),
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let mut time = 1.08;
        if hold {
            time = 1.45;
            frame(time, Vec::new());
        }
        frame(
            time + 0.02,
            vec![
                touch_event(egui::TouchPhase::Move, end),
                Event::PointerMoved(end),
            ],
        );
        for step in 1..=8 {
            frame(time + 0.02 + step as f64 * 0.05, Vec::new());
        }
        let (output, _) = frame(time + 0.45, Vec::new());
        assert!(collect_text_rects(&output, "Block 6")[0].top() < block.top() - 20.0);
        let (output, intents) = frame(
            time + 0.48,
            vec![
                touch_event(
                    if hold {
                        egui::TouchPhase::Cancel
                    } else {
                        egui::TouchPhase::End
                    },
                    end,
                ),
                Event::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerGone,
            ],
        );
        assert!(!has_text_containing(&output, "BLOCK TYPE"));
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::ArrangeBlocks { .. })))
        );
    }
}

#[test]
fn swiping_a_focused_mobile_block_hands_off_to_kinetic_page_scrolling() {
    let context = mobile_context();
    let mut editor = mobile_block_test_editor(false);
    let mut frame = |step, events| {
        run_mobile_block_frame(&context, &mut editor, f64::from(step) / 60.0, events).0
    };
    frame(0, Vec::new());
    let text_id = egui::Id::new(("block", 9_i64));
    context.memory_mut(|memory| memory.request_focus(text_id));
    let output = frame(1, Vec::new());
    let measure = |output: &egui::FullOutput| collect_text_rects(output, "Block 8")[0].top();
    let start = collect_text_rects(&output, "Block 8")[0].center();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        2,
        vec![
            touch_event(egui::TouchPhase::Start, start),
            Event::PointerMoved(start),
            button(start, true),
        ],
    );
    let mut position = start;
    for step in 3..=6 {
        position.y -= 16.0;
        frame(
            step,
            vec![
                touch_event(egui::TouchPhase::Move, position),
                Event::PointerMoved(position),
            ],
        );
    }
    // The native input hook delivers PointerGone in the pass after the touch release.
    let release = frame(
        7,
        vec![
            touch_event(egui::TouchPhase::End, position),
            button(position, false),
        ],
    );
    assert!(measure(&release) < measure(&output) - 50.0);
    let first = frame(8, vec![Event::PointerGone]);
    let later = frame(9, Vec::new());
    assert!(measure(&later) < measure(&first) && measure(&first) < measure(&release));
}

#[test]
fn mobile_editor_shows_header_actions_stacks_columns_and_evaluates_number_on_blur() {
    let context = mobile_context();
    let mut page = make_page(1, None, "Mobile Note", 0);
    page.block_count = 2;
    let properties = vec![PageProperty {
        id: 77,
        name: "Price".to_owned(),
        kind: "number".to_owned(),
        options: Vec::new(),
        value: String::new(),
    }];
    let outline = vec![
        BlockStub {
            id: 1,
            kind: BlockKind::Text,
            chars: 11,
            lines: 1,
            column_group: Some(1),
            column_index: 0,
            column_width: 0.5,
            media_width: 1.0,
        },
        BlockStub {
            id: 2,
            kind: BlockKind::Text,
            chars: 12,
            lines: 1,
            column_group: Some(1),
            column_index: 1,
            column_width: 0.5,
            media_width: 1.0,
        },
    ];

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties,
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(
        0,
        vec![
            Block {
                id: 1,
                page_id: 1,
                position: 0,
                kind: BlockKind::Text,
                content: "Left column".to_owned(),
                text_styles: Vec::new(),
                checked: false,
                column_group: Some(1),
                column_index: 0,
                media_width: 1.0,
            },
            Block {
                id: 2,
                page_id: 1,
                position: 1,
                kind: BlockKind::Text,
                content: "Right column".to_owned(),
                text_styles: Vec::new(),
                checked: false,
                column_group: Some(1),
                column_index: 1,
                media_width: 1.0,
            },
        ],
    );

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    assert!(
        !collect_text_rects(&output, "☺  İkon ekle").is_empty(),
        "mobile page header must show ☺  İkon ekle without hover"
    );
    assert!(
        !collect_text_rects(&output, "🖼  Kapak ekle").is_empty(),
        "mobile page header must show 🖼  Kapak ekle without hover"
    );
    let props_header = *collect_text_rects(&output, "▸  PROPERTIES  ·  1")
        .first()
        .expect("collapsed mobile properties header");
    assert!(
        collect_text_rects(&output, "+  Add property").is_empty(),
        "mobile page properties must stay collapsed inline until tapped"
    );

    // Multi-column blocks stack vertically on mobile instead of crushing side-by-side.
    let left_rect = *collect_text_rects(&output, "Left column")
        .first()
        .expect("Left column text");
    let right_rect = *collect_text_rects(&output, "Right column")
        .first()
        .expect("Right column text");
    assert!(
        right_rect.min.y > left_rect.max.y,
        "mobile editor must stack multi-column blocks vertically (left={left_rect:?}, right={right_rect:?})"
    );

    // Tap the collapsed properties header to open the bottom sheet.
    for event in click_events(props_header.center()) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (sheet_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        !collect_text_rects(&sheet_output, "+  Add property").is_empty(),
        "mobile properties bottom sheet must show +  Add property without hover"
    );

    // Focus the number property input ("Empty (number)"), type "500+20", then blur by tapping the sheet header.
    let value_pos = collect_text_rects(&sheet_output, "Empty (number)")
        .first()
        .expect("Price empty number hint")
        .center();
    let blur_pos = collect_text_rects(&sheet_output, "PROPERTIES  ·  1")
        .first()
        .expect("properties bottom sheet header")
        .center();
    for event in click_events(value_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    run_editor_frame(
        &context,
        vec![Event::Text("500+20".to_owned())],
        &mut editor,
    );

    let mut blur_intents = Vec::new();
    for event in click_events(blur_pos) {
        let (_, frame_intents) = run_editor_frame(&context, vec![event], &mut editor);
        blur_intents.extend(frame_intents);
    }
    let (_, settle_intents) = run_editor_frame(&context, Vec::new(), &mut editor);
    blur_intents.extend(settle_intents);

    assert!(
        blur_intents.iter().any(|intent| {
            matches!(
                intent,
                Intent::Action(Action::SetPagePropertyValue {
                    page: 1,
                    property: 77,
                    value,
                }) if value == "520"
            )
        }),
        "blurring number expression '500+20' on mobile must emit evaluated value '520'"
    );
}

#[test]
fn mobile_sidebar_uses_touch_row_height_and_move_into_menu() {
    let context = mobile_context();
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(vec![
        make_page(1, None, "First Page", 0),
        make_page(2, None, "Target Folder", 1),
    ]);
    let palette = Palette::new(false);

    let mut output = None;
    for _ in 0..3 {
        let frame_output = context.run(mobile_input(Vec::new()), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                sidebar.show(ui, None, false, palette, true);
            });
        });
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    let first_rect = *collect_text_rects(&output, "First Page")
        .first()
        .expect("First Page row");
    let second_rect = *collect_text_rects(&output, "Target Folder")
        .first()
        .expect("Target Folder row");
    assert!(
        second_rect.center().y - first_rect.center().y >= 47.0,
        "mobile sidebar rows must have >=48px touch stride, got dy={}",
        second_rect.center().y - first_rect.center().y
    );

    let menu_pos = collect_text_rects(&output, "…")
        .first()
        .expect("First Page … handle")
        .center();
    for event in click_events(menu_pos) {
        let _ = context.run(mobile_input(vec![event]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                sidebar.show(ui, None, false, palette, true);
            });
        });
    }
    let menu_output = context.run(mobile_input(Vec::new()), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            sidebar.show(ui, None, false, palette, true);
        });
    });
    assert!(
        !collect_text_rects(&menu_output, "📁  Move into page…").is_empty(),
        "mobile sidebar page menu must expose 📁  Move into page…"
    );
}

#[test]
fn mobile_sidebar_scrolls_large_move_menu_without_laying_out_every_destination() {
    let context = mobile_context();
    let mut sidebar = Sidebar::default();
    let mut trashed_child = make_page(3, Some(1), "Trashed child", 0);
    trashed_child.trashed_by = Some(3);
    let mut pages = vec![
        make_page(1, None, "Source", 0),
        make_page(2, Some(1), "Child", 0),
        trashed_child,
        make_page(4, Some(3), "Grandchild", 0),
        make_page(10, None, "Destination folder", 1),
    ];
    pages.extend((11..=2010).map(|id| make_page(id, Some(10), &format!("Destination {id}"), id)));
    sidebar.set_pages(pages);
    let palette = Palette::new(false);
    let mut frame = |events| {
        let mut intents = Vec::new();
        let mut layouts = 0;
        let output = context.run(mobile_input(events), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                intents.extend(sidebar.show(ui, None, false, palette, true));
                layouts = ui.fonts(|fonts| fonts.num_galleys_in_cache());
            });
        });
        (output, intents, layouts)
    };

    frame(Vec::new());
    let (output, _, _) = frame(Vec::new());
    for event in click_events(collect_text_rects(&output, "…")[0].center()) {
        frame(vec![event]);
    }
    let (output, _, _) = frame(Vec::new());
    let menu_item = collect_text_rects(&output, "📁  Move into page…")[0].center();
    for event in click_events(menu_item) {
        frame(vec![event]);
    }
    let (output, _, layouts) = frame(Vec::new());
    assert!(collect_text_rects(&output, "Child").is_empty());
    assert!(collect_text_rects(&output, "Trashed child").is_empty());
    assert!(collect_text_rects(&output, "Grandchild").is_empty());
    assert!(layouts < 100, "menu laid out {layouts} text runs");

    let start = collect_text_rects(&output, "Destination 14")[0].center();
    let end = start - vec2(0.0, 225.0);
    frame(vec![
        touch_event(egui::TouchPhase::Start, start),
        Event::PointerMoved(start),
        Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    frame(vec![
        touch_event(egui::TouchPhase::Move, end),
        Event::PointerMoved(end),
    ]);
    for _ in 0..12 {
        frame(Vec::new());
    }
    frame(vec![
        touch_event(egui::TouchPhase::End, end),
        Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
        Event::PointerGone,
    ]);
    let (output, _, _) = frame(Vec::new());
    assert!(collect_text_rects(&output, "Destination 11").is_empty());
    let destination = collect_text_rects(&output, "Destination 22")[0].center();
    let mut intents = Vec::new();
    for event in click_events(destination) {
        intents.extend(frame(vec![event]).1);
    }
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(Action::MovePage(1, Some(22)))))
    );
}

#[test]
fn mobile_page_properties_stay_compact_and_whole_page_scrolls() {
    let context = mobile_context();
    let mut page = make_page(1, None, "Scrollable Mobile Page", 0);
    page.block_count = 40;
    let properties = vec![
        PageProperty {
            id: 1,
            name: "Status".to_owned(),
            kind: "status".to_owned(),
            options: vec![PropertyOption::new("Todo")],
            value: "Todo".to_owned(),
        },
        PageProperty {
            id: 2,
            name: "Priority".to_owned(),
            kind: "select".to_owned(),
            options: vec![PropertyOption::new("High")],
            value: "High".to_owned(),
        },
        PageProperty {
            id: 3,
            name: "Owner".to_owned(),
            kind: "text".to_owned(),
            options: Vec::new(),
            value: "Alice".to_owned(),
        },
        PageProperty {
            id: 4,
            name: "Due".to_owned(),
            kind: "date".to_owned(),
            options: Vec::new(),
            value: "2026-12-10".to_owned(),
        },
        PageProperty {
            id: 5,
            name: "Notes".to_owned(),
            kind: "text".to_owned(),
            options: Vec::new(),
            value: "Compact row".to_owned(),
        },
    ];
    let mut outline = Vec::new();
    let mut blocks = Vec::new();
    for idx in 0..page.block_count {
        let content = format!("Block {idx}");
        outline.push(BlockStub {
            id: (idx + 1) as i64,
            kind: BlockKind::Text,
            chars: content.len(),
            lines: 1,
            column_group: None,
            column_index: 0,
            column_width: 1.0,
            media_width: 1.0,
        });
        blocks.push(Block {
            id: (idx + 1) as i64,
            page_id: 1,
            position: idx,
            kind: BlockKind::Text,
            content,
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        });
    }

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties,
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        output = Some(frame_output);
    }
    let output = output.expect("warm-up frame");

    let title_rects = collect_text_rects(&output, "Scrollable Mobile Page");
    assert_eq!(title_rects.len(), 2, "breadcrumb and page title");
    let breadcrumb_rect = title_rects[0];
    let title_y_before = title_rects[1].min.y;
    let props_header_rect = *collect_text_rects(&output, "▸  PROPERTIES  ·  5")
        .first()
        .expect("collapsed mobile properties header");
    let props_header_y = props_header_rect.min.y;
    assert!(
        collect_text_rects(&output, "Alice").is_empty()
            && collect_text_rects(&output, "+  Add property").is_empty(),
        "mobile page properties must stay collapsed inline"
    );
    let first_block_rect = *collect_text_rects(&output, "Block 0")
        .first()
        .expect("Block 0");
    assert!(
        first_block_rect.min.y - props_header_y < 80.0,
        "collapsed mobile properties header must stay compact (<80px), got {}",
        first_block_rect.min.y - props_header_y
    );
    assert!(
        first_block_rect.min.y < 844.0,
        "first blocks must remain visible below properties on an 844px mobile screen, got y={}",
        first_block_rect.min.y
    );

    // Tapping the collapsed properties header opens them in a bottom sheet without expanding inline.
    for event in click_events(props_header_rect.center()) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (sheet_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    let sheet_title = *collect_text_rects(&sheet_output, "PROPERTIES  ·  5")
        .first()
        .expect("bottom sheet properties header");
    assert!(
        sheet_title.min.y > 200.0,
        "properties bottom sheet must be anchored near the bottom of the screen, got y={}",
        sheet_title.min.y
    );
    assert!(
        !collect_text_rects(&sheet_output, "Alice").is_empty()
            && !collect_text_rects(&sheet_output, "+  Add property").is_empty(),
        "properties bottom sheet must show property rows and add button"
    );
    let block_y_while_open = collect_text_rects(&sheet_output, "Block 0")
        .first()
        .expect("Block 0")
        .min
        .y;
    assert!(
        (block_y_while_open - first_block_rect.min.y).abs() < 1.0,
        "opening the mobile properties bottom sheet must not expand inline properties"
    );

    // Close the bottom sheet via its close button.
    let close_pos = collect_text_rects(&sheet_output, "✕")
        .into_iter()
        .find(|rect| (rect.center().y - sheet_title.center().y).abs() < 24.0)
        .expect("bottom sheet close button")
        .center();
    for event in click_events(close_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (closed_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        collect_text_rects(&closed_output, "Alice").is_empty(),
        "closing the bottom sheet must hide property rows"
    );

    // Re-open and close by tapping the dimmed backdrop above the sheet.
    for event in click_events(props_header_rect.center()) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (reopened_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(!collect_text_rects(&reopened_output, "Alice").is_empty());
    for event in click_events(Pos2::new(195.0, 80.0)) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (after_backdrop, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        collect_text_rects(&after_backdrop, "Alice").is_empty(),
        "tapping backdrop must dismiss the properties bottom sheet"
    );

    // Swipe upward starting over the properties area to scroll the whole page.
    let swipe_x = 180.0;
    let start_y = (props_header_y + 150.0).min(first_block_rect.min.y + 40.0);
    run_editor_frame(
        &context,
        vec![
            Event::PointerMoved(Pos2::new(swipe_x, start_y)),
            Event::PointerButton {
                pos: Pos2::new(swipe_x, start_y),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        &mut editor,
    );
    for y in [start_y - 40.0, start_y - 120.0, start_y - 200.0] {
        run_editor_frame(
            &context,
            vec![Event::PointerMoved(Pos2::new(swipe_x, y))],
            &mut editor,
        );
    }
    run_editor_frame(
        &context,
        vec![Event::PointerButton {
            pos: Pos2::new(swipe_x, start_y - 200.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        &mut editor,
    );
    let (scrolled_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    let scrolled_titles = collect_text_rects(&scrolled_output, "Scrollable Mobile Page");
    assert_eq!(scrolled_titles.first(), Some(&breadcrumb_rect));
    let title_moved_up = scrolled_titles
        .get(1)
        .is_none_or(|r| r.min.y < title_y_before - 100.0);
    assert!(
        title_moved_up,
        "swiping vertically over mobile page properties must scroll the whole page upward (before={title_y_before})"
    );

    // Focus a block TextEdit and swipe vertically over it to confirm focused TextEdit doesn't block scrolling.
    let block_pos = collect_text_rects(&scrolled_output, "Block 10")
        .first()
        .expect("Block 10")
        .center();
    for event in click_events(block_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (focused_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    let block4_y_before = collect_text_rects(&focused_out, "Block 10")
        .first()
        .expect("Block 10 before focused swipe")
        .min
        .y;
    run_editor_frame(
        &context,
        vec![
            Event::PointerMoved(block_pos),
            Event::PointerButton {
                pos: block_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        &mut editor,
    );
    for y in [block_pos.y - 60.0, block_pos.y - 140.0, block_pos.y - 220.0] {
        run_editor_frame(
            &context,
            vec![Event::PointerMoved(Pos2::new(block_pos.x, y))],
            &mut editor,
        );
    }
    run_editor_frame(
        &context,
        vec![Event::PointerButton {
            pos: Pos2::new(block_pos.x, block_pos.y - 220.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        &mut editor,
    );
    let (after_focused_swipe, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    let block4_moved_up = collect_text_rects(&after_focused_swipe, "Block 10")
        .first()
        .is_none_or(|r| r.min.y < block4_y_before - 100.0);
    assert!(
        block4_moved_up,
        "swiping vertically over a focused block TextEdit must still scroll the mobile page (before={block4_y_before})"
    );
}

fn find_media_menu_pos(output: &egui::FullOutput) -> Option<Pos2> {
    collect_text_rects(output, "⋯")
        .into_iter()
        .find(|r| r.center().y > 80.0)
        .map(|r| r.center())
}

#[test]
fn mobile_image_block_opens_zoomable_fullscreen_lightbox_and_closes_on_escape() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wide_path = dir.path().join("wide.png");
    let tall_path = dir.path().join("tall.png");
    image::RgbaImage::from_pixel(320, 160, image::Rgba([40, 140, 220, 255]))
        .save(&wide_path)
        .expect("save wide png");
    image::RgbaImage::from_pixel(160, 320, image::Rgba([220, 110, 40, 255]))
        .save(&tall_path)
        .expect("save tall png");

    let context = mobile_context();
    let mut page = make_page(1, None, "Media Page", 0);
    page.block_count = 4;
    let blocks = vec![
        Block {
            id: 1,
            page_id: 1,
            position: 0,
            kind: BlockKind::Text,
            content: "Above image".to_owned(),
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        },
        Block {
            id: 2,
            page_id: 1,
            position: 1,
            kind: BlockKind::Image,
            content: wide_path.to_string_lossy().into_owned(),
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        },
        Block {
            id: 3,
            page_id: 1,
            position: 2,
            kind: BlockKind::Text,
            content: "Below image".to_owned(),
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        },
        Block {
            id: 4,
            page_id: 1,
            position: 3,
            kind: BlockKind::Image,
            content: tall_path.to_string_lossy().into_owned(),
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 1.0,
        },
    ];
    let outline = blocks
        .iter()
        .map(|b| BlockStub {
            id: b.id,
            kind: b.kind,
            chars: b.content.len(),
            lines: 1,
            column_group: None,
            column_index: 0,
            column_width: 1.0,
            media_width: b.media_width,
        })
        .collect();

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);

    let mut output = None;
    for _ in 0..40 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        let above_bottom = collect_text_rects(&frame_output, "Above image")
            .first()
            .map(|r| r.max.y);
        let below_top = collect_text_rects(&frame_output, "Below image")
            .first()
            .map(|r| r.min.y);
        output = Some(frame_output);
        if let (Some(a), Some(b)) = (above_bottom, below_top)
            && b - a < 220.0
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let output = output.expect("warmed image frame");
    assert!(
        !has_text_containing(&output, "Could not load image"),
        "valid PNG must decode cleanly"
    );

    let above_bottom = collect_text_rects(&output, "Above image")
        .first()
        .expect("Above image label")
        .max
        .y;
    let below_top = collect_text_rects(&output, "Below image")
        .first()
        .expect("Below image label")
        .min
        .y;
    let image_block_span = below_top - above_bottom;
    assert!(
        image_block_span < 220.0,
        "2:1 wide image on mobile must shrink vertically instead of fixed 320px box, span={image_block_span}"
    );

    // Tap the wide image card to open the fullscreen lightbox.
    let tap_pos = Pos2::new(180.0, (above_bottom + below_top) * 0.5);
    for event in click_events(tap_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (lightbox_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        has_text_containing(&lightbox_out, "wide.png  (1 / 2)"),
        "fullscreen lightbox must display filename and gallery index"
    );
    assert!(
        !collect_text_rects(&lightbox_out, "100%").is_empty(),
        "fullscreen lightbox must show 100% zoom pill"
    );
    assert!(
        !collect_text_rects(&lightbox_out, "✕ Close").is_empty(),
        "fullscreen lightbox must show ✕ Close button"
    );

    // Zoom in via + button -> percentage increases from 100% to 125%.
    let plus_pos = collect_text_rects(&lightbox_out, "+")
        .first()
        .expect("+ zoom button")
        .center();
    for event in click_events(plus_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (zoomed_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        !collect_text_rects(&zoomed_out, "125%").is_empty(),
        "tapping + in lightbox must zoom to 125%"
    );
    assert!(
        !collect_text_rects(&zoomed_out, "Reset").is_empty(),
        "zooming in must show Reset button"
    );

    // Navigate to next image via › button -> shows tall.png (2 / 2) and resets zoom to 100%.
    let next_pos = collect_text_rects(&zoomed_out, "›")
        .last()
        .expect("next gallery button")
        .center();
    for event in click_events(next_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (next_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    assert!(
        has_text_containing(&next_out, "tall.png  (2 / 2)"),
        "next gallery button must advance to tall.png (2 / 2)"
    );
    assert!(
        !collect_text_rects(&next_out, "100%").is_empty(),
        "advancing gallery must reset zoom to 100%"
    );

    // Escape closes the lightbox cleanly.
    let (closed_out, _) = run_editor_frame(
        &context,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        &mut editor,
    );
    assert!(
        collect_text_rects(&closed_out, "✕ Close").is_empty(),
        "Escape must close the fullscreen lightbox"
    );
}

#[test]
fn mobile_corrupt_image_shows_error_instead_of_spinning() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corrupt_path = dir.path().join("broken.png");
    std::fs::write(&corrupt_path, b"not valid png bytes").expect("write corrupt png");

    let context = mobile_context();
    let mut page = make_page(2, None, "Corrupt Image", 0);
    page.block_count = 1;
    let blocks = vec![Block {
        id: 10,
        page_id: 2,
        position: 0,
        kind: BlockKind::Image,
        content: corrupt_path.to_string_lossy().into_owned(),
        text_styles: Vec::new(),
        checked: false,
        column_group: None,
        column_index: 0,
        media_width: 1.0,
    }];
    let outline = vec![BlockStub {
        id: 10,
        kind: BlockKind::Image,
        chars: blocks[0].content.len(),
        lines: 1,
        column_group: None,
        column_index: 0,
        column_width: 1.0,
        media_width: 1.0,
    }];

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);

    let mut output = None;
    for _ in 0..40 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        let failed_shown = has_text_containing(&frame_output, "Could not load image");
        output = Some(frame_output);
        if failed_shown {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let output = output.expect("corrupt image frame");
    assert!(
        has_text_containing(&output, "Could not load image"),
        "corrupt image must show error card instead of spinning forever"
    );
}

#[test]
fn mobile_media_menu_updates_size_and_shows_actions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let valid_path = dir.path().join("photo.png");
    image::RgbaImage::from_pixel(120, 120, image::Rgba([60, 190, 90, 255]))
        .save(&valid_path)
        .expect("save valid png");

    let context = mobile_context();
    let mut page = make_page(3, None, "Media Menu", 0);
    page.block_count = 1;
    let blocks = vec![Block {
        id: 20,
        page_id: 3,
        position: 0,
        kind: BlockKind::Image,
        content: valid_path.to_string_lossy().into_owned(),
        text_styles: Vec::new(),
        checked: false,
        column_group: None,
        column_index: 0,
        media_width: 1.0,
    }];
    let outline = vec![BlockStub {
        id: 20,
        kind: BlockKind::Image,
        chars: blocks[0].content.len(),
        lines: 1,
        column_group: None,
        column_index: 0,
        column_width: 1.0,
        media_width: 1.0,
    }];

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);

    let mut output = None;
    for _ in 0..40 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        let ready = !has_text_containing(&frame_output, "Could not load image")
            && find_media_menu_pos(&frame_output).is_some();
        output = Some(frame_output);
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let output = output.expect("media frame");
    let menu_pos = find_media_menu_pos(&output).expect("media card ⋯ button");
    for event in click_events(menu_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (menu_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    for expected in [
        "🔍  View full screen",
        "Size: Small (40%)",
        "Size: Medium (70%)",
        "Size: Full (100%)",
        "🖼  Replace media…",
        "🗑  Delete block",
    ] {
        assert!(
            !collect_text_rects(&menu_out, expected).is_empty(),
            "mobile media menu must include {expected}"
        );
    }

    let small_pos = collect_text_rects(&menu_out, "Size: Small (40%)")
        .first()
        .expect("Small size menu item")
        .center();
    let mut resize_intents = Vec::new();
    for event in click_events(small_pos) {
        let (_, frame_intents) = run_editor_frame(&context, vec![event], &mut editor);
        resize_intents.extend(frame_intents);
    }
    assert!(
        resize_intents.iter().any(|intent| matches!(
            intent,
            Intent::BlockChanged(block) if block.id == 20 && (block.media_width - 0.40).abs() < 0.01
        )),
        "selecting Size: Small (40%) must emit BlockChanged with media_width=0.40"
    );
}

#[test]
fn mobile_video_block_renders_touch_play_control() {
    let dir = tempfile::tempdir().expect("tempdir");
    let video_path = dir.path().join("clip.mp4");
    std::fs::write(&video_path, b"fake mp4").expect("write dummy mp4");

    let context = mobile_context();
    let mut page = make_page(4, None, "Video Page", 0);
    page.block_count = 1;
    let blocks = vec![Block {
        id: 30,
        page_id: 4,
        position: 0,
        kind: BlockKind::Video,
        content: video_path.to_string_lossy().into_owned(),
        text_styles: Vec::new(),
        checked: false,
        column_group: None,
        column_index: 0,
        media_width: 1.0,
    }];
    let outline = vec![BlockStub {
        id: 30,
        kind: BlockKind::Video,
        chars: blocks[0].content.len(),
        lines: 1,
        column_group: None,
        column_index: 0,
        column_width: 1.0,
        media_width: 1.0,
    }];

    let mut editor = Editor::default();
    editor.bind(
        Document {
            page,
            outline,
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(0, blocks);

    let mut output = None;
    for _ in 0..3 {
        let (frame_output, _) = run_editor_frame(&context, Vec::new(), &mut editor);
        output = Some(frame_output);
    }
    let output = output.expect("video frame");
    assert!(
        has_text_containing(&output, "clip.mp4"),
        "video card must display video filename"
    );
    assert!(
        !collect_text_rects(&output, "▶ Play").is_empty(),
        "video block must render touch ▶ Play control"
    );
}
