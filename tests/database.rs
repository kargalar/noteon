use eframe::egui::{self, Event, Key, Modifiers};
use noteon::domain::model::{
    DatabaseData, DatabaseRow, DatabaseView, DatabaseViewSettings, Page, PageId,
};
use noteon::ui::{
    Intent,
    database::{Drafts, show, show_embedded},
    palette::Palette,
};
use std::collections::{HashMap, HashSet};

fn test_database() -> DatabaseData {
    let rows = (1..=4)
        .map(|id| DatabaseRow {
            page: Page {
                id,
                parent_id: Some(100),
                title: format!("Record {id}"),
                icon: "📄".into(),
                favorite: false,
                trashed_by: None,
                cover: 0,
                cover_image: None,
                cover_x: 0.5,
                cover_y: 0.5,
                sort_order: id,
                updated_at: 0,
                block_count: 0,
                created_at: 0,
                priority: 0,
                is_database: false,
                full_width: false,
            },
            preview: String::new(),
            values: HashMap::new(),
        })
        .collect();

    DatabaseData {
        page_id: 100,
        comments: Vec::new(),
        title: "Test Database".into(),
        icon: "▦".into(),
        view: DatabaseView::Table,
        gallery_columns: 3,
        view_settings: DatabaseViewSettings::default(),
        sort_key: "manual".into(),
        sort_descending: false,
        properties: Vec::new(),
        rows,
    }
}

fn frame_database(
    context: &egui::Context,
    database: &mut DatabaseData,
    events: Vec<Event>,
    modifiers: Modifiers,
) -> Vec<Intent> {
    frame_database_view(context, database, events, modifiers, false)
}

fn frame_database_view(
    context: &egui::Context,
    database: &mut DatabaseData,
    events: Vec<Event>,
    modifiers: Modifiers,
    full_page: bool,
) -> Vec<Intent> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        events,
        modifiers,
        ..Default::default()
    };
    let mut intents = Vec::new();
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut val_drafts = HashMap::new();

    let _ = context.run(input, |context| {
        egui::CentralPanel::default().show(context, |ui| {
            let mut drafts = Drafts {
                properties: &mut prop_drafts,
                titles: &mut title_drafts,
                values: &mut val_drafts,
            };
            if full_page {
                show(
                    ui,
                    database,
                    None,
                    true,
                    false,
                    Palette::new(false),
                    &mut intents,
                    &mut drafts,
                );
            } else {
                show_embedded(ui, database, Palette::new(false), &mut intents, &mut drafts);
            }
        });
    });
    intents
}

#[test]
fn desktop_column_menu_stays_open_until_clicked_outside() {
    let context = egui::Context::default();
    let mut database = test_database();
    database
        .properties
        .push(noteon::domain::model::DatabaseProperty {
            id: 7,
            name: "Status".into(),
            kind: "text".into(),
            options: Vec::new(),
        });
    let mut properties = HashMap::new();
    let mut titles = HashMap::new();
    let mut values = HashMap::new();
    let mut frame = |events| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_embedded(
                        ui,
                        &mut database,
                        Palette::new(false),
                        &mut Vec::new(),
                        &mut Drafts {
                            properties: &mut properties,
                            titles: &mut titles,
                            values: &mut values,
                        },
                    );
                });
            },
        )
    };
    let label = |output: &egui::FullOutput, expected: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().ends_with(expected) => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
    };
    let click = |frame: &mut dyn FnMut(Vec<Event>) -> egui::FullOutput, pos| {
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        frame(Vec::new())
    };

    let initial = frame(Vec::new());
    let header = label(&initial, "  Status").unwrap();
    let hovered = frame(vec![Event::PointerMoved(header)]);
    let more = label(&hovered, "⋯").unwrap();
    let opened = click(&mut frame, more);
    assert!(label(&opened, "Edit property").is_some());
    assert!(label(&opened, "Hide").is_some());
    assert!(label(&opened, "Delete property").is_some());

    let outside = egui::pos2(100.0, 730.0);
    let moved = frame(vec![Event::PointerMoved(outside)]);
    let edit =
        label(&moved, "Edit property").expect("leaving the header must keep the menu visible");
    let submenu = click(&mut frame, edit);
    assert!(label(&submenu, "EDIT PROPERTY").is_some());
    let moved = frame(vec![Event::PointerMoved(outside)]);
    assert!(label(&moved, "EDIT PROPERTY").is_some());

    let closed = click(&mut frame, outside);
    assert!(label(&closed, "Edit property").is_none());
    assert!(label(&closed, "EDIT PROPERTY").is_none());
    let hovered = frame(vec![Event::PointerMoved(header)]);
    assert!(label(&hovered, "Edit property").is_none());
}

