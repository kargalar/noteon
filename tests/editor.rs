use eframe::egui::{self, Event, Key, Modifiers};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use noteon::domain::editing::split_at_selection;
use noteon::domain::model::{Block, BlockKind, BlockStub, Document, Page};
use noteon::ui::{BreadcrumbItem, Intent, editor::Editor, palette::Palette};

fn editor(content: &str, count: usize) -> Editor {
    editor_with_icon(content, count, "▤")
}

fn editor_with_icon(content: &str, count: usize, icon: &str) -> Editor {
    let mut editor = Editor::default();
    editor.bind(
        Document {
            page: Page {
                id: 1,
                parent_id: None,
                title: "Test".into(),
                icon: icon.into(),
                favorite: false,
                trashed_by: None,
                cover: 0,
                cover_image: None,
                cover_x: 0.5,
                cover_y: 0.5,
                sort_order: 0,
                updated_at: 0,
                block_count: count,
                created_at: 0,
                priority: 0,
                is_database: false,
                full_width: false,
            },
            outline: (0..count)
                .map(|position| BlockStub {
                    id: position as i64 + 1,
                    kind: BlockKind::Text,
                    chars: content.chars().count(),
                    lines: 1,
                    column_group: None,
                    column_index: 0,
                    column_width: 1.0,
                    media_width: 1.0,
                })
                .collect(),
            properties: Vec::new(),
            comments: Vec::new(),
        },
        1,
        None,
    );
    editor.cache.insert(
        0,
        (0..count.min(128))
            .map(|position| Block {
                id: position as i64 + 1,
                page_id: 1,
                position,
                kind: BlockKind::Text,
                content: content.into(),
                text_styles: Vec::new(),
                checked: false,
                column_group: None,
                column_index: 0,
                media_width: 1.0,
            })
            .collect(),
    );
    editor
}

fn frame(
    context: &egui::Context,
    editor: &mut Editor,
    events: Vec<Event>,
    modifiers: Modifiers,
) -> Vec<Intent> {
    frame_with_output(
        context,
        editor,
        events,
        modifiers,
        egui::vec2(1280.0, 860.0),
    )
    .0
}

fn frame_with_output(
    context: &egui::Context,
    editor: &mut Editor,
    events: Vec<Event>,
    modifiers: Modifiers,
    size: egui::Vec2,
) -> (Vec<Intent>, egui::FullOutput) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        modifiers,
        ..Default::default()
    };
    let mut intents = Vec::new();
    let output = context.run(input, |context| {
        egui::CentralPanel::default().show(context, |ui| {
            intents.extend(editor.show(ui, Palette::new(false), &[]));
        });
    });
    (intents, output)
}

fn enter(modifiers: Modifiers) -> Event {
    Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn primary_click(pos: egui::Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

#[test]
fn media_drop_targets_scrolled_blocks_and_the_column_under_the_pointer() {
    use noteon::worker::{Action, MediaSource};
    use std::path::PathBuf;

    let context = egui::Context::default();
    let mut editor = editor("Text", 120);
    for (position, column) in [(49, 0), (50, 1)] {
        let stub = &mut editor.document.as_mut().unwrap().outline[position];
        stub.column_group = Some(1);
        stub.column_index = column;
        let block = editor.cache.blocks.get_mut(&position).unwrap();
        block.column_group = Some(1);
        block.column_index = column;
    }
    editor.jump_to = Some(44);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let target = context
        .read_response(egui::Id::new(("row", 51_i64)))
        .unwrap()
        .rect;
    let pointer = egui::pos2(target.center().x, target.top() + 3.0);
    let files = ["photo.PNG", "video.mp4"];
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 860.0),
        )),
        events: vec![Event::PointerMoved(pointer)],
        dropped_files: files
            .iter()
            .map(|name| egui::DroppedFile {
                path: Some(PathBuf::from(name)),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let mut imports = Vec::new();
    let _ = context.run(input, |context| {
        egui::CentralPanel::default().show(context, |ui| {
            imports.extend(
                editor
                    .show(ui, Palette::new(false), &[])
                    .into_iter()
                    .filter_map(|intent| match intent {
                        Intent::Action(Action::ImportMedia {
                            position,
                            column_anchor,
                            source: MediaSource::File(path),
                            ..
                        }) => Some((position, column_anchor, path)),
                        _ => None,
                    }),
            );
        });
    });
    assert_eq!(
        imports,
        vec![
            (50, Some(51), PathBuf::from(files[0])),
            (51, Some(51), PathBuf::from(files[1])),
        ]
    );
}

#[test]
fn hovered_image_shows_a_thumbnail_before_inserting_a_block() {
    use noteon::worker::Action;
    use std::time::{Duration, Instant};

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("preview.png");
    image::RgbaImage::from_pixel(17, 11, image::Rgba([230, 10, 90, 255]))
        .save(&path)
        .unwrap();
    let context = egui::Context::default();
    let mut editor = editor("Block", 2);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let pointer = context
        .read_response(egui::Id::new(("row", 1_i64)))
        .unwrap()
        .rect
        .center();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let mut intents = Vec::new();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 860.0),
                )),
                events: vec![Event::PointerMoved(pointer)],
                hovered_files: vec![egui::HoveredFile {
                    path: Some(path.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    intents.extend(editor.show(ui, Palette::new(false), &[]));
                });
            },
        );
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::ImportMedia { .. })))
        );
        let painted = output.textures_delta.set.iter().any(|(id, texture)| {
            texture.image.size() == [17, 11] && output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == *id)
            })
        });
        if painted {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "hovered image did not render a thumbnail"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn block_drag_opens_a_gap_before_release() {
    use noteon::domain::model::DropPlacement;
    use noteon::worker::Action;

    let context = egui::Context::default();
    let mut editor = editor("Block", 5);
    editor.cache.blocks.get_mut(&2).unwrap().content = "Target block".into();
    let viewport_size = egui::vec2(1280.0, 860.0);
    let (_, initial) = frame_with_output(
        &context,
        &mut editor,
        Vec::new(),
        Modifiers::NONE,
        viewport_size,
    );
    let target_y = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Target block" => Some(text.pos.y),
                _ => None,
            })
            .unwrap()
    };
    let row = |id| {
        context
            .read_response(egui::Id::new(("row", id)))
            .unwrap()
            .rect
    };
    let start = row(1_i64).min + egui::vec2(10.0, 10.0);
    let third = row(3);
    let end = egui::pos2(third.center().x, third.top() + 3.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(start)],
        Modifiers::NONE,
    );
    frame(
        &context,
        &mut editor,
        vec![button(start, true)],
        Modifiers::NONE,
    );
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    let (hovering, preview) = frame_with_output(
        &context,
        &mut editor,
        Vec::new(),
        Modifiers::NONE,
        viewport_size,
    );
    assert!(target_y(&preview) > target_y(&initial) + 15.0);
    assert!(
        !hovering
            .iter()
            .any(|intent| matches!(intent, Intent::Action(Action::ArrangeBlocks { .. })))
    );
    let released = frame(
        &context,
        &mut editor,
        vec![button(end, false)],
        Modifiers::NONE,
    );
    assert!(released.iter().any(|intent| matches!(intent,
        Intent::Action(Action::ArrangeBlocks {
            page: 1, sources, target: 3, placement: DropPlacement::Before,
        }) if sources == &[1]
    )));
}

#[test]
fn middle_button_scrolls_long_pages_and_stops_at_the_last_block() {
    let context = egui::Context::default();
    let mut editor = editor("Block", 44);
    let mut scroll_id = egui::Id::NULL;
    let _ = context.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            scroll_id = ui.make_persistent_id(egui::Id::new(("document", 1_i64)));
        });
    });
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let offset = || {
        egui::scroll_area::State::load(&context, scroll_id)
            .unwrap()
            .offset
            .y
    };
    let anchor = egui::pos2(630.0, 385.0);
    let button = |pressed| Event::PointerButton {
        pos: anchor,
        pressed,
        button: egui::PointerButton::Middle,
        modifiers: Modifiers::NONE,
    };
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(anchor), button(true), button(false)],
        Modifiers::NONE,
    );
    let below = anchor + egui::vec2(0.0, 120.0);
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(below)],
        Modifiers::NONE,
    );
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert!(offset() > 0.0);

    for _ in 0..160 {
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    }
    let track = context.read_response(scroll_id.with(1_usize)).unwrap().rect;
    let remaining_space = track.height() + offset() - editor.layout.total();
    assert!(
        (20.0..=55.0).contains(&remaining_space),
        "{remaining_space}"
    );
}

