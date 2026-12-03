use eframe::egui::{self, Event, Key, Modifiers};
use noteon::domain::model::Page;
use noteon::ui::{Intent, palette::Palette, sidebar::Sidebar};

fn test_pages() -> Vec<Page> {
    (1..=5)
        .map(|id| Page {
            id,
            parent_id: None,
            title: format!("Page {id}"),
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
        })
        .collect()
}

fn frame_sidebar(
    context: &egui::Context,
    sidebar: &mut Sidebar,
    events: Vec<Event>,
    modifiers: Modifiers,
) -> Vec<Intent> {
    render_sidebar(context, sidebar, events, modifiers).0
}

fn render_sidebar(
    context: &egui::Context,
    sidebar: &mut Sidebar,
    events: Vec<Event>,
    modifiers: Modifiers,
) -> (Vec<Intent>, egui::FullOutput) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(260.0, 800.0),
        )),
        events,
        modifiers,
        ..Default::default()
    };
    let mut intents = Vec::new();
    let output = context.run(input, |context| {
        egui::SidePanel::left("sidebar").show(context, |ui| {
            intents.extend(sidebar.show(ui, None, false, Palette::new(false), true));
        });
    });
    (intents, output)
}

fn page_position(output: &egui::FullOutput, title: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(label) if label.galley.text() == title => {
                Some(label.pos + label.galley.size() * 0.5)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("page row was not rendered: {title}"))
}

#[test]
fn sidebar_select_single_sets_page_and_anchor() {
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(test_pages());

    sidebar.select_single(3);
    assert_eq!(sidebar.selected_pages.len(), 1);
    assert!(sidebar.selected_pages.contains(&3));
    assert_eq!(sidebar.anchor_page, Some(3));
}

#[test]
fn sidebar_page_menu_copies_the_link_or_exports_the_clicked_page() {
    use egui::PointerButton;
    use noteon::ui::text;
    use noteon::worker::Action;

    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    noteon::ui::mobile::set_mobile_mode(&context, false);
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(test_pages());
    sidebar.select_single(1);
    let mut render = |events| render_sidebar(&context, &mut sidebar, events, Modifiers::NONE);
    let (_, output) = render(Vec::new());
    let page = page_position(&output, "Page 3");
    let pointer = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };

    for label in [text::COPY_PAGE_LINK, text::EXPORT_MARKDOWN] {
        render(vec![Event::PointerMoved(page)]);
        render(vec![pointer(page, PointerButton::Secondary, true)]);
        render(vec![pointer(page, PointerButton::Secondary, false)]);
        let (_, output) = render(Vec::new());
        let target = page_position(&output, label);
        render(vec![Event::PointerMoved(target)]);
        render(vec![pointer(target, PointerButton::Primary, true)]);
        let (intents, _) = render(vec![pointer(target, PointerButton::Primary, false)]);
        assert!(intents.iter().any(|intent| match label {
            text::COPY_PAGE_LINK => matches!(intent, Intent::CopyPageLink(3)),
            _ => matches!(intent, Intent::Action(Action::Export(3))),
        }));
    }
}