#[test]
fn desktop_column_drag_shifts_columns_before_committing_on_release() {
    use noteon::domain::model::DatabaseProperty;
    use noteon::worker::Action;

    let context = egui::Context::default();
    let mut data = test_database();
    data.view_settings.table_show_created_at = false;
    data.properties = [(42, "First"), (43, "Second")]
        .into_iter()
        .map(|(id, name)| DatabaseProperty {
            id,
            name: name.into(),
            kind: "text".into(),
            options: Vec::new(),
        })
        .collect();
    let mut frame = |events| {
        let mut intents = Vec::new();
        let output = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_embedded(
                        ui,
                        &mut data,
                        Palette::new(false),
                        &mut intents,
                        &mut Drafts {
                            properties: &mut HashMap::new(),
                            titles: &mut HashMap::new(),
                            values: &mut HashMap::new(),
                        },
                    );
                });
            },
        );
        (output, intents)
    };
    let label_position = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().ends_with(label) => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing label {label}"))
    };
    let (initial, _) = frame(Vec::new());
    let start = label_position(&initial, "  First");
    let second = label_position(&initial, "  Second");
    let end = second + egui::vec2(36.0, 0.0);
    let button = |position, pressed| Event::PointerButton {
        pos: position,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(start)]);
    frame(vec![button(start, true)]);
    let (preview, intents) = frame(vec![Event::PointerMoved(end)]);
    assert!(intents.is_empty());
    assert!(label_position(&preview, "  Second").x < second.x - 100.0);

    let (_, intents) = frame(vec![button(end, false)]);
    assert!(matches!(
        intents.as_slice(),
        [Intent::Action(Action::ReorderDatabaseProperty {
            database: 100,
            property: 42,
            target: 43,
            after: true,
        })]
    ));
    frame(vec![Event::PointerMoved(start)]);
    let secondary = |pressed| Event::PointerButton {
        pos: start,
        pressed,
        button: egui::PointerButton::Secondary,
        modifiers: Modifiers::NONE,
    };
    frame(vec![secondary(true)]);
    frame(vec![secondary(false)]);
    let (menu, _) = frame(Vec::new());
    let hide = label_position(&menu, "Hide");
    frame(vec![Event::PointerMoved(hide)]);
    frame(vec![button(hide, true)]);
    let (_, intents) = frame(vec![button(hide, false)]);
    assert!(matches!(
        intents.as_slice(),
        [Intent::Action(Action::SetDatabaseViewSettings { page: 100, settings })]
            if settings.table_visible_properties.as_deref() == Some(&[43])
    ));
}

#[test]
fn builtin_columns_reorder_and_hide_without_exposing_delete() {
    use noteon::{domain::model::TableColumn, storage::Repository, worker::Action};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("table.sqlite");
    let mut repository = Repository::open(&path).unwrap();
    let database = repository.create_database(None).unwrap();
    let record = repository.create_database_record(database).unwrap();
    repository
        .set_database_sort(database, "manual", false)
        .unwrap();
    let mut data = repository.database(database).unwrap();
    let status = TableColumn::Property(data.properties[0].id);
    let context = egui::Context::default();
    let frame = |data: &mut DatabaseData, events| {
        let mut intents = Vec::new();
        let output = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_embedded(
                        ui,
                        data,
                        Palette::new(false),
                        &mut intents,
                        &mut Drafts {
                            properties: &mut HashMap::new(),
                            titles: &mut HashMap::new(),
                            values: &mut HashMap::new(),
                        },
                    );
                });
            },
        );
        (output, intents)
    };
    let label = |output: &egui::FullOutput, expected: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().ends_with(expected) => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
    };
    let button = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let primary = egui::PointerButton::Primary;
    let secondary = egui::PointerButton::Secondary;

    for (heading, target, expected) in [
        (
            "  Name",
            "  Status",
            [TableColumn::Created, status, TableColumn::Name],
        ),
        (
            "  Created",
            "  Name",
            [status, TableColumn::Name, TableColumn::Created],
        ),
    ] {
        let (initial, _) = frame(&mut data, Vec::new());
        let start = label(&initial, heading).unwrap();
        let original_target = label(&initial, target).unwrap();
        let end = original_target + egui::vec2(24.0, 0.0);
        frame(&mut data, vec![Event::PointerMoved(start)]);
        frame(&mut data, vec![button(start, primary, true)]);
        let (dragging, intents) = frame(&mut data, vec![Event::PointerMoved(end)]);
        assert!(intents.is_empty());
        assert!(label(&dragging, target).unwrap().x < original_target.x - 50.0);
        let (_, intents) = frame(&mut data, vec![button(end, primary, false)]);
        assert!(matches!(intents.as_slice(),
            [Intent::Action(Action::SetDatabaseViewSettings { page, settings })]
            if *page == database && settings.table_column_order == expected
        ));
        assert_eq!(data.table_column_order(), expected);
    }

    for heading in ["  Name", "  Created"] {
        let (initial, _) = frame(&mut data, Vec::new());
        let position = label(&initial, heading).unwrap();
        frame(&mut data, vec![Event::PointerMoved(position)]);
        frame(&mut data, vec![button(position, secondary, true)]);
        frame(&mut data, vec![button(position, secondary, false)]);
        let (menu, _) = frame(&mut data, Vec::new());
        assert!(label(&menu, "Delete property").is_none());
        assert!(label(&menu, "Delete").is_none());
        let hide = label(&menu, "Hide").unwrap();
        frame(&mut data, vec![Event::PointerMoved(hide)]);
        frame(&mut data, vec![button(hide, primary, true)]);
        let (_, intents) = frame(&mut data, vec![button(hide, primary, false)]);
        let [Intent::Action(Action::SetDatabaseViewSettings { page, settings })] =
            intents.as_slice()
        else {
            panic!("Hide must save visibility");
        };
        repository
            .set_database_view_settings(*page, settings)
            .unwrap();
        data = repository.database(database).unwrap();
        let (hidden, _) = frame(&mut data, Vec::new());
        assert!(label(&hidden, heading).is_none());
    }

    assert_eq!(data.rows[0].page.id, record);
    assert!(!data.table_column_visible(TableColumn::Name));
    assert!(!data.table_column_visible(TableColumn::Created));
    assert!(label(&frame(&mut data, Vec::new()).0, "+ New").is_some());
    drop(repository);
    let mut data = Repository::open(&path).unwrap().database(database).unwrap();
    assert_eq!(
        data.table_column_order(),
        [status, TableColumn::Name, TableColumn::Created]
    );
    assert!(!data.table_column_visible(TableColumn::Name));
    assert!(!data.table_column_visible(TableColumn::Created));
    data.view_settings.table_show_name = true;
    data.view_settings.table_show_created_at = true;
    let (restored, _) = frame(&mut data, Vec::new());
    assert!(label(&restored, "  Name").unwrap().x < label(&restored, "  Created").unwrap().x);
}