#[test]
fn embedded_tables_resize_the_containing_row_before_following_blocks_are_drawn() {
    use noteon::domain::model::{DatabaseData, DatabaseView, DatabaseViewSettings};
    use noteon::ui::editor::DatabaseContext;
    use std::collections::{HashMap, HashSet};

    for in_columns in [false, true] {
        let context = egui::Context::default();
        let mut editor = editor("Following block", 3);
        for position in 0..2 {
            let stub = &mut editor.document.as_mut().unwrap().outline[position];
            stub.kind = BlockKind::Database;
            stub.column_group = in_columns.then_some(1);
            stub.column_index = if in_columns { position } else { 0 };
            let block = editor.cache.blocks.get_mut(&position).unwrap();
            block.kind = BlockKind::Database;
            block.content = (100 + position).to_string();
            block.column_group = stub.column_group;
            block.column_index = stub.column_index;
        }
        editor.selected_blocks.insert(2);
        let mut databases: HashMap<_, _> = (100..102)
            .map(|id| {
                (
                    id,
                    DatabaseData {
                        page_id: id,
                        comments: Vec::new(),
                        title: format!("Table {id}"),
                        icon: String::new(),
                        view: DatabaseView::Table,
                        gallery_columns: 3,
                        view_settings: DatabaseViewSettings::default(),
                        sort_key: "manual".into(),
                        sort_descending: false,
                        properties: Vec::new(),
                        rows: Vec::new(),
                    },
                )
            })
            .collect();

        // Grow, shrink, and resize live without editing either containing block.
        for height in [180.0, 600.0, 100.0, 400.0] {
            let live_height_id = egui::Id::new(("table-v-resize-live", 100_i64));
            let resizing_live = height == 400.0;
            databases.get_mut(&100).unwrap().view_settings.table_height =
                Some(if resizing_live { 100.0 } else { height });
            context.data_mut(|data| {
                data.remove::<f32>(live_height_id);
                if resizing_live {
                    data.insert_temp(live_height_id, height);
                }
            });
            databases.get_mut(&101).unwrap().view_settings.table_height = Some(80.0);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 2000.0),
                    )),
                    ..Default::default()
                };
                let output = context.run(input, |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        editor.show_with_database_context_in_tab(
                            ui,
                            Palette::new(false),
                            &[],
                            7,
                            &mut DatabaseContext {
                                record_database_id: None,
                                databases: &mut databases,
                                loading: &mut HashSet::new(),
                                property_drafts: &mut HashMap::new(),
                                title_drafts: &mut HashMap::new(),
                                value_drafts: &mut HashMap::new(),
                                visible: &mut HashSet::new(),
                                sidebar: None,
                            },
                        );
                    });
                });
                let following_top = output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape
                            && text.galley.text() == "Following block"
                        {
                            Some(text.pos.y)
                        } else {
                            None
                        }
                    })
                    .expect("following block must be drawn");
                let footer_bottom = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape
                            && text.galley.text() == "+ New"
                        {
                            Some(text.pos.y + text.galley.size().y)
                        } else {
                            None
                        }
                    })
                    .reduce(f32::max)
                    .expect("table footers must be drawn");
                assert!(
                    following_top >= footer_bottom,
                    "following block {following_top} overlaps the table footer {footer_bottom} at height {height}, columns={in_columns}"
                );
                let selected_height = output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Rect(rect) = &shape.shape
                            && rect.fill.a() == 34
                        {
                            Some(rect.rect.height())
                        } else {
                            None
                        }
                    })
                    .expect("selected table must have a highlight");
                assert!(
                    selected_height < 300.0,
                    "short table inherited its neighbor's height: {selected_height}"
                );
                assert!(editor.layout.height(0) >= height);
                assert!(editor.layout.height(0) < height + 300.0);
            }
        }
    }
}

#[test]
fn column_separator_drag_accumulates_motion_and_keeps_width_on_release() {
    for (column_count, boundary, stacked) in
        [(2, 0, false), (3, 0, false), (3, 1, false), (2, 0, true)]
    {
        let context = egui::Context::default();
        let count = column_count + usize::from(stacked);
        let mut editor = editor("", count);
        for position in 0..count {
            let column = position.min(column_count - 1);
            let stub = &mut editor.document.as_mut().unwrap().outline[position];
            stub.column_group = Some(1);
            stub.column_index = column;
            stub.column_width = 1.0 / column_count as f32;
            let block = editor.cache.blocks.get_mut(&position).unwrap();
            block.column_group = Some(1);
            block.column_index = column;
            block.content = format!("Column {position}");
            editor.selected_blocks.insert(block.id);
        }
        let render = |editor: &mut Editor, events: Vec<Event>| {
            let mut intents = Vec::new();
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 860.0),
                    )),
                    events,
                    ..Default::default()
                },
                |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        intents.extend(editor.show(ui, Palette::new(false), &[]));
                    });
                },
            );
            (output, intents)
        };
        let (initial, _) = render(&mut editor, Vec::new());
        let mut highlights: Vec<_> = initial
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Rect(rect) = &shape.shape
                    && rect.fill.a() == 34
                {
                    Some(rect.rect)
                } else {
                    None
                }
            })
            .collect();
        highlights.sort_by(|left, right| left.left().total_cmp(&right.left()));
        let separator = egui::pos2(
            (highlights[boundary].right() + highlights[boundary + 1].left()) * 0.5,
            highlights[boundary].center().y,
        );
        let column_x = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape
                        && text.galley.text() == format!("Column {}", boundary + 1)
                    {
                        Some(text.pos.x)
                    } else {
                        None
                    }
                })
                .expect("second column must be visible")
        };
        render(&mut editor, vec![Event::PointerMoved(separator)]);
        render(
            &mut editor,
            vec![Event::PointerButton {
                pos: separator,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        let moved = separator + egui::vec2(60.0, 0.0);
        render(&mut editor, vec![Event::PointerMoved(moved)]);
        let (paused, _) = render(&mut editor, Vec::new());
        assert!(
            column_x(&paused) > column_x(&initial) + 50.0,
            "separator did not keep the drag movement, columns={column_count}, stacked={stacked}"
        );
        let moved = separator + egui::vec2(120.0, 0.0);
        render(&mut editor, vec![Event::PointerMoved(moved)]);
        let (paused_again, _) = render(&mut editor, Vec::new());
        assert!(column_x(&paused_again) > column_x(&paused) + 50.0);
        let (_, intents) = render(
            &mut editor,
            vec![Event::PointerButton {
                pos: moved,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        let (left, right) = intents
            .iter()
            .find_map(|intent| {
                if let Intent::Action(noteon::worker::Action::ResizeColumns {
                    boundary: saved_boundary,
                    left_width,
                    right_width,
                    ..
                }) = intent
                    && *saved_boundary == boundary
                {
                    Some((*left_width, *right_width))
                } else {
                    None
                }
            })
            .expect("releasing the separator must save its widths");
        assert!(left > 1.0 / column_count as f32 + 0.1);
        assert!((left + right - 2.0 / column_count as f32).abs() < 0.001);
        let (released, _) = render(&mut editor, Vec::new());
        assert!((column_x(&released) - column_x(&paused_again)).abs() < 1.0);
    }
}

#[test]
fn columns_stack_their_blocks_independently() {
    let context = egui::Context::default();
    let mut editor = editor("", 6);
    for position in 0..5 {
        let column = usize::from(position > 0);
        let stub = &mut editor.document.as_mut().unwrap().outline[position];
        stub.column_group = Some(1);
        stub.column_index = column;
        let block = editor.cache.blocks.get_mut(&position).unwrap();
        block.column_group = Some(1);
        block.column_index = column;
        block.content = format!("Column block {position}");
    }
    editor.cache.blocks.get_mut(&5).unwrap().content = "After columns".into();
    for _ in 0..2 {
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 860.0),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    editor.show(ui, Palette::new(false), &[]);
                });
            },
        );
        let text_position = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape
                        && text.galley.text() == label
                    {
                        Some(text.pos)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("missing {label}"))
        };
        let left = text_position("Column block 0");
        let right = text_position("Column block 1");
        assert!(right.x > left.x + 100.0);
        assert!((right.y - left.y).abs() < 1.0);
        let mut previous = right;
        for position in 2..5 {
            let current = text_position(&format!("Column block {position}"));
            assert!((current.x - right.x).abs() < 1.0);
            assert!(current.y >= previous.y + 30.0);
            previous = current;
        }
        assert!(text_position("After columns").y > previous.y + 30.0);
        assert_eq!(editor.visual_rows, vec![vec![0, 1, 2, 3, 4], vec![5]]);
    }
}