#[test]
fn sidebar_ctrl_click_and_shift_click_and_delete() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(test_pages());

    let (_, output) = render_sidebar(&context, &mut sidebar, Vec::new(), Modifiers::NONE);
    let page1_pos = page_position(&output, "Page 1");
    let page2_pos = page_position(&output, "Page 2");
    let page3_pos = page_position(&output, "Page 3");

    // 1. Regular click on Page 1 -> selects Page 1
    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(page1_pos),
            Event::PointerButton {
                pos: page1_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: page1_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    assert_eq!(sidebar.selected_pages.len(), 1);
    assert!(sidebar.selected_pages.contains(&1));
    assert_eq!(sidebar.anchor_page, Some(1));

    // 2. Shift-click Page 3 -> selects Page 1, 2, 3
    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(page3_pos),
            Event::PointerButton {
                pos: page3_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::SHIFT,
            },
            Event::PointerButton {
                pos: page3_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::SHIFT,
            },
        ],
        Modifiers::SHIFT,
    );
    assert_eq!(sidebar.selected_pages.len(), 3);
    assert!(sidebar.selected_pages.contains(&1));
    assert!(sidebar.selected_pages.contains(&2));
    assert!(sidebar.selected_pages.contains(&3));

    // 3. Ctrl-click Page 2 -> removes Page 2 from selection
    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(page2_pos),
            Event::PointerButton {
                pos: page2_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::COMMAND,
            },
            Event::PointerButton {
                pos: page2_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::COMMAND,
            },
        ],
        Modifiers::COMMAND,
    );
    assert_eq!(sidebar.selected_pages.len(), 2);
    assert!(sidebar.selected_pages.contains(&1));
    assert!(!sidebar.selected_pages.contains(&2));
    assert!(sidebar.selected_pages.contains(&3));

    // 4. Delete key trashes all selected pages
    let intents = frame_sidebar(
        &context,
        &mut sidebar,
        vec![Event::Key {
            key: Key::Delete,
            physical_key: Some(Key::Delete),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(sidebar.selected_pages.is_empty());
    assert_eq!(sidebar.anchor_page, None);
    let has_trash_pages = intents
        .iter()
        .any(|i| matches!(i, Intent::Action(noteon::worker::Action::TrashPages(_))));
    let trashed: Vec<_> = intents
        .into_iter()
        .flat_map(|intent| match intent {
            Intent::Action(noteon::worker::Action::Trash(id)) => vec![id],
            Intent::Action(noteon::worker::Action::TrashPages(ids)) => ids,
            _ => Vec::new(),
        })
        .collect();
    assert!(has_trash_pages);
    assert!(trashed.contains(&1));
    assert!(trashed.contains(&3));
}

#[test]
fn sidebar_escape_clears_selection() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(test_pages());

    frame_sidebar(&context, &mut sidebar, Vec::new(), Modifiers::NONE);
    sidebar.selected_pages.insert(1);
    sidebar.selected_pages.insert(2);
    sidebar.anchor_page = Some(1);

    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(egui::pos2(50.0, 50.0)),
            Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    assert!(sidebar.selected_pages.is_empty());
    assert_eq!(sidebar.anchor_page, None);
}

#[test]
fn sidebar_ancestors_returns_hierarchy_in_root_to_leaf_order() {
    let mut sidebar = Sidebar::default();
    let mut pages = test_pages();
    // 1 -> 2 -> 3
    pages[1].parent_id = Some(1);
    pages[2].parent_id = Some(2);
    sidebar.set_pages(pages);

    let ancestors = sidebar.ancestors(3);
    assert_eq!(ancestors.len(), 2);
    assert_eq!(ancestors[0].id, 1);
    assert_eq!(ancestors[0].title, "Page 1");
    assert_eq!(ancestors[1].id, 2);
    assert_eq!(ancestors[1].title, "Page 2");

    let ancestors_root = sidebar.ancestors(1);
    assert!(ancestors_root.is_empty());
}

#[test]
fn sidebar_clicking_outside_clears_selection() {
    let context = egui::Context::default();
    noteon::ui::theme::configure(&context);
    let mut sidebar = Sidebar::default();
    sidebar.set_pages(test_pages());

    let (_, output) = render_sidebar(&context, &mut sidebar, Vec::new(), Modifiers::NONE);
    let page1_pos = page_position(&output, "Page 1");
    // 1. Click on Page 1 -> selects Page 1
    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(page1_pos),
            Event::PointerButton {
                pos: page1_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: page1_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    assert_eq!(sidebar.selected_pages.len(), 1);
    assert!(sidebar.selected_pages.contains(&1));

    // 2. Click outside (e.g. at x=400, y=300, table/editor area)
    let outside_pos = egui::pos2(400.0, 300.0);
    frame_sidebar(
        &context,
        &mut sidebar,
        vec![
            Event::PointerMoved(outside_pos),
            Event::PointerButton {
                pos: outside_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: outside_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    assert!(sidebar.selected_pages.is_empty());
    assert_eq!(sidebar.anchor_page, None);
}
