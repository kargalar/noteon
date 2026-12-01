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
    let mut intents = Vec::new();
    let palette = Palette::new(false);
    let output = context.run(mobile_input(events), |ctx| {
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

    // Touch controls and record open affordance must be visible with zero hover.
    let open_buttons = collect_text_rects(&output, "↗");
    assert!(
        open_buttons.len() >= 3,
        "expected always-visible ↗ buttons on mobile table rows, found {}",
        open_buttons.len()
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

    // Single tap on the first always-visible ↗ button opens row 10 without hover.
    let mut intents = Vec::new();
    for event in click_events(open_buttons[0].center()) {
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
        "tapping mobile table ↗ button must open page 10"
    );

    // Single tap on a row title ("Beta Task") opens page 11 directly.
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