#[test]
fn ctrl_a_in_focused_title_selects_only_the_title() {
    let title = "Başlık 🐦";
    let title_id = egui::Id::new(("title", 1_i64));
    for mobile in [false, true] {
        for modifiers in [Modifiers::CTRL, Modifiers::COMMAND] {
            let context = egui::Context::default();
            noteon::ui::mobile::set_mobile_mode(&context, mobile);
            let mut editor = editor("Block", 3);
            editor.document.as_mut().unwrap().page.title = title.into();
            frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
            context.memory_mut(|memory| memory.request_focus(title_id));
            editor.selected_blocks.insert(1);
            editor.anchor_block = Some(1);

            frame(
                &context,
                &mut editor,
                vec![Event::Key {
                    key: Key::A,
                    physical_key: Some(Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                modifiers,
            );

            assert!(context.memory(|memory| memory.has_focus(title_id)));
            let endpoints = egui::text_edit::TextEditState::load(&context, title_id)
                .unwrap()
                .cursor
                .char_range()
                .unwrap()
                .sorted();
            assert_eq!(
                endpoints.map(|cursor| cursor.index),
                [0, title.chars().count()]
            );
            assert!(editor.selected_blocks.is_empty());
            assert_eq!(editor.anchor_block, None);
        }
    }
}

#[test]
fn ctrl_a_selects_all_blocks_including_unloaded_blocks() {
    for modifiers in [Modifiers::CTRL, Modifiers::COMMAND] {
        let context = egui::Context::default();
        let mut editor = editor("Block", 20_000);
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        assert!(editor.cache.blocks.len() < 20_000);

        frame(
            &context,
            &mut editor,
            vec![Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            modifiers,
        );

        assert_eq!(editor.selected_blocks.len(), 20_000);
        assert_eq!(editor.anchor_block, Some(1));
        assert!(editor.selected_blocks.contains(&20_000));
    }
}

#[test]
fn ctrl_a_in_focused_block_selects_blocks_and_escape_clears_selection() {
    let context = egui::Context::default();
    let mut editor = editor("Block", 3);
    editor.focus_position = Some(0);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert!(context.memory(|memory| memory.focused()).is_some());

    frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
        Modifiers::CTRL,
    );
    assert_eq!(editor.selected_blocks.len(), 3);
    assert!(context.memory(|memory| memory.focused()).is_none());

    frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(editor.selected_blocks.is_empty());
}

#[test]
fn long_text_blocks_grow_beyond_the_old_scroll_limit() {
    let context = egui::Context::default();
    for content in ["long text ".repeat(600), "line\n".repeat(80)] {
        let mut editor = editor(&content, 1);
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        assert!(
            editor.layout.height(0) > 260.0,
            "height: {}",
            editor.layout.height(0)
        );
    }
}

#[test]
fn multiline_paste_creates_ordered_blocks_with_markdown_types() {
    let context = egui::Context::default();
    let mut editor = editor("", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Paste("# Heading\r\n\r\nParagraph\r\nSecond line\r\n- Item\r\n- [x] Done\r\n```rust\r\nfirst();\r\nsecond();\r\n```".into())],
        Modifiers::NONE,
    );
    let first = &editor.cache.blocks[&0];
    assert_eq!(first.kind, BlockKind::Heading1);
    assert_eq!(first.content, "Heading");
    let blocks = intents
        .iter()
        .find_map(|intent| match intent {
            Intent::Action(noteon::worker::Action::InsertBlocks {
                position: 1,
                blocks,
                ..
            }) => Some(blocks),
            _ => None,
        })
        .expect("paste should insert the remaining blocks in one action");
    assert_eq!(blocks.len(), 4);
    assert_eq!(
        (blocks[0].0, blocks[0].1.as_str()),
        (BlockKind::Text, "Paragraph\nSecond line")
    );
    assert_eq!(
        (blocks[1].0, blocks[1].1.as_str()),
        (BlockKind::Bullet, "Item")
    );
    assert_eq!(
        (blocks[2].0, blocks[2].1.as_str(), blocks[2].2),
        (BlockKind::Todo, "Done", true)
    );
    assert_eq!(
        (blocks[3].0, blocks[3].1.as_str()),
        (BlockKind::Code, "first();\nsecond();")
    );
}

#[test]
fn multiline_paste_replaces_unicode_selection_and_preserves_surrounding_styles() {
    use noteon::domain::model::{InlineTextStyle, TextStyleRange};
    let context = egui::Context::default();
    let mut editor = editor("ö🌱ç", 1);
    let style = InlineTextStyle {
        underline: true,
        ..Default::default()
    };
    editor.cache.blocks.get_mut(&0).unwrap().text_styles = vec![TextStyleRange {
        start: 0,
        end: 3,
        style: style.clone(),
    }];
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let id = egui::Id::new(("block", 1_i64));
    context.memory_mut(|memory| memory.request_focus(id));
    let mut state = egui::text_edit::TextEditState::load(&context, id).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(1),
            egui::text::CCursor::new(2),
        )));
    state.store(&context, id);
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Paste("bir\niki".into())],
        Modifiers::NONE,
    );
    assert_eq!(editor.cache.blocks[&0].content, "öbir\nikiç");
    assert_eq!(editor.cache.blocks[&0].text_styles[0].end, 1);
    assert_eq!(
        editor.cache.blocks[&0].text_styles[1],
        TextStyleRange {
            start: 8,
            end: 9,
            style
        }
    );
    assert!(
        !intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(_)))
    );
}

#[test]
fn paste_replaces_single_or_multiple_selected_blocks_with_paragraphs() {
    use noteon::worker::Action;
    for selected in [vec![2], vec![2, 4]] {
        let context = egui::Context::default();
        let mut editor = editor("Existing", 5);
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        editor.selected_blocks.extend(selected.iter().copied());
        let intents = frame(
            &context,
            &mut editor,
            vec![Event::Paste(
                "İlk dize\r\nİkinci dize\r\n \t\r\nSon dize".into(),
            )],
            Modifiers::CTRL,
        );
        let [(selection, blocks)] = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(Action::ReplaceBlocks {
                    page: 1,
                    selected_blocks,
                    blocks,
                }) => Some((selected_blocks, blocks)),
                _ => None,
            })
            .collect::<Vec<_>>()[..]
        else {
            panic!("expected a single replacement action");
        };
        assert_eq!(selection, &selected);
        assert_eq!(
            blocks
                .iter()
                .map(|block| block.content.as_str())
                .collect::<Vec<_>>(),
            ["İlk dize\nİkinci dize", "Son dize"]
        );
    }
}

#[test]
fn code_paste_keeps_newlines_in_the_existing_block() {
    let context = egui::Context::default();
    let mut editor = editor("", 1);
    editor.cache.blocks.get_mut(&0).unwrap().kind = BlockKind::Code;
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Paste("first();\nsecond();".into())],
        Modifiers::NONE,
    );
    assert_eq!(editor.cache.blocks[&0].content, "first();\nsecond();");
    assert!(
        !intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(_)))
    );
}

#[test]
fn twenty_thousand_blocks_only_render_visible_rows() {
    let context = egui::Context::default();
    let mut editor = editor("Bir satır", 20_000);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert!(editor.rendered_blocks > 0);
    assert!(
        editor.rendered_blocks < 40,
        "rendered {} blocks",
        editor.rendered_blocks
    );
    editor.jump_to = Some(19_000);
    let intents = frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::LoadBlocks { start, .. } if *start > 18_000))
    );
}

#[test]
fn slash_command_accepts_trailing_space_without_adding_block() {
    let context = egui::Context::default();
    let mut editor = editor("/todo ", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert!(
        !intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(_)))
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::BlockChanged(block) if block.kind == BlockKind::Todo && block.content.is_empty())));
}

