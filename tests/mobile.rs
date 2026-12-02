use std::collections::HashMap;

use eframe::egui;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use noteon::domain::model::{
    Block, BlockKind, BlockStub, DatabaseData, DatabaseProperty, DatabaseRow, DatabaseView,
    DatabaseViewSettings, Document, Page, PageId, PageProperty, PropertyOption,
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
                &[],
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
    assert!(
        !collect_text_rects(&output, "+  Add property").is_empty(),
        "mobile page properties must show +  Add property without hover"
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

    // Focus the number property input ("Empty (number)"), type "500+20", then blur by tapping the page title.
    let value_pos = collect_text_rects(&output, "Empty (number)")
        .first()
        .expect("Price empty number hint")
        .center();
    let title_pos = collect_text_rects(&output, "Mobile Note")
        .first()
        .expect("Mobile Note page title")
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
    for event in click_events(title_pos) {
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
fn mobile_page_properties_stay_compact_and_whole_page_scrolls() {
    let context = mobile_context();
    let mut page = make_page(1, None, "Scrollable Mobile Page", 0);
    page.block_count = 20;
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
    for idx in 0..20 {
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

    let title_y_before = collect_text_rects(&output, "Scrollable Mobile Page")
        .first()
        .expect("page title")
        .min
        .y;
    let props_header_y = collect_text_rects(&output, "▾  PROPERTIES  ·  5")
        .first()
        .expect("properties header")
        .min
        .y;
    let first_block_rect = *collect_text_rects(&output, "Block 0")
        .first()
        .expect("Block 0");
    assert!(
        first_block_rect.min.y - props_header_y < 300.0,
        "5 mobile properties + Created + Add must stay compact (<300px), got {}",
        first_block_rect.min.y - props_header_y
    );
    assert!(
        first_block_rect.min.y < 844.0,
        "first blocks must remain visible below properties on an 844px mobile screen, got y={}",
        first_block_rect.min.y
    );

    // Swipe upward starting over the properties area to scroll the whole page.
    let swipe_x = 180.0;
    let start_y = (props_header_y + 150.0).min(first_block_rect.min.y - 10.0);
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
    let title_moved_up = collect_text_rects(&scrolled_output, "Scrollable Mobile Page")
        .first()
        .is_none_or(|r| r.min.y < title_y_before - 100.0);
    assert!(
        title_moved_up,
        "swiping vertically over mobile page properties must scroll the whole page upward (before={title_y_before})"
    );

    // Focus a block TextEdit and swipe vertically over it to confirm focused TextEdit doesn't block scrolling.
    let block_pos = collect_text_rects(&scrolled_output, "Block 4")
        .first()
        .expect("Block 4")
        .center();
    for event in click_events(block_pos) {
        run_editor_frame(&context, vec![event], &mut editor);
    }
    let (focused_out, _) = run_editor_frame(&context, Vec::new(), &mut editor);
    let block4_y_before = collect_text_rects(&focused_out, "Block 4")
        .first()
        .expect("Block 4 before focused swipe")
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
    let block4_moved_up = collect_text_rects(&after_focused_swipe, "Block 4")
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
        .first()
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