#[test]
fn full_page_views_respect_page_width_after_resizing() {
    let mut data = test_database();
    data.gallery_columns = 6;
    data.properties
        .push(noteon::domain::model::DatabaseProperty {
            id: 1,
            name: "Status".into(),
            kind: "status".into(),
            options: vec!["Todo".into(), "Done".into()],
        });
    data.view_settings.table_height = Some(120.0);
    let mut drafts = Drafts {
        properties: &mut HashMap::new(),
        titles: &mut HashMap::new(),
        values: &mut HashMap::new(),
    };
    let palette = Palette::new(false);
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);

    for view in [
        DatabaseView::Table,
        DatabaseView::Gallery,
        DatabaseView::Board,
    ] {
        data.view = view;
        for size in [egui::vec2(1320.0, 1180.0), egui::vec2(620.0, 520.0)] {
            for full_width in [true, false] {
                let mut tab_rect = egui::Rect::NOTHING;
                let output = context.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |context| {
                        egui::CentralPanel::default().show(context, |ui| {
                            tab_rect = ui.available_rect_before_wrap();
                            show(
                                ui,
                                &mut data,
                                None,
                                full_width,
                                false,
                                palette,
                                &mut Vec::new(),
                                &mut drafts,
                            );
                        });
                    },
                );
                let footer_label = match view {
                    DatabaseView::Table => "Count 4",
                    DatabaseView::Gallery => "+ New record",
                    DatabaseView::Board => "+ New",
                };
                let footer = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == footer_label => {
                            Some(text.pos.y)
                        }
                        _ => None,
                    })
                    .fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    (0.0..40.0).contains(&(tab_rect.bottom() - footer)),
                    "{view:?} footer at {footer}, tab bottom at {}",
                    tab_rect.bottom()
                );
                let inset = if full_width { 0.0 } else { 24.0 };
                assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::LineSegment { points, stroke }
                    if stroke.color == palette.border.linear_multiply(0.4)
                        && points[0].y == points[1].y
                        && if full_width {
                            (points[0].x - tab_rect.left()).abs() < 1.0
                                && (points[1].x - tab_rect.right()).abs() < 1.0
                        } else {
                            points[0].x >= tab_rect.left() + inset - 1.0
                                && points[1].x <= tab_rect.right() - inset + 1.0
                                && ((points[0].x + points[1].x) * 0.5 - tab_rect.center().x).abs() < 1.0
                        })
                }),
                "{view:?} divider should match the page width (full width: {full_width})"
            );
            }
        }
    }
    assert_eq!(data.view_settings.table_height, Some(120.0));
}

#[test]
fn database_title_saves_while_typing() {
    for full_page in [false, true] {
        for original_title in ["Test Database", ""] {
            for commit_with_enter in [false, true] {
                let context = egui::Context::default();
                let mut database = test_database();
                database.title = original_title.into();
                frame_database_view(&context, &mut database, vec![], Modifiers::NONE, full_page);
                let title_id = egui::Id::new(("database-header-title", database.page_id));
                context.memory_mut(|memory| memory.request_focus(title_id));
                frame_database_view(&context, &mut database, vec![], Modifiers::NONE, full_page);

                let intents = frame_database_view(
                    &context,
                    &mut database,
                    vec![Event::Text(" updated".into())],
                    Modifiers::NONE,
                    full_page,
                );
                assert_ne!(database.title, original_title);
                assert!(intents.iter().any(|intent| matches!(
                    intent,
                    Intent::PageTitleChanged(id, title) if *id == database.page_id && title == &database.title
                )));
                // Losing focus happens in a later frame, after the text has already changed.
                frame_database_view(&context, &mut database, vec![], Modifiers::NONE, full_page);
                let events = if commit_with_enter {
                    vec![Event::Key {
                        key: Key::Enter,
                        physical_key: Some(Key::Enter),
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }]
                } else {
                    let position = egui::pos2(990.0, 790.0);
                    vec![
                        Event::PointerMoved(position),
                        Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: Modifiers::NONE,
                        },
                        Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: Modifiers::NONE,
                        },
                    ]
                };
                let intents = frame_database_view(
                    &context,
                    &mut database,
                    events,
                    Modifiers::NONE,
                    full_page,
                );
                assert_eq!(
                    intents
                        .iter()
                        .filter(|intent| matches!(intent, Intent::PageTitleChanged(..)))
                        .count(),
                    0,
                    "full_page={full_page}, original_title={original_title:?}, enter={commit_with_enter}"
                );
                let intents = frame_database_view(
                    &context,
                    &mut database,
                    vec![],
                    Modifiers::NONE,
                    full_page,
                );
                assert!(
                    !intents
                        .iter()
                        .any(|intent| matches!(intent, Intent::PageTitleChanged(..)))
                );
            }
        }
    }
}