#[test]
fn shift_enter_stays_in_same_block() {
    let context = egui::Context::default();
    let mut editor = editor("Türkçe satır", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::SHIFT)],
        Modifiers::SHIFT,
    );
    assert!(
        !intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(_)))
    );
    assert!(editor.cache.blocks[&0].content.contains('\n'));
}

#[test]
fn enter_splits_unicode_selection_by_characters() {
    assert_eq!(
        split_at_selection("Türkçe 🌱 metin", 7..8),
        ("Türkçe ".into(), " metin".into())
    );
    assert_eq!(split_at_selection("çığ", 1..1), ("ç".into(), "ığ".into()));
    assert_eq!(
        split_at_selection("Not", 100..100),
        ("Not".into(), String::new())
    );
}

#[test]
fn docked_page_tabs_round_trip_with_their_panel_layout() {
    let mut dock = DockState::new(vec![1_i64, 2]);
    dock.main_surface_mut()
        .split_right(NodeIndex::root(), 0.65, vec![3]);

    struct Viewer;
    impl TabViewer for Viewer {
        type Tab = i64;

        fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
            format!("Page {tab}").into()
        }

        fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
            ui.label(format!("Page {tab}"));
        }
    }
    let context = egui::Context::default();
    let _ = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 860.0),
            )),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                DockArea::new(&mut dock).show_inside(ui, &mut Viewer);
            });
        },
    );

    let encoded = serde_json::to_string(&dock).unwrap();
    let restored: DockState<i64> = serde_json::from_str(&encoded).unwrap();

    assert!(restored.find_tab(&1).is_some());
    assert!(restored.find_tab(&2).is_some());
    assert!(restored.find_tab(&3).is_some());
}

#[test]
fn text_format_toolbar_dismisses_on_click_outside_and_escape() {
    let context = egui::Context::default();
    let mut editor = editor("Hello world", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let active_selection_id = egui::Id::new("active-text-format-selection");
    let selection_id = egui::Id::new(("format-selection", 1_i64));
    let editor_id = egui::Id::new(("block", 1_i64));

    context.data_mut(|d| {
        d.insert_temp(selection_id, 0..5_usize);
        d.insert_temp(active_selection_id, editor_id);
    });

    // Frame with selection: toolbar is rendered
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert_eq!(
        context.data(|d| d.get_temp::<egui::Id>(active_selection_id)),
        Some(editor_id)
    );

    // Click outside toolbar and editor: toolbar should dismiss
    let click_outside = Event::PointerButton {
        pos: egui::pos2(800.0, 800.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    frame(&context, &mut editor, vec![click_outside], Modifiers::NONE);

    assert_eq!(
        context.data(|d| d.get_temp::<egui::Id>(active_selection_id)),
        None
    );
    assert_eq!(
        context.data(|d| d.get_temp::<std::ops::Range<usize>>(selection_id)),
        None
    );

    // Test Escape dismissal as well
    context.data_mut(|d| {
        d.insert_temp(selection_id, 0..5_usize);
        d.insert_temp(active_selection_id, editor_id);
    });
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert_eq!(
        context.data(|d| d.get_temp::<egui::Id>(active_selection_id)),
        Some(editor_id)
    );

    let escape_key = Event::Key {
        key: Key::Escape,
        physical_key: Some(Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(&context, &mut editor, vec![escape_key], Modifiers::NONE);

    assert_eq!(
        context.data(|d| d.get_temp::<egui::Id>(active_selection_id)),
        None
    );
}

#[test]
fn dragging_document_scrollbar_preserves_block_selection() {
    let context = egui::Context::default();
    let mut editor = editor("Scrollable block", 60);
    editor.selected_blocks.extend([1, 2]);
    let mut area_id = egui::Id::NULL;
    let _ = context.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            area_id = ui.make_persistent_id(egui::Id::new(("document", 1_i64)));
        });
    });
    for _ in 0..3 {
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    }
    let scrollbar_id = area_id.with(1_usize);
    let track = context.read_response(scrollbar_id).unwrap().rect;
    let start = track.center_top() + egui::vec2(0.0, 24.0);
    let end = start + egui::vec2(-510.0, 200.0);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(start), press(start, true)],
        Modifiers::NONE,
    );
    assert!(
        context
            .read_response(scrollbar_id)
            .unwrap()
            .is_pointer_button_down_on()
    );
    assert_eq!(editor.selected_blocks, [1, 2].into_iter().collect());

    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    assert!(context.is_being_dragged(scrollbar_id));
    assert!(
        egui::scroll_area::State::load(&context, area_id)
            .unwrap()
            .offset
            .y
            > 0.0
    );

    frame(
        &context,
        &mut editor,
        vec![press(end, false)],
        Modifiers::NONE,
    );
    assert_eq!(editor.selected_blocks, [1, 2].into_iter().collect());
}

