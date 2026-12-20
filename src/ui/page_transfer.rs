use crate::domain::model::PageId;
use crate::domain::page_link;
use crate::ui::{Intent, text};
use crate::worker::Action;
use eframe::egui::{self, Context, Id, Key, Modifiers, Ui};

#[derive(Clone, Debug)]
pub struct PageDragPayload {
    pub pages: Vec<PageId>,
}

#[derive(Clone)]
struct PageClipboard {
    text: String,
    pages: Vec<PageId>,
    cut: bool,
}

fn clipboard_id() -> Id {
    Id::new("page-clipboard")
}

pub fn copy_pages(context: &Context, pages: Vec<PageId>, titles: &[String], cut: bool) {
    if pages.is_empty() {
        return;
    }
    // Keep the OS clipboard readable, and accept rich paste only for our own payload.
    let text = pages
        .iter()
        .zip(titles)
        .map(|(id, title)| format!("[{title}]({})", page_link::url(id)))
        .collect::<Vec<_>>()
        .join("\n");
    context.copy_text(text.clone());
    crate::ui::block_clipboard::clear(context);
    context.data_mut(|data| {
        data.insert_temp(clipboard_id(), PageClipboard { text, pages, cut });
    });
}

pub(crate) fn show_page_file_actions(ui: &mut Ui, page: PageId, intents: &mut Vec<Intent>) {
    if !cfg!(target_os = "android") && ui.button(text::COPY_PAGE_LINK).clicked() {
        intents.push(Intent::CopyPageLink(page));
        ui.close_menu();
    }
    if ui.button(text::EXPORT_MARKDOWN).clicked() {
        intents.push(Intent::Action(Action::Export(page)));
        ui.close_menu();
    }
}

pub(crate) fn copy_page_link(context: &Context, page: PageId) {
    clear_clipboard(context);
    crate::ui::block_clipboard::clear(context);
    context.copy_text(page_link::url(page));
}

pub(super) fn clear_clipboard(context: &Context) {
    context.data_mut(|data| data.remove::<PageClipboard>(clipboard_id()));
}

pub fn is_cut(context: &Context, page: PageId) -> bool {
    context.data(|data| {
        data.get_temp::<PageClipboard>(clipboard_id())
            .is_some_and(|clipboard| clipboard.cut && clipboard.pages.contains(&page))
    })
}

pub fn finish_cut(context: &Context, pages: &[PageId]) {
    context.data_mut(|data| {
        if let Some(mut clipboard) = data.get_temp::<PageClipboard>(clipboard_id())
            && clipboard.cut
            && clipboard.pages == pages
        {
            clipboard.cut = false;
            data.insert_temp(clipboard_id(), clipboard);
        }
    });
}

pub fn has_clipboard(context: &Context) -> bool {
    context.data(|data| data.get_temp::<PageClipboard>(clipboard_id()).is_some())
}

pub fn clipboard_page_count(context: &Context) -> usize {
    context.data(|data| {
        data.get_temp::<PageClipboard>(clipboard_id())
            .map_or(0, |clipboard| clipboard.pages.len())
    })
}

pub fn paste_action(
    context: &Context,
    parent: Option<PageId>,
    position: Option<usize>,
    replace_block: Option<i64>,
) -> Option<Action> {
    let clipboard = context.data(|data| data.get_temp::<PageClipboard>(clipboard_id()))?;
    Some(Action::TransferPages {
        pages: clipboard.pages,
        parent,
        position,
        replace_block,
        selected_blocks: Vec::new(),
        copy: !clipboard.cut,
    })
}

fn clipboard_text_matches(pasted: &str, expected: &str) -> bool {
    pasted == expected || pasted.replace("\r\n", "\n") == expected
}

pub fn take_paste(
    ui: &Ui,
    parent: PageId,
    position: Option<usize>,
    replace_block: Option<i64>,
) -> Option<Action> {
    take_paste_into(ui, Some(parent), position, replace_block)
}

pub fn take_paste_into(
    ui: &Ui,
    parent: Option<PageId>,
    position: Option<usize>,
    replace_block: Option<i64>,
) -> Option<Action> {
    let clipboard = ui
        .ctx()
        .data(|data| data.get_temp::<PageClipboard>(clipboard_id()))?;
    let pasted = ui.input_mut(|input| {
        if let Some(index) = input.events.iter().position(|event| {
            matches!(event, egui::Event::Paste(text) if clipboard_text_matches(text, &clipboard.text))
        }) {
            input.events.remove(index);
            return Some(());
        }
        None
    });
    pasted?;
    Some(Action::TransferPages {
        pages: clipboard.pages,
        parent,
        position,
        replace_block,
        selected_blocks: Vec::new(),
        copy: !clipboard.cut,
    })
}

pub fn clipboard_shortcut(ui: &Ui) -> Option<bool> {
    ui.input_mut(|input| {
        let cut = input.consume_key(Modifiers::COMMAND, Key::X)
            || input.consume_key(Modifiers::CTRL, Key::X)
            || input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Cut));
        let copy = input.consume_key(Modifiers::COMMAND, Key::C)
            || input.consume_key(Modifiers::CTRL, Key::C)
            || input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Copy));
        if cut || copy {
            input
                .events
                .retain(|event| !matches!(event, egui::Event::Cut | egui::Event::Copy));
            Some(cut)
        } else {
            None
        }
    })
}

pub fn drop_target(
    ui: &Ui,
    rect: egui::Rect,
    parent: Option<PageId>,
    position: Option<usize>,
    palette: crate::ui::palette::Palette,
    intents: &mut Vec<crate::ui::Intent>,
) {
    let response = ui.interact(
        rect.intersect(ui.clip_rect()),
        ui.id().with(("page-transfer-drop", parent, position)),
        egui::Sense::hover(),
    );
    if let Some(payload) = response.dnd_hover_payload::<PageDragPayload>() {
        if parent.is_some_and(|p| payload.pages.contains(&p)) {
            return;
        }
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            4.0,
            egui::Stroke::new(2.0_f32, palette.accent),
            egui::StrokeKind::Inside,
        );
        if let Some(payload) = response.dnd_release_payload::<PageDragPayload>() {
            intents.push(crate::ui::Intent::Action(Action::TransferPages {
                pages: payload.pages.clone(),
                parent,
                position,
                replace_block: None,
                selected_blocks: Vec::new(),
                copy: false,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_a_link_replaces_pending_page_transfer_with_plain_text() {
        let context = Context::default();
        let output = context.run(egui::RawInput::default(), |context| {
            copy_pages(context, vec![1], &["Cut page".into()], true);
            assert!(is_cut(context, 1));
            copy_page_link(context, 42);
            assert!(!is_cut(context, 1));
        });
        assert!(matches!(
            output.platform_output.commands.last(),
            Some(egui::OutputCommand::CopyText(text)) if text == "noteon://page/42"
        ));
    }
}