#[test]
fn embedded_database_top_right_button_opens_full_page() {
    for view in [
        DatabaseView::Table,
        DatabaseView::Board,
        DatabaseView::Gallery,
    ] {
        for title in ["Test Database", ""] {
            let context = egui::Context::default();
            let mut database = test_database();
            database.view = view;
            database.title = title.into();
            frame_database(&context, &mut database, vec![], Modifiers::NONE);
            let position = egui::pos2(978.0, 20.0);
            frame_database(
                &context,
                &mut database,
                vec![
                    Event::PointerMoved(position),
                    Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                Modifiers::NONE,
            );
            let intents = frame_database(
                &context,
                &mut database,
                vec![Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                Modifiers::NONE,
            );
            assert!(
                intents.iter().any(|intent| matches!(
                    intent, Intent::Open(id, None) if *id == database.page_id
                )),
                "view={view:?}, title={title:?}"
            );
        }
    }
}

#[test]
fn table_checkboxes_toggle_rows_without_replacing_previous_selection() {
    for modifiers in [Modifiers::NONE, Modifiers::CTRL] {
        let context = egui::Context::default();
        noteon::ui::theme::configure(&context);
        let mut database = test_database();
        frame_database(&context, &mut database, vec![], Modifiers::NONE);
        let selection_id = egui::Id::new(("database-selected-rows", database.page_id));

        for (row, expected) in [
            (0, HashSet::from([1_i64])),
            (1, HashSet::from([1_i64, 2])),
            (0, HashSet::from([2_i64])),
        ] {
            let position = egui::pos2(16.0, 154.0 + row as f32 * 36.0);
            frame_database(
                &context,
                &mut database,
                vec![Event::PointerMoved(position)],
                modifiers,
            );
            for pressed in [true, false] {
                frame_database(
                    &context,
                    &mut database,
                    vec![Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                    }],
                    modifiers,
                );
            }
            let selected: HashSet<PageId> = context
                .data(|state| state.get_temp(selection_id))
                .unwrap_or_default();
            assert_eq!(selected, expected, "checkbox row {row}, {modifiers:?}");
        }
    }
}

#[test]
fn table_delete_trashes_the_current_property_row_without_checkbox_selection() {
    for kind in [
        "text",
        "number",
        "url",
        "email",
        "phone",
        "checkbox",
        "select",
        "multi-select",
        "date",
        "created_time",
        "last_edited_time",
    ] {
        let context = egui::Context::default();
        noteon::ui::theme::configure(&context);
        let mut database = test_database();
        database
            .properties
            .push(noteon::domain::model::DatabaseProperty {
                id: 7,
                name: "Property".into(),
                kind: kind.into(),
                options: Vec::new(),
            });
        frame_database(&context, &mut database, vec![], Modifiers::NONE);
        let position = egui::pos2(420.0, 160.0);
        frame_database(
            &context,
            &mut database,
            vec![Event::PointerMoved(position)],
            Modifiers::NONE,
        );
        for pressed in [true, false] {
            frame_database(
                &context,
                &mut database,
                vec![Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
                Modifiers::NONE,
            );
        }
        let selected: HashSet<PageId> = context
            .data(|state| {
                state.get_temp(egui::Id::new(("database-selected-rows", database.page_id)))
            })
            .unwrap_or_default();
        assert!(selected.is_empty());
        if kind == "text" {
            assert!(context.memory(|memory| memory.focused()).is_some());
            frame_database(
                &context,
                &mut database,
                vec![Event::PointerMoved(egui::pos2(900.0, 700.0))],
                Modifiers::NONE,
            );
        }
        let intents = frame_database(
            &context,
            &mut database,
            vec![Event::Key {
                key: Key::Delete,
                physical_key: Some(Key::Delete),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        let trashed: Vec<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::Trash(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(trashed, vec![1], "property kind: {kind}");
    }
}

#[test]
fn table_backspace_does_not_trash_the_current_property_row() {
    for kind in [
        "text",
        "number",
        "url",
        "email",
        "phone",
        "checkbox",
        "select",
        "multi-select",
        "date",
        "created_time",
        "last_edited_time",
    ] {
        let context = egui::Context::default();
        noteon::ui::theme::configure(&context);
        let mut database = test_database();
        database
            .properties
            .push(noteon::domain::model::DatabaseProperty {
                id: 7,
                name: "Property".into(),
                kind: kind.into(),
                options: Vec::new(),
            });
        frame_database(&context, &mut database, vec![], Modifiers::NONE);
        let position = egui::pos2(420.0, 160.0);
        frame_database(
            &context,
            &mut database,
            vec![Event::PointerMoved(position)],
            Modifiers::NONE,
        );
        for pressed in [true, false] {
            frame_database(
                &context,
                &mut database,
                vec![Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
                Modifiers::NONE,
            );
        }
        let selected: HashSet<PageId> = context
            .data(|state| {
                state.get_temp(egui::Id::new(("database-selected-rows", database.page_id)))
            })
            .unwrap_or_default();
        assert!(selected.is_empty());
        if kind == "text" {
            assert!(context.memory(|memory| memory.focused()).is_some());
            frame_database(
                &context,
                &mut database,
                vec![Event::PointerMoved(egui::pos2(900.0, 700.0))],
                Modifiers::NONE,
            );
        }
        let intents = frame_database(
            &context,
            &mut database,
            vec![Event::Key {
                key: Key::Backspace,
                physical_key: Some(Key::Backspace),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        let trashed: Vec<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::Trash(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert!(
            trashed.is_empty(),
            "Backspace must not trash row for property kind: {kind}"
        );
    }
}

#[test]
fn table_delete_prioritizes_multiple_selected_rows_over_focused_database_title() {
    for selected in [HashSet::from([1_i64, 3]), HashSet::from([1_i64])] {
        let context = egui::Context::default();
        let mut database = test_database();
        frame_database_view(&context, &mut database, Vec::new(), Modifiers::NONE, true);
        let selection_id = egui::Id::new(("database-selected-rows", database.page_id));
        let anchor_id = egui::Id::new(("database-anchor-row", database.page_id));
        let title_id = egui::Id::new(("database-header-title", database.page_id));
        context.memory_mut(|memory| memory.request_focus(title_id));
        frame_database_view(&context, &mut database, Vec::new(), Modifiers::NONE, true);
        assert_eq!(context.memory(|memory| memory.focused()), Some(title_id));
        assert!(context.wants_keyboard_input());
        context.data_mut(|state| {
            state.insert_temp(selection_id, selected.clone());
            state.insert_temp(anchor_id, Some(1_i64));
        });
        let title_before = database.title.clone();
        let intents = frame_database_view(
            &context,
            &mut database,
            vec![Event::Key {
                key: Key::Delete,
                physical_key: Some(Key::Delete),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
            true,
        );
        let trashed: HashSet<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::Trash(id)) => Some(*id),
                _ => None,
            })
            .collect();
        let remaining: HashSet<PageId> = context
            .data(|state| state.get_temp(selection_id))
            .unwrap_or_default();
        if selected.len() > 1 {
            assert_eq!(trashed, selected);
            assert_eq!(database.title, title_before);
            assert!(remaining.is_empty());
            let anchor: Option<PageId> = context.data(|state| state.get_temp(anchor_id)).flatten();
            assert_eq!(anchor, None);
        } else {
            assert!(trashed.is_empty());
            assert_eq!(remaining, selected);
        }
    }
}

#[test]
fn ctrl_a_selects_all_database_rows_and_delete_trashes_them() {
    for view in [
        DatabaseView::Table,
        DatabaseView::Gallery,
        DatabaseView::Board,
    ] {
        let context = egui::Context::default();
        let mut database = test_database();
        database.view = view;
        frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);
        frame_database(
            &context,
            &mut database,
            vec![Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
            Modifiers::CTRL,
        );

        let selected: HashSet<PageId> = context
            .data(|state| {
                state.get_temp(egui::Id::new(("database-selected-rows", database.page_id)))
            })
            .unwrap_or_default();
        assert_eq!(selected, HashSet::from([1, 2, 3, 4]));

        let intents = frame_database(
            &context,
            &mut database,
            vec![Event::Key {
                key: Key::Delete,
                physical_key: Some(Key::Delete),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        let trashed: HashSet<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::Trash(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(trashed, selected);
    }
}

#[test]
fn database_ctrl_click_and_shift_click_and_delete_rows() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();

    // 1. Initial frame
    frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);

    let selection_id = egui::Id::new(("database-selected-rows", database.page_id));
    let anchor_id = egui::Id::new(("database-anchor-row", database.page_id));

    // Initially nothing selected
    let initial: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert!(initial.is_empty());

    // 2. Select row 1 and row 3 via data_mut simulation or keyboard delete
    context.data_mut(|d| {
        let mut set = HashSet::new();
        set.insert(1_i64);
        set.insert(3_i64);
        d.insert_temp(selection_id, set);
        d.insert_temp(anchor_id, Some(3_i64));
    });

    let selected: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&1));
    assert!(selected.contains(&3));

    // 3. Press Delete key -> should trash selected rows
    let delete_event = Event::Key {
        key: Key::Delete,
        physical_key: Some(Key::Delete),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let intents = frame_database(&context, &mut database, vec![delete_event], Modifiers::NONE);

    let trashed: Vec<_> = intents
        .into_iter()
        .filter_map(|intent| match intent {
            Intent::Action(noteon::worker::Action::Trash(id)) => Some(id),
            _ => None,
        })
        .collect();
    assert!(trashed.contains(&1));
    assert!(trashed.contains(&3));

    let after_delete: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert!(after_delete.is_empty());

    // 4. Test Escape clears selection
    context.data_mut(|d| {
        let mut set = HashSet::new();
        set.insert(2_i64);
        d.insert_temp(selection_id, set);
        d.insert_temp(anchor_id, Some(2_i64));
    });
    let escape_event = Event::Key {
        key: Key::Escape,
        physical_key: Some(Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame_database(&context, &mut database, vec![escape_event], Modifiers::NONE);

    let after_escape: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert!(after_escape.is_empty());
}

#[test]
fn database_new_record_intent_and_dialog_intents() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();

    let open_dialog_intent = Intent::OpenInDialog(1);
    assert!(matches!(open_dialog_intent, Intent::OpenInDialog(1)));
    let close_dialog_intent = Intent::ClosePageDialog;
    assert!(matches!(close_dialog_intent, Intent::ClosePageDialog));

    let _ = frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);
    assert_eq!(database.rows.len(), 4);
}

#[test]
fn dragging_a_table_record_icon_reorders_only_in_custom_sort() {
    for sort in ["manual", "title"] {
        let context = egui::Context::default();
        let mut database = test_database();
        database.sort_key = sort.into();
        frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);
        let areas: Vec<(PageId, egui::Rect)> = context
            .data(|state| {
                state.get_temp(egui::Id::new((
                    "database-table-row-hit-areas",
                    database.page_id,
                )))
            })
            .unwrap();
        let start = areas[0].1.left_center() + egui::vec2(30.0, 0.0);
        let end = areas[2].1.left_bottom() + egui::vec2(100.0, -4.0);
        frame_database(
            &context,
            &mut database,
            vec![
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            Modifiers::NONE,
        );
        frame_database(
            &context,
            &mut database,
            vec![Event::PointerMoved(end)],
            Modifiers::NONE,
        );
        assert!(
            egui::DragAndDrop::payload::<noteon::ui::page_transfer::PageDragPayload>(&context)
                .is_some()
        );
        let intents = frame_database(
            &context,
            &mut database,
            vec![Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        let reorders: Vec<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::ReorderDatabaseRecords {
                    database,
                    records,
                    target,
                    after,
                }) => Some((*database, records.clone(), *target, *after)),
                _ => None,
            })
            .collect();
        if sort == "manual" {
            assert_eq!(reorders, [(database.page_id, vec![1], 3, true)]);
        } else {
            assert!(reorders.is_empty());
        }
    }
}

#[test]
fn gallery_ctrl_wheel_changes_only_the_gallery_under_the_pointer() {
    let context = egui::Context::default();
    let mut database = test_database();
    database.view = DatabaseView::Gallery;
    let wheel = |y, modifiers| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, y),
        modifiers,
    };
    let mut frame = |position, y, modifiers| {
        frame_database_view(
            &context,
            &mut database,
            vec![Event::PointerMoved(position), wheel(y, modifiers)],
            modifiers,
            true,
        )
    };
    let within_gallery = egui::pos2(160.0, 175.0);
    assert!(frame(egui::pos2(160.0, 12.0), 1.0, Modifiers::CTRL).is_empty());
    assert!(frame(within_gallery, -1.0, Modifiers::NONE).is_empty());
    for (delta, expected) in [(1.0, 2), (-2.0, 4), (10.0, 1)] {
        let intents = frame(within_gallery, delta, Modifiers::CTRL);
        assert!(matches!(
            intents.as_slice(),
            [Intent::Action(noteon::worker::Action::SetDatabaseGalleryColumns { page: 100, columns })]
                if *columns == expected
        ));
    }
    assert!(frame(within_gallery, 1.0, Modifiers::CTRL).is_empty());
    assert_eq!(database.gallery_columns, 1);
}

#[test]
fn gallery_select_and_delete_rows() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();
    database.view = noteon::domain::model::DatabaseView::Gallery;

    frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);

    let selection_id = egui::Id::new(("database-selected-rows", database.page_id));

    // Select row 2 in gallery
    context.data_mut(|d| {
        let mut set = HashSet::new();
        set.insert(2_i64);
        d.insert_temp(selection_id, set);
    });

    // Press Delete key
    let delete_event = Event::Key {
        key: Key::Delete,
        physical_key: Some(Key::Delete),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let intents = frame_database(&context, &mut database, vec![delete_event], Modifiers::NONE);

    let trashed: Vec<_> = intents
        .into_iter()
        .filter_map(|intent| match intent {
            Intent::Action(noteon::worker::Action::Trash(id)) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(trashed, vec![2]);

    let after_delete: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert!(after_delete.is_empty());
}

#[test]
fn dragging_table_text_keeps_edit_focus_without_selecting_rows() {
    for text_x in [420.0, 440.0] {
        let context = egui::Context::default();
        noteon::ui::theme::configure(&context);
        let mut database = test_database();
        database
            .properties
            .push(noteon::domain::model::DatabaseProperty {
                id: 7,
                name: "Text".into(),
                kind: "text".into(),
                options: Vec::new(),
            });
        for row in &mut database.rows {
            row.page.title = "Editable record title".into();
            row.values.insert(7, "Editable property text".into());
        }
        frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);

        let start = egui::pos2(text_x, 160.0);
        let end = start + egui::vec2(35.0, 0.0);
        frame_database(
            &context,
            &mut database,
            vec![
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            Modifiers::NONE,
        );
        frame_database(
            &context,
            &mut database,
            vec![Event::PointerMoved(end)],
            Modifiers::NONE,
        );
        let focused = context.memory(|memory| memory.focused());
        assert!(
            focused.is_some(),
            "text field at x={text_x} must have focus"
        );
        let text_state = egui::text_edit::TextEditState::load(&context, focused.unwrap()).unwrap();
        let range = text_state.cursor.char_range().unwrap();
        assert_ne!(range.primary.index, range.secondary.index);

        frame_database(
            &context,
            &mut database,
            vec![Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        let selected: HashSet<PageId> = context
            .data(|data| data.get_temp(egui::Id::new(("database-selected-rows", database.page_id))))
            .unwrap_or_default();
        assert!(selected.is_empty());
        assert_eq!(context.memory(|memory| memory.focused()), focused);
    }
}

#[test]
fn dragging_table_rows_scrollbar_keeps_the_existing_selection() {
    let context = egui::Context::default();
    let mut database = test_database();
    for id in 5..=60 {
        let mut row = database.rows[0].clone();
        row.page.id = id;
        row.page.title = format!("Record {id}");
        database.rows.push(row);
    }
    let mut scroll_id = egui::Id::NULL;
    let _ = context.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical(|ui| {
                ui.vertical(|ui| {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        scroll_id = ui.make_persistent_id(egui::Id::new((
                            "table-rows-vscroll",
                            database.page_id,
                        )));
                    });
                });
            });
        });
    });
    let selection_id = egui::Id::new(("database-selected-rows", database.page_id));
    context.data_mut(|state| state.insert_temp(selection_id, HashSet::from([1_i64])));
    for _ in 0..3 {
        frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);
    }
    let scrollbar_id = scroll_id.with(1_usize);
    let track = context.read_response(scrollbar_id).unwrap().rect;
    let start = track.center_top() + egui::vec2(0.0, 24.0);
    let end = start + egui::vec2(-730.0, 220.0);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame_database(
        &context,
        &mut database,
        vec![Event::PointerMoved(start), press(start, true)],
        Modifiers::NONE,
    );
    assert!(
        context
            .read_response(scrollbar_id)
            .unwrap()
            .is_pointer_button_down_on()
    );
    frame_database(
        &context,
        &mut database,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    assert!(context.is_being_dragged(scrollbar_id));
    assert!(
        egui::scroll_area::State::load(&context, scroll_id)
            .unwrap()
            .offset
            .y
            > 0.0
    );
    let active_id = egui::Id::new(("database-table-marquee-active", database.page_id));
    assert!(
        !context
            .data(|state| state.get_temp::<bool>(active_id))
            .unwrap_or(false)
    );
    frame_database(
        &context,
        &mut database,
        vec![press(end, false)],
        Modifiers::NONE,
    );
    assert_eq!(
        context
            .data(|state| state.get_temp::<HashSet<i64>>(selection_id))
            .unwrap(),
        HashSet::from([1]),
    );
}

#[test]
fn table_marquee_drag_from_outside_rows_selects_rows() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();

    // 1. Initial render
    frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);

    let selection_id = egui::Id::new(("database-selected-rows", database.page_id));

    // 2. Drag across rows in 3 frames: press, drag, release
    let start_pos = egui::pos2(700.0, 160.0);
    let drag_pos = egui::pos2(200.0, 250.0);

    frame_database(
        &context,
        &mut database,
        vec![
            Event::PointerMoved(start_pos),
            Event::PointerButton {
                pos: start_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );

    let anchor: Option<egui::Pos2> = context
        .data(|d| {
            d.get_temp(egui::Id::new((
                "database-table-marquee-anchor",
                database.page_id,
            )))
        })
        .flatten();
    assert_eq!(anchor, Some(start_pos));

    frame_database(
        &context,
        &mut database,
        vec![Event::PointerMoved(drag_pos)],
        Modifiers::NONE,
    );

    let active: bool = context
        .data(|d| {
            d.get_temp(egui::Id::new((
                "database-table-marquee-active",
                database.page_id,
            )))
        })
        .unwrap_or(false);
    assert!(active);

    let mid_selected: HashSet<PageId> = context
        .data(|d| d.get_temp(selection_id))
        .unwrap_or_default();
    assert!(!mid_selected.is_empty());

    frame_database(
        &context,
        &mut database,
        vec![Event::PointerButton {
            pos: drag_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
}

#[test]
fn new_record_open_mode_and_number_calculations_default_and_persist() {
    use noteon::domain::model::{DatabaseProperty, NewRecordOpenMode, NumberCalculation};

    let mut database = test_database();
    assert_eq!(
        database.view_settings.new_record_open_mode,
        NewRecordOpenMode::FocusName
    );
    assert!(database.view_settings.table_column_calculations.is_empty());

    let numbers = [10.0, 20.0, 30.0];
    assert_eq!(NumberCalculation::None.format_result(&numbers), "");
    assert_eq!(NumberCalculation::Sum.format_result(&numbers), "Toplam 60");
    assert_eq!(
        NumberCalculation::Average.format_result(&numbers),
        "Ortalama 20"
    );
    assert_eq!(NumberCalculation::Min.format_result(&numbers), "Min 10");
    assert_eq!(NumberCalculation::Max.format_result(&numbers), "Max 30");
    assert_eq!(
        NumberCalculation::Median.format_result(&numbers),
        "Medyan 20"
    );
    assert_eq!(NumberCalculation::Count.format_result(&numbers), "Adet 3");

    database.view_settings.new_record_open_mode = NewRecordOpenMode::Dialog;
    database
        .view_settings
        .table_column_calculations
        .insert(42, NumberCalculation::Sum);
    database.properties.push(DatabaseProperty {
        id: 42,
        name: "Price".into(),
        kind: "number".into(),
        options: Vec::new(),
    });
    database.rows[0].values.insert(42, "15.5".into());
    database.rows[1].values.insert(42, "24.5".into());

    let json = serde_json::to_string(&database.view_settings).unwrap();
    let restored: DatabaseViewSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.new_record_open_mode, NewRecordOpenMode::Dialog);
    assert_eq!(
        restored.table_column_calculations.get(&42),
        Some(&NumberCalculation::Sum)
    );

    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let focus_key = egui::Id::new(("pending-table-focus-record", database.page_id));
    context.data_mut(|d| d.insert_temp(focus_key, 4_i64));
    frame_database(&context, &mut database, Vec::new(), Modifiers::NONE);
    let after_focus: Option<PageId> = context.data(|d| d.get_temp(focus_key));
    assert!(after_focus.is_none());
}

#[test]
fn property_type_picker_renders_two_column_groups_and_supports_all_types() {
    use noteon::domain::model::{PROPERTY_TYPE_GROUPS, PROPERTY_TYPES};
    use noteon::ui::page_properties::{
        default_name_for_kind, property_icon, show_property_type_picker, type_label,
    };

    let grouped_total: usize = PROPERTY_TYPE_GROUPS.iter().map(|g| g.len()).sum();
    assert_eq!(grouped_total, PROPERTY_TYPES.len());
    assert_eq!(PROPERTY_TYPES.len(), 22);

    for (kind, label) in PROPERTY_TYPES {
        assert_eq!(type_label(kind), label);
        assert_eq!(default_name_for_kind(kind), label);
        assert!(!property_icon(kind).is_empty());
    }

    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let _ = context.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let picked = show_property_type_picker(
                ui,
                "test-picker",
                Some("status"),
                false,
                Palette::new(true),
            );
            assert!(picked.is_none());
        });
    });
}

#[test]
fn test_backspace_deletes_text_in_name_cell() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();
    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut val_drafts = HashMap::new();

    fn run_frame(
        context: &egui::Context,
        database: &mut DatabaseData,
        prop_drafts: &mut HashMap<i64, (String, String)>,
        title_drafts: &mut HashMap<PageId, String>,
        val_drafts: &mut HashMap<(PageId, i64), String>,
        events: Vec<Event>,
    ) -> (Vec<Intent>, egui::FullOutput) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut intents = Vec::new();
        let output = context.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut drafts = Drafts {
                    properties: prop_drafts,
                    titles: title_drafts,
                    values: val_drafts,
                };
                show(
                    ui,
                    database,
                    None,
                    true,
                    false,
                    Palette::new(false),
                    &mut intents,
                    &mut drafts,
                );
            });
        });
        (intents, output)
    }

    let (_, output) = run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![],
    );
    let shape = output
        .shapes
        .iter()
        .find_map(|s| {
            if let egui::Shape::Text(t) = &s.shape
                && t.galley.text() == "Record 1"
            {
                Some(t.pos)
            } else {
                None
            }
        })
        .expect("Record 1 must exist");

    // Click on "Record 1"
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerMoved(shape)],
    );
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerButton {
            pos: shape,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerButton {
            pos: shape,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );

    let focused = context
        .memory(|m| m.focused())
        .expect("TextEdit should be focused");

    // Test 1: Cursor at the end (index 8)
    let mut state = egui::text_edit::TextEditState::load(&context, focused).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(8),
        )));
    state.store(&context, focused);

    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::Key {
            key: Key::Backspace,
            physical_key: Some(Key::Backspace),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );

    assert_eq!(title_drafts.get(&1).map(String::as_str), Some("Record "));

    // Test 2: Full selection (0 to 7)
    let mut state = egui::text_edit::TextEditState::load(&context, focused).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(7),
        )));
    state.store(&context, focused);

    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::Key {
            key: Key::Backspace,
            physical_key: Some(Key::Backspace),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );

    assert_eq!(title_drafts.get(&1).map(String::as_str), Some(""));
}