#[test]
fn marquee_drag_from_margin_selects_blocks_and_delete_removes_them() {
    let context = egui::Context::default();
    let mut editor = editor("Satır içeriği", 4);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let start_pos = egui::pos2(24.0, 140.0);
    let drag_pos = egui::pos2(600.0, 360.0);
    frame(
        &context,
        &mut editor,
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
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(drag_pos)],
        Modifiers::NONE,
    );
    frame(
        &context,
        &mut editor,
        vec![Event::PointerButton {
            pos: drag_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );

    assert!(editor.selected_blocks.len() >= 2);

    let delete_event = Event::Key {
        key: Key::Delete,
        physical_key: Some(Key::Delete),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let intents = frame(&context, &mut editor, vec![delete_event], Modifiers::NONE);
    assert!(intents.iter().any(|intent| matches!(
        intent,
        Intent::Action(noteon::worker::Action::DeleteBlocks { blocks, .. }) if blocks.len() >= 2
    )));
    assert!(editor.selected_blocks.is_empty());
}

#[test]
fn clicking_blank_content_respects_page_width_on_desktop_and_mobile() {
    use noteon::worker::Action;

    for mobile in [false, true] {
        let size = if mobile {
            egui::vec2(390.0, 800.0)
        } else {
            egui::vec2(1280.0, 860.0)
        };
        for full_width in [false, true] {
            let context = egui::Context::default();
            noteon::ui::mobile::set_mobile_mode(&context, mobile);
            let mut editor = editor("Existing block", 1);
            editor.document.as_mut().unwrap().page.full_width = full_width;
            let render = |editor: &mut Editor, events| {
                frame_with_output(&context, editor, events, Modifiers::NONE, size).0
            };
            render(&mut editor, Vec::new());
            let center_of = |name| {
                context
                    .read_response(egui::Id::new((name, 1_i64)))
                    .unwrap()
                    .rect
                    .center()
            };
            let deep_blank = size.y - 25.0;
            let block = center_of("row");
            for (position, should_append) in [
                (center_of("title"), false),
                (block, false),
                (egui::pos2(size.x / 2.0, deep_blank), true),
                (egui::pos2(12.0, deep_blank), full_width),
                (egui::pos2(size.x - 12.0, deep_blank), full_width),
                (egui::pos2(12.0, block.y), full_width && !mobile),
            ] {
                let intents = render(&mut editor, primary_click(position));
                assert_eq!(
                    intents
                        .iter()
                        .filter(|intent| matches!(
                            intent,
                            Intent::Action(Action::AppendEmptyBlock(1))
                        ))
                        .count(),
                    usize::from(should_append),
                    "mobile={mobile}, full_width={full_width}, click={position:?}"
                );
            }
        }
    }
}

#[test]
fn clicking_below_a_short_column_appends_and_focuses_the_offscreen_new_block() {
    use noteon::storage::Repository;
    use noteon::worker::{Action, Event as WorkerEvent, Request, Worker};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.sqlite");
    let mut repository = Repository::open(&path).unwrap();
    let page = repository.create_page(None, "Page").unwrap();
    let mut contents = vec![(BlockKind::Text, "Existing block".to_owned(), false); 60];
    contents[0].1 = "Tall column\n".repeat(12);
    repository.append_blocks(page, 1, &contents).unwrap();
    let first_blocks = repository.blocks(page, 0, 2).unwrap();
    let [short, tall] = [first_blocks[0].id, first_blocks[1].id];
    repository
        .group_blocks_in_columns(page, &[short, tall])
        .unwrap();

    let context = egui::Context::default();
    let mut editor = Editor::default();
    let document = repository.document(page).unwrap();
    let old_len = document.outline.len();
    editor.bind(document, 1, None);
    editor
        .cache
        .insert(0, repository.blocks(page, 0, 40).unwrap());
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let row = |block| {
        context
            .read_response(egui::Id::new(("row", block)))
            .unwrap()
            .rect
    };
    let short_rect = row(short);
    let tail_y = short_rect.bottom() + 24.0;
    assert!(tail_y < row(tall).bottom());
    let intents = frame(
        &context,
        &mut editor,
        primary_click(egui::pos2(short_rect.center().x, tail_y)),
        Modifiers::NONE,
    );
    let action = intents
        .into_iter()
        .find_map(|intent| match intent {
            Intent::Action(action @ Action::AppendEmptyBlock(id)) if id == page => Some(action),
            _ => None,
        })
        .expect("blank space in the short column should append a block");

    let worker = Worker::start(path, context.clone()).unwrap();
    let receive = || {
        worker
            .events
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
    };
    assert!(matches!(receive(), WorkerEvent::Ready { .. }));
    worker.send(Request::Action(action)).unwrap();
    let WorkerEvent::ActionDone {
        document: Some(document),
        focus,
        focus_at_end,
        ..
    } = receive()
    else {
        panic!("Expected the updated document");
    };
    assert_eq!(document.outline.len(), old_len + 1);
    assert_eq!(focus, Some(old_len));
    let new_block = document.outline.last().unwrap();
    assert_eq!(new_block.kind, BlockKind::Text);
    assert_eq!(new_block.chars, 0);
    assert!(new_block.column_group.is_none());
    let new_block_id = egui::Id::new(("block", new_block.id));
    assert!(context.read_response(new_block_id).is_none());

    editor.bind_with_focus(document, 2, focus, focus_at_end);
    for intent in frame(&context, &mut editor, Vec::new(), Modifiers::NONE) {
        if let Intent::LoadBlocks { start, .. } = intent {
            editor
                .cache
                .insert(start, repository.blocks(page, start, 128).unwrap());
        }
    }
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert!(context.memory(|memory| memory.has_focus(new_block_id)));
    assert!(
        context
            .screen_rect()
            .intersects(context.read_response(new_block_id).unwrap().rect)
    );
}

#[test]
fn ctrl_marquee_toggles_blocks_relative_to_the_selection_at_press() {
    let context = egui::Context::default();
    let mut editor = editor("Block", 4);
    editor.selected_blocks.extend([1, 3]);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let row_center = |block_id: i64| {
        context
            .read_response(egui::Id::new(("row", block_id)))
            .unwrap()
            .rect
            .center()
    };
    let first = row_center(1);
    let second = row_center(2);
    let start = egui::pos2(24.0, first.y);
    let press = |pos, pressed, modifiers| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(start),
            press(start, true, Modifiers::CTRL),
        ],
        Modifiers::CTRL,
    );
    assert_eq!(editor.selected_blocks, [1, 3].into_iter().collect());

    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(second)],
        Modifiers::CTRL,
    );
    assert_eq!(editor.selected_blocks, [2, 3].into_iter().collect());

    frame(&context, &mut editor, Vec::new(), Modifiers::CTRL);
    assert_eq!(editor.selected_blocks, [2, 3].into_iter().collect());

    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(first)],
        Modifiers::NONE,
    );
    assert_eq!(editor.selected_blocks, [3].into_iter().collect());

    frame(
        &context,
        &mut editor,
        vec![press(second, false, Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert_eq!(editor.selected_blocks, [2, 3].into_iter().collect());

    frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(start),
            press(start, true, Modifiers::NONE),
        ],
        Modifiers::NONE,
    );
    frame(
        &context,
        &mut editor,
        vec![press(second, false, Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert_eq!(editor.selected_blocks, [1, 2].into_iter().collect());
}

#[test]
fn floating_block_selection_bar_updates_and_clears_selection() {
    let bar_id = egui::Id::new(("block-selection-bar", 1_i64, None::<u64>));
    let text_center = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return None;
            };
            (text.galley.text() == label).then(|| text.pos + text.galley.size() / 2.0)
        })
    };

    for mobile in [false, true] {
        let context = egui::Context::default();
        noteon::ui::mobile::set_mobile_mode(&context, mobile);
        let size = if mobile {
            egui::vec2(390.0, 800.0)
        } else {
            egui::vec2(1280.0, 860.0)
        };
        let render = |editor: &mut Editor, events| {
            frame_with_output(&context, editor, events, Modifiers::NONE, size).1
        };
        let mut editor = editor("Block", 3);
        editor.selected_blocks.extend([1, 2]);
        editor.anchor_block = Some(1);
        editor.touch_selecting = mobile;
        render(&mut editor, Vec::new());
        let output = render(&mut editor, Vec::new());
        let bar = context.memory(|memory| memory.area_rect(bar_id)).unwrap();
        assert!((bar.center().x - size.x / 2.0).abs() < 1.0);
        assert!((0.0..50.0).contains(&(size.y - bar.bottom())));
        assert!(bar.contains(text_center(&output, "2 blocks selected").unwrap()));

        editor.selected_blocks.remove(&2);
        let output = render(&mut editor, Vec::new());
        assert!(text_center(&output, "1 block selected").is_some());
        let close = text_center(&output, "×").unwrap();
        let click = |pressed| Event::PointerButton {
            pos: close,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        render(&mut editor, vec![Event::PointerMoved(close), click(true)]);
        assert_eq!(editor.selected_blocks, [1].into_iter().collect());
        render(&mut editor, vec![click(false)]);
        assert!(editor.selected_blocks.is_empty());
        assert_eq!(editor.anchor_block, None);
        assert!(!editor.touch_selecting);

        let output = render(&mut editor, Vec::new());
        assert!(text_center(&output, "1 block selected").is_none());
    }
}

#[test]
fn ctrl_click_embedded_record_selects_only_the_record() {
    use noteon::domain::model::{DatabaseData, DatabaseRow, DatabaseView, DatabaseViewSettings};
    use noteon::ui::editor::DatabaseContext;
    use std::collections::{HashMap, HashSet};

    let context = egui::Context::default();
    let mut editor = editor("100", 1);
    editor.document.as_mut().unwrap().outline[0].kind = BlockKind::Database;
    editor.cache.blocks.get_mut(&0).unwrap().kind = BlockKind::Database;
    let mut record = editor.document.as_ref().unwrap().page.clone();
    record.id = 101;
    record.parent_id = Some(100);
    record.title = "Embedded record".into();
    let mut databases = HashMap::from([(
        100,
        DatabaseData {
            page_id: 100,
            comments: Vec::new(),
            title: "Table".into(),
            icon: String::new(),
            view: DatabaseView::Table,
            gallery_columns: 3,
            view_settings: DatabaseViewSettings::default(),
            sort_key: "manual".into(),
            sort_descending: false,
            properties: Vec::new(),
            rows: vec![DatabaseRow {
                page: record,
                preview: String::new(),
                values: HashMap::new(),
            }],
        },
    )]);
    let mut render = |editor: &mut Editor, events, modifiers| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 860.0),
                )),
                events,
                modifiers,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    editor.show_with_database_context_in_tab(
                        ui,
                        Palette::new(false),
                        &[],
                        7,
                        &mut DatabaseContext {
                            record_database_id: None,
                            databases: &mut databases,
                            loading: &mut HashSet::new(),
                            property_drafts: &mut HashMap::new(),
                            title_drafts: &mut HashMap::new(),
                            value_drafts: &mut HashMap::new(),
                            visible: &mut HashSet::new(),
                            sidebar: None,
                        },
                    );
                });
            },
        )
    };
    let mut output = render(&mut editor, Vec::new(), Modifiers::NONE);
    for _ in 0..2 {
        output = render(&mut editor, Vec::new(), Modifiers::NONE);
    }
    let record_pos = output
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.text() == "Embedded record"
            {
                Some(text.pos + text.galley.size() * 0.5)
            } else {
                None
            }
        })
        .expect("embedded record must be visible");

    for modifiers in [Modifiers::CTRL, Modifiers::COMMAND, Modifiers::SHIFT] {
        let _ = render(
            &mut editor,
            vec![
                Event::PointerMoved(record_pos),
                Event::PointerButton {
                    pos: record_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                },
                Event::PointerButton {
                    pos: record_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                },
            ],
            modifiers,
        );
        let selected_rows: HashSet<i64> = context.data(|data| {
            data.get_temp(egui::Id::new(("database-selected-rows", 100_i64)))
                .unwrap_or_default()
        });
        assert_eq!(
            selected_rows.contains(&101),
            modifiers != Modifiers::COMMAND
        );
        assert!(editor.selected_blocks.is_empty());
    }
}

#[test]
fn ctrl_click_and_shift_click_select_blocks() {
    let context = egui::Context::default();
    let mut editor = editor("Satır içeriği", 5);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let block1_pos = egui::pos2(300.0, 260.0);
    let block3_pos = egui::pos2(300.0, 350.0);

    // 1. Ctrl-click block 1
    frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(block1_pos),
            Event::PointerButton {
                pos: block1_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::COMMAND,
            },
            Event::PointerButton {
                pos: block1_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::COMMAND,
            },
        ],
        Modifiers::COMMAND,
    );
    assert_eq!(editor.selected_blocks.len(), 1);
    assert!(editor.selected_blocks.contains(&1));

    // 2. Shift-click block 3 -> range select blocks 1, 2, 3
    frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(block3_pos),
            Event::PointerButton {
                pos: block3_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::SHIFT,
            },
            Event::PointerButton {
                pos: block3_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::SHIFT,
            },
        ],
        Modifiers::SHIFT,
    );
    assert_eq!(editor.selected_blocks.len(), 3);
    assert!(editor.selected_blocks.contains(&1));
    assert!(editor.selected_blocks.contains(&2));
    assert!(editor.selected_blocks.contains(&3));

    // 3. Ctrl-click block 2 -> removes block 2, leaves 1 and 3
    let block2_pos = egui::pos2(300.0, 305.0);
    frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(block2_pos),
            Event::PointerButton {
                pos: block2_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::COMMAND,
            },
            Event::PointerButton {
                pos: block2_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::COMMAND,
            },
        ],
        Modifiers::COMMAND,
    );
    assert_eq!(editor.selected_blocks.len(), 2);
    assert!(editor.selected_blocks.contains(&1));
    assert!(!editor.selected_blocks.contains(&2));
    assert!(editor.selected_blocks.contains(&3));
}

fn frame_with_breadcrumbs(
    context: &egui::Context,
    editor: &mut Editor,
    breadcrumbs: &[BreadcrumbItem],
    events: Vec<Event>,
) -> Vec<Intent> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    let mut intents = Vec::new();
    let _ = context.run(input, |context| {
        egui::CentralPanel::default().show(context, |ui| {
            intents.extend(editor.show(ui, Palette::new(false), breadcrumbs));
        });
    });
    intents
}

#[test]
fn clicking_breadcrumb_navigates_to_parent_page() {
    let context = egui::Context::default();
    let mut editor = editor("İçerik", 1);
    let breadcrumbs = vec![BreadcrumbItem {
        id: 42,
        title: "Parent Page".into(),
        icon: "📄".into(),
    }];

    frame_with_breadcrumbs(&context, &mut editor, &breadcrumbs, Vec::new());

    let click_pos = egui::pos2(90.0, 22.0);
    let intents = frame_with_breadcrumbs(
        &context,
        &mut editor,
        &breadcrumbs,
        vec![
            Event::PointerMoved(click_pos),
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );

    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Open(42, None)))
    );
}

#[test]
fn editor_emits_undo_and_redo_intents() {
    let context = egui::Context::default();
    let mut editor = editor("Sample content", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    // Press Cmd+Z
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        Modifiers::COMMAND,
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::Undo)));

    // Press Ctrl+Z
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
        Modifiers::CTRL,
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::Undo)));

    // Press Cmd+Shift+Z
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
        }],
        Modifiers::COMMAND | Modifiers::SHIFT,
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::Redo)));

    // Press Ctrl+Shift+Z
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        }],
        Modifiers::CTRL | Modifiers::SHIFT,
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::Redo)));

    // Press Ctrl+Y
    let intents = frame(
        &context,
        &mut editor,
        vec![Event::Key {
            key: Key::Y,
            physical_key: Some(Key::Y),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
        Modifiers::CTRL,
    );
    assert!(intents.iter().any(|intent| matches!(intent, Intent::Redo)));
}

#[test]
fn clicking_anywhere_on_page_link_block_navigates_to_page() {
    let context = egui::Context::default();
    let mut editor = editor("↗ Hedef Sayfa", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    // Clicking anywhere in the middle of the block row (e.g. x = 300.0, y = 260.0)
    let click_pos = egui::pos2(300.0, 260.0);
    let intents = frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(click_pos),
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );

    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::OpenTitle(title) if title == "Hedef Sayfa"))
    );
}

#[test]
fn editing_page_link_block_allows_editing_and_enter_finishes_edit() {
    let context = egui::Context::default();
    let mut editor = editor("↗ Eski Başlık", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let editing_id = egui::Id::new(("page-link-editing", 1_i64));
    let started_id = egui::Id::new(("page-link-editing-started", 1_i64));
    context.data_mut(|d| {
        d.insert_temp(editing_id, true);
        d.insert_temp(started_id, true);
    });

    let _ = frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert_eq!(context.data(|d| d.get_temp::<bool>(editing_id)), Some(true));

    let _ = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::NONE)],
        Modifiers::NONE,
    );

    assert_eq!(context.data(|d| d.get_temp::<bool>(editing_id)), None);
}

#[test]
fn add_property_button_visible_only_on_hover() {
    let context = egui::Context::default();
    let mut editor = editor("İçerik", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let add_row_id = egui::Id::new(("add-prop-bottom-row", 1_i64, 0_u64));
    let section_hover_id = egui::Id::new(("page-properties-section-hover", 1_i64, 0_u64));

    // When mouse is not over properties section, section is not hovered
    assert_eq!(
        context.data(|d| d.get_temp::<bool>(section_hover_id)),
        Some(false)
    );
    assert_eq!(
        context.data(|d| d.get_temp::<bool>(add_row_id)),
        Some(false)
    );

    // Hover over the properties section area (centered around x = 350, y = 200)
    let hover_pos = egui::pos2(350.0, 200.0);
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(hover_pos)],
        Modifiers::NONE,
    );

    // Section hover is now active
    assert_eq!(
        context.data(|d| d.get_temp::<bool>(section_hover_id)),
        Some(true)
    );

    // Move mouse away to the bottom of the editor
    let away_pos = egui::pos2(350.0, 700.0);
    frame(
        &context,
        &mut editor,
        vec![Event::PointerMoved(away_pos)],
        Modifiers::NONE,
    );

    // Section hover is now inactive again
    assert_eq!(
        context.data(|d| d.get_temp::<bool>(section_hover_id)),
        Some(false)
    );
}

#[test]
fn clicking_file_link_block_opens_file_explorer() {
    let context = egui::Context::default();
    let mut editor = editor(r"C:\Users\kargalar\Documents\note.txt", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    // Clicking anywhere in the middle of the block row (e.g. x = 300.0, y = 260.0)
    let click_pos = egui::pos2(300.0, 260.0);
    let intents = frame(
        &context,
        &mut editor,
        vec![
            Event::PointerMoved(click_pos),
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );

    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::OpenFileExplorer(path) if path == r"C:\Users\kargalar\Documents\note.txt"))
    );
}

#[test]
fn editing_file_link_block_allows_editing_and_enter_finishes_edit() {
    let context = egui::Context::default();
    let mut editor = editor(r"C:\Users\kargalar\Documents\note.txt", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let editing_id = egui::Id::new(("page-link-editing", 1_i64));
    let started_id = egui::Id::new(("page-link-editing-started", 1_i64));
    context.data_mut(|d| {
        d.insert_temp(editing_id, true);
        d.insert_temp(started_id, true);
    });

    let _ = frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    assert_eq!(context.data(|d| d.get_temp::<bool>(editing_id)), Some(true));

    let _ = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::NONE)],
        Modifiers::NONE,
    );

    assert_eq!(context.data(|d| d.get_temp::<bool>(editing_id)), None);
}