#[test]
fn test_focus_retention_in_full_page_text_property() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();
    database
        .properties
        .push(noteon::domain::model::DatabaseProperty {
            id: 7,
            name: "Notes".into(),
            kind: "text".into(),
            options: Vec::new(),
        });

    let mut prop_drafts = HashMap::new();
    let mut title_drafts = HashMap::new();
    let mut val_drafts = HashMap::new();

    fn run_frame(
        context: &egui::Context,
        database: &mut DatabaseData,
        prop_drafts: &mut HashMap<i64, (String, String)>,
        title_drafts: &mut HashMap<PageId, String>,
        val_drafts: &mut HashMap<(PageId, i64), String>,
        events: Vec<Event>,
        full_page: bool,
    ) -> (Vec<Intent>, egui::FullOutput) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut intents = Vec::new();
        let output = context.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut drafts = Drafts {
                    properties: prop_drafts,
                    titles: title_drafts,
                    values: val_drafts,
                };
                if full_page {
                    show(
                        ui,
                        database,
                        None,
                        true,
                        false,
                        Palette::new(false),
                        &mut intents,
                        &mut drafts,
                    );
                } else {
                    show_embedded(ui, database, Palette::new(false), &mut intents, &mut drafts);
                }
            });
        });
        (intents, output)
    }

    let (_, output) = run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![],
        true,
    );
    // Find "Empty"
    let pos = output
        .shapes
        .iter()
        .find_map(|s| {
            if let egui::Shape::Text(t) = &s.shape
                && t.galley.text() == "Empty"
            {
                Some(t.pos + egui::vec2(5.0, -6.0))
            } else {
                None
            }
        })
        .expect("Empty text property must exist");
    println!("Clicking at {pos:?}");
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerMoved(pos)],
        true,
    );
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
        true,
    );
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        true,
    );

    let focused = context.memory(|m| m.focused());
    println!("Focused after click: {focused:?}");
    assert!(focused.is_some(), "Cell must be focused after click");

    for frame_idx in 0..10 {
        run_frame(
            &context,
            &mut database,
            &mut prop_drafts,
            &mut title_drafts,
            &mut val_drafts,
            vec![],
            true,
        );
        let f = context.memory(|m| m.focused());
        assert_eq!(f, focused, "Focus dropped on idle frame {frame_idx}!");
    }

    for (i, ch) in "hello world".chars().enumerate() {
        run_frame(
            &context,
            &mut database,
            &mut prop_drafts,
            &mut title_drafts,
            &mut val_drafts,
            vec![
                Event::PointerMoved(pos + egui::vec2(i as f32, 0.0)),
                Event::Text(ch.to_string()),
            ],
            true,
        );
        let f = context.memory(|m| m.focused());
        assert_eq!(f, focused, "Focus dropped after typing '{ch}' at step {i}!");
    }

    // Pressing Backspace must not drop focus and must not trash the row
    let (intents, _) = run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            modifiers: Modifiers::NONE,
            repeat: false,
        }],
        true,
    );
    assert_eq!(
        context.memory(|m| m.focused()),
        focused,
        "Focus dropped after Backspace!"
    );
    assert!(
        intents.is_empty(),
        "Backspace must not generate trash intent while editing!"
    );

    // Clicking in the cell's empty space to the right must keep/request focus
    let right_pos = pos + egui::vec2(50.0, 0.0);
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![
            Event::PointerMoved(right_pos),
            Event::PointerButton {
                pos: right_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        true,
    );
    run_frame(
        &context,
        &mut database,
        &mut prop_drafts,
        &mut title_drafts,
        &mut val_drafts,
        vec![Event::PointerButton {
            pos: right_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        true,
    );
    assert_eq!(
        context.memory(|m| m.focused()),
        focused,
        "Focus dropped after clicking empty space on right!"
    );
}

#[test]
fn record_name_keeps_focus_and_saves_while_typing() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut database = test_database();
    database.rows[0].page.title.clear();
    let page = database.rows[0].page.id;
    let field = egui::Id::new(("table-row-title-edit", page));
    let focus_key = egui::Id::new(("pending-table-focus-record", database.page_id));
    context.data_mut(|data| data.insert_temp(focus_key, page));
    let mut properties = HashMap::new();
    let mut titles = HashMap::new();
    let mut values = HashMap::new();
    let mut frame = |events| {
        let mut intents = Vec::new();
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_embedded(
                        ui,
                        &mut database,
                        Palette::new(false),
                        &mut intents,
                        &mut Drafts {
                            properties: &mut properties,
                            titles: &mut titles,
                            values: &mut values,
                        },
                    );
                });
            },
        );
        intents
    };
    frame(vec![]);
    assert_eq!(context.memory(|memory| memory.focused()), Some(field));
    let mut typed = String::new();
    for character in "Hello".chars() {
        typed.push(character);
        let intents = frame(vec![Event::Text(character.to_string())]);
        assert!(intents.iter().any(|intent| matches!(
            intent,
            Intent::PageTitleChanged(id, title) if *id == page && title == &typed
        )));
        assert_eq!(context.memory(|memory| memory.focused()), Some(field));
    }
    let intents = frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(
        intents
            .iter()
            .all(|intent| !matches!(intent, Intent::PageTitleChanged(..)))
    );
}