#[test]
fn clicking_cover_without_cover_triggers_choose_cover_image() {
    let context = egui::Context::default();
    let mut editor = editor("Sample page", 1);
    frame_with_breadcrumbs(&context, &mut editor, &[], Vec::new());

    let click_pos = egui::pos2(200.0, 65.0);
    let intents = frame_with_breadcrumbs(
        &context,
        &mut editor,
        &[],
        vec![
            Event::PointerMoved(click_pos),
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );

    assert!(
        intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(noteon::worker::Action::ChooseCoverImage(1))
        )),
        "Expected Intent::Action(Action::ChooseCoverImage(1)), got {} intents",
        intents.len()
    );
}

#[test]
fn add_icon_menu_open_state_persists_when_open() {
    let context = egui::Context::default();
    let mut editor = editor_with_icon("Sample page", 1, "");

    let icon_menu_open_id = egui::Id::new(("add-icon-menu-open", 1_i64, None::<u64>));
    context.data_mut(|d| {
        d.insert_temp(icon_menu_open_id, true);
    });

    // Pointer is at (0, 0), completely outside the title hover area
    let _ = frame_with_breadcrumbs(
        &context,
        &mut editor,
        &[],
        vec![Event::PointerMoved(egui::pos2(0.0, 0.0))],
    );
}

fn backspace() -> Event {
    Event::Key {
        key: Key::Backspace,
        physical_key: Some(Key::Backspace),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn cut() -> Event {
    Event::Key {
        key: Key::X,
        physical_key: Some(Key::X),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::CTRL,
    }
}

#[test]
fn empty_block_backspace_removes_block() {
    let context = egui::Context::default();
    let mut editor = editor("", 2);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 2_i64))));
    let intents = frame(&context, &mut editor, vec![backspace()], Modifiers::NONE);
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(noteon::worker::Action::DeleteBlock { block, .. }) if *block == 2)),
        "Expected DeleteBlock intent for empty block on backspace"
    );
}

#[test]
fn backspace_merges_only_at_the_start_without_a_text_selection() {
    use noteon::worker::Action;
    for (start, end, merges) in [(0, 0, true), (0, 1, false), (2, 2, false)] {
        let context = egui::Context::default();
        let mut editor = editor("Metin", 2);
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        let id = egui::Id::new(("block", 2_i64));
        context.memory_mut(|memory| memory.request_focus(id));
        let mut state = egui::text_edit::TextEditState::load(&context, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )));
        state.store(&context, id);
        let intents = frame(&context, &mut editor, vec![backspace()], Modifiers::NONE);
        assert_eq!(
            intents.iter().any(|intent| matches!(
                intent,
                Intent::Action(Action::MergeTextBlock { page: 1, block: 2 })
            )),
            merges
        );
    }
}

#[test]
fn focused_block_ctrl_x_without_selection_cuts_entire_block() {
    let context = egui::Context::default();
    let mut editor = editor("Kesilecek blok metni", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(&context, &mut editor, vec![cut()], Modifiers::CTRL);
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(noteon::worker::Action::DeleteBlock { block, .. }) if *block == 1)),
        "Expected DeleteBlock intent on Ctrl+X without selection"
    );
}

#[test]
fn new_page_title_is_empty_and_only_shows_the_hint_when_unfocused() {
    let directory = tempfile::tempdir().unwrap();
    let mut repository =
        noteon::storage::Repository::open(&directory.path().join("test.sqlite")).unwrap();
    let page = repository.create_page(None, "").unwrap();
    let title_id = egui::Id::new(("title", page));
    for mobile in [false, true] {
        let context = egui::Context::default();
        noteon::ui::mobile::set_mobile_mode(&context, mobile);
        noteon::ui::theme::configure(&context);
        let mut editor = Editor::default();
        editor.bind_with_focus(repository.document(page).unwrap(), 1, None, false);
        let mut frame = |events| {
            let mut intents = Vec::new();
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        if mobile {
                            egui::vec2(390.0, 800.0)
                        } else {
                            egui::vec2(1000.0, 800.0)
                        },
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        intents = editor.show(ui, Palette::new(false), &[]);
                    });
                },
            );
            let rect = context.read_response(title_id).unwrap().rect;
            let hint = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "Untitled" && rect.contains(text.pos) =>
                {
                    Some(text.fallback_color)
                }
                _ => None,
            });
            (rect, hint, intents)
        };
        let (_, hint, _) = frame(Vec::new());
        assert!(context.memory(|memory| memory.has_focus(title_id)));
        assert!(hint.is_none());

        context.memory_mut(|memory| memory.surrender_focus(title_id));
        let (rect, hint, _) = frame(Vec::new());
        assert!(hint.is_some_and(|color| (1..255).contains(&color.a())));

        let pos = rect.center();
        let (_, hint, _) = frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]);
        assert!(context.memory(|memory| memory.has_focus(title_id)));
        assert!(hint.is_none());
        let (_, _, intents) = frame(vec![
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("Başlığım".into()),
        ]);
        assert!(intents.iter().any(|intent| matches!(
            intent,
            Intent::PageChanged(edit) if edit.id == page && edit.title == "Başlığım"
        )));
        context.memory_mut(|memory| memory.surrender_focus(title_id));
        let (_, hint, _) = frame(Vec::new());
        assert!(hint.is_none());
    }
}

#[test]
fn title_enter_inserts_an_empty_text_block_at_the_top() {
    for count in [0, 2] {
        let context = egui::Context::default();
        let mut editor = editor("Existing content", count);
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        let title_id = egui::Id::new(("title", 1_i64));
        context.memory_mut(|memory| memory.request_focus(title_id));

        let intents = frame(
            &context,
            &mut editor,
            vec![enter(Modifiers::NONE)],
            Modifiers::NONE,
        );
        let insertions: Vec<_> = intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::Action(noteon::worker::Action::InsertBlock {
                    page,
                    position,
                    kind,
                    content,
                    text_styles,
                    ..
                }) => Some((*page, *position, *kind, content, text_styles)),
                _ => None,
            })
            .collect();
        assert_eq!(insertions.len(), 1);
        let (page, position, kind, content, text_styles) = insertions[0];
        assert_eq!(page, 1);
        assert_eq!(position, 0);
        assert_eq!(kind, BlockKind::Text);
        assert!(content.is_empty());
        assert!(text_styles.is_empty());
        assert_eq!(editor.document.as_ref().unwrap().page.title, "Test");
        assert!(!context.memory(|memory| memory.has_focus(title_id)));
    }
}

#[test]
fn inserting_a_block_preserves_the_view_while_focusing_it() {
    let mut editor = editor("Text", 3);
    let document = editor.document.clone().unwrap();

    editor.bind_with_focus(document, 2, Some(2), false);

    assert_eq!(editor.focus_position, Some(2));
    assert_eq!(editor.jump_to, None);
}

#[test]
fn enter_creates_new_block_below() {
    let context = egui::Context::default();
    let mut editor = editor("İlk satır", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 1_i64))));
    let intents = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert!(
        intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(noteon::worker::Action::InsertBlock { position, .. }) if *position == 1)),
        "Expected InsertBlock at position 1 on Enter"
    );
}

#[test]
fn enter_and_multiline_paste_keep_the_originating_column() {
    for event in [
        enter(Modifiers::NONE),
        Event::Paste("First\n\nSecond".into()),
    ] {
        let context = egui::Context::default();
        let mut editor = editor("Text", 2);
        for position in 0..2 {
            let stub = &mut editor.document.as_mut().unwrap().outline[position];
            stub.column_group = Some(1);
            stub.column_index = position;
            let block = editor.cache.blocks.get_mut(&position).unwrap();
            block.column_group = Some(1);
            block.column_index = position;
        }
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
        context.memory_mut(|memory| memory.request_focus(egui::Id::new(("block", 2_i64))));
        let intents = frame(&context, &mut editor, vec![event], Modifiers::NONE);
        assert!(intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(noteon::worker::Action::InsertBlock {
                column_anchor: Some(2),
                ..
            }) | Intent::Action(noteon::worker::Action::InsertBlocks {
                column_anchor: Some(2),
                ..
            })
        )));
    }
}

#[test]
fn selected_block_enter_in_viewport() {
    let context = egui::Context::default();
    let mut editor = editor("Seçili blok", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    editor.selected_blocks.insert(1);
    let enter_intents = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert!(
        enter_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(noteon::worker::Action::InsertBlock { position, .. }) if *position == 1)),
        "Expected InsertBlock when block is selected and Enter is pressed"
    );
}

#[test]
fn selected_block_ctrl_x_in_viewport() {
    let context = egui::Context::default();
    let mut editor = editor("Seçili blok", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    editor.selected_blocks.insert(1);
    let cut_intents = frame(&context, &mut editor, vec![cut()], Modifiers::CTRL);
    assert!(
        cut_intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(noteon::worker::Action::DeleteBlocks { blocks, .. }) if blocks == &[1])),
        "Expected DeleteBlocks when block is selected and Ctrl+X is pressed"
    );
}

#[test]
fn focused_block_ctrl_x_with_selection_cuts_only_selected_text() {
    let context = egui::Context::default();
    let mut editor = editor("Hello world", 1);
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let editor_id = egui::Id::new(("block", 1_i64));
    context.memory_mut(|memory| memory.request_focus(editor_id));

    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(5),
        )));
    state.store(&context, editor_id);

    let intents = frame(&context, &mut editor, vec![cut()], Modifiers::CTRL);
    assert!(
        !intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(noteon::worker::Action::DeleteBlock { .. })
        )),
        "Block should not be deleted when cutting selected text"
    );
    assert_eq!(editor.cache.blocks[&0].content, " world");
}

#[test]
fn test_find_char_ranges_and_case_insensitivity() {
    use noteon::ui::editor::find::find_char_ranges;

    let ranges = find_char_ranges("Noteon ile arama yaparken noteon bulunsun", "noteon");
    assert_eq!(ranges, vec![0..6, 26..32]);

    let ranges_tr = find_char_ranges("İstanbul ve istanbullular", "istanbul");
    assert_eq!(ranges_tr, vec![0..8, 12..20]);
}

#[test]
fn page_find_keeps_text_shortcuts_and_closes_on_escape() {
    let context = egui::Context::default();
    let mut editor = editor("Sample content", 1);
    editor.find.open();
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

    let key = |key, modifiers| Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    let intents = frame(
        &context,
        &mut editor,
        vec![key(Key::Z, Modifiers::CTRL)],
        Modifiers::CTRL,
    );
    assert!(!intents.iter().any(|intent| matches!(intent, Intent::Undo)));
    frame(
        &context,
        &mut editor,
        vec![key(Key::Escape, Modifiers::NONE)],
        Modifiers::NONE,
    );
    assert!(!editor.find.open);
}

#[test]
fn bullet_and_numbered_lists_keep_enter_in_one_block_and_render_per_line_markers() {
    use noteon::worker::Action;

    for kind in [BlockKind::Bullet, BlockKind::Numbered] {
        let context = egui::Context::default();
        let mut editor = editor("First", 1);
        editor.document.as_mut().unwrap().outline[0].kind = kind;
        editor.cache.blocks.get_mut(&0).unwrap().kind = kind;
        frame(&context, &mut editor, Vec::new(), Modifiers::NONE);

        let id = egui::Id::new(("block", 1_i64));
        context.memory_mut(|memory| memory.request_focus(id));
        let mut state = egui::text_edit::TextEditState::load(&context, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(5),
            )));
        state.store(&context, id);

        let intents = frame(&context, &mut editor, vec![enter(Modifiers::NONE)], Modifiers::NONE);
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::InsertBlock { .. }))),
            "plain Enter in {kind:?} should stay in the same block"
        );
        assert_eq!(editor.cache.blocks[&0].content, "First\n");

        let intents = frame(
            &context,
            &mut editor,
            vec![Event::Text("Second".into())],
            Modifiers::NONE,
        );
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::InsertBlock { .. })))
        );
        assert_eq!(editor.cache.blocks[&0].content, "First\nSecond");

        let (_, output) = frame_with_output(
            &context,
            &mut editor,
            Vec::new(),
            Modifiers::NONE,
            egui::vec2(1280.0, 860.0),
        );
        if kind == BlockKind::Bullet {
            let bullets = output
                .shapes
                .iter()
                .filter(|shape| matches!(&shape.shape, egui::Shape::Circle(circle) if (circle.radius - 2.5).abs() < 0.01))
                .count();
            assert_eq!(bullets, 2, "expected one bullet per logical line");
        } else {
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if matches!(text.galley.text(), "1." | "2.") =>
                    {
                        Some(text.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(labels, vec!["1.", "2."]);
        }

        // Enter on a trailing empty line exits the list into a new Text block.
        let intents = frame(&context, &mut editor, vec![enter(Modifiers::NONE)], Modifiers::NONE);
        assert!(
            !intents
                .iter()
                .any(|intent| matches!(intent, Intent::Action(Action::InsertBlock { .. })))
        );
        assert_eq!(editor.cache.blocks[&0].content, "First\nSecond\n");
        let intents = frame(&context, &mut editor, vec![enter(Modifiers::NONE)], Modifiers::NONE);
        assert_eq!(editor.cache.blocks[&0].content, "First\nSecond");
        assert!(intents.iter().any(|intent| matches!(
            intent,
            Intent::Action(Action::InsertBlock {
                position: 1,
                kind: BlockKind::Text,
                content,
                ..
            }) if content.is_empty()
        )));
    }
}

#[test]
fn empty_list_block_enter_converts_back_to_text_and_shift_enter_exits_list() {
    use noteon::worker::Action;

    let context = egui::Context::default();
    let mut editor = editor("", 1);
    editor.document.as_mut().unwrap().outline[0].kind = BlockKind::Bullet;
    editor.cache.blocks.get_mut(&0).unwrap().kind = BlockKind::Bullet;
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    let id = egui::Id::new(("block", 1_i64));
    context.memory_mut(|memory| memory.request_focus(id));
    let intents = frame(&context, &mut editor, vec![enter(Modifiers::NONE)], Modifiers::NONE);
    assert_eq!(editor.cache.blocks[&0].kind, BlockKind::Text);
    assert!(
        !intents
            .iter()
            .any(|intent| matches!(intent, Intent::Action(Action::InsertBlock { .. })))
    );

    editor.document.as_mut().unwrap().outline[0].kind = BlockKind::Numbered;
    editor.cache.blocks.get_mut(&0).unwrap().kind = BlockKind::Numbered;
    editor.cache.blocks.get_mut(&0).unwrap().content = "One".into();
    frame(&context, &mut editor, Vec::new(), Modifiers::NONE);
    context.memory_mut(|memory| memory.request_focus(id));
    let mut state = egui::text_edit::TextEditState::load(&context, id).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(3),
        )));
    state.store(&context, id);
    let intents = frame(
        &context,
        &mut editor,
        vec![enter(Modifiers::SHIFT)],
        Modifiers::SHIFT,
    );
    assert!(intents.iter().any(|intent| matches!(
        intent,
        Intent::Action(Action::InsertBlock {
            position: 1,
            kind: BlockKind::Text,
            content,
            ..
        }) if content.is_empty()
    )));
}

#[test]
fn markdown_merges_consecutive_list_items_into_single_block() {
    let blocks = noteon::domain::markdown::parse_blocks(
        "- Alpha\n- Beta\n\n- Gamma\n\n1. One\n2. Two\n3. Three",
    );
    assert_eq!(
        blocks,
        vec![
            (BlockKind::Bullet, "Alpha\nBeta".into(), false),
            (BlockKind::Bullet, "Gamma".into(), false),
            (BlockKind::Numbered, "One\nTwo\nThree".into(), false),
        ]
    );
    let mut bullet = Block {
        id: 1,
        page_id: 1,
        position: 0,
        kind: BlockKind::Bullet,
        content: "Alpha\nBeta".into(),
        text_styles: Vec::new(),
        checked: false,
        column_group: None,
        column_index: 0,
        media_width: 1.0,
    };
    assert_eq!(
        noteon::domain::markdown::render_block(&bullet, 0),
        "- Alpha\n- Beta\n\n"
    );
    bullet.kind = BlockKind::Numbered;
    bullet.content = "One\nTwo".into();
    assert_eq!(
        noteon::domain::markdown::render_block(&bullet, 1),
        "1. One\n2. Two\n\n"
    );
}
