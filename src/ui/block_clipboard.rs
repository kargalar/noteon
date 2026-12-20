use crate::domain::model::{Block, BlockId, BlockKind, PageId};
use crate::worker::{Action, MediaSource};
use eframe::egui::{self, Context, Id, Ui};

#[derive(Clone)]
struct BlockClipboard {
    text: String,
    blocks: Vec<Block>,
}

fn clipboard_id() -> Id {
    Id::new("block-clipboard")
}

pub fn copy(context: &Context, blocks: Vec<Block>) {
    if blocks.is_empty() {
        return;
    }
    let text = blocks
        .iter()
        .map(|block| match block.kind {
            BlockKind::Database | BlockKind::PageLink => {
                format!(
                    "[{}]({})",
                    block.kind.label(),
                    crate::domain::page_link::url(&block.content)
                )
            }
            _ => block.content.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    context.copy_text(text.clone());
    crate::ui::page_transfer::clear_clipboard(context);
    context.data_mut(|data| data.insert_temp(clipboard_id(), BlockClipboard { text, blocks }));
}

pub(super) fn clear(context: &Context) {
    context.data_mut(|data| data.remove::<BlockClipboard>(clipboard_id()));
}

pub fn take_paste(
    ui: &Ui,
    page: PageId,
    position: usize,
    replace_block: Option<BlockId>,
) -> Option<Action> {
    let clipboard = ui
        .ctx()
        .data(|data| data.get_temp::<BlockClipboard>(clipboard_id()))?;
    ui.input_mut(|input| {
        let index = input.events.iter().position(|event| {
            matches!(
                event,
                egui::Event::Paste(text)
                    if text == &clipboard.text || text.replace("\r\n", "\n") == clipboard.text
            )
        })?;
        input.events.remove(index);
        Some(())
    })?;
    Some(Action::PasteBlocks {
        page,
        position,
        replace_block,
        blocks: clipboard.blocks,
    })
}

pub fn take_media_paste(
    ui: &Ui,
    page: PageId,
    position: usize,
    column_anchor: Option<BlockId>,
) -> Vec<Action> {
    take_media_sources(ui)
        .into_iter()
        .enumerate()
        .map(|(offset, source)| Action::ImportMedia {
            page,
            position: position + offset,
            column_anchor,
            source,
        })
        .collect()
}

pub fn take_text_paste(ui: &Ui, multiline_only: bool) -> Option<String> {
    ui.input_mut(|input| {
        let index = input.events.iter().position(|event| {
            matches!(event, egui::Event::Paste(text)
                if !text.is_empty() && (!multiline_only || text.contains(['\n', '\r'])))
        })?;
        let egui::Event::Paste(text) = input.events.remove(index) else {
            unreachable!("only paste events are selected");
        };
        Some(text)
    })
}

/// Read copied files or image data from the OS clipboard.
#[cfg(not(target_os = "android"))]
pub fn take_media_sources(ui: &Ui) -> Vec<MediaSource> {
    let (text, pressed, release) = ui.input(|input| {
        (
            input.events.iter().find_map(|event| match event {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            }),
            input.events.iter().any(|event| paste_key(event, true)),
            input.events.iter().any(|event| paste_key(event, false)),
        )
    });
    if !ui.is_enabled() || (text.is_none() && !pressed && !release) {
        return Vec::new();
    }
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return Vec::new();
    };
    // egui-winit swallows the key press and emits Paste only for nonempty text.
    // A release-only event can therefore recover media-only pastes without duplicating text pastes.
    let clipboard_text = clipboard.get_text().ok().filter(|text| !text.is_empty());
    if text
        .as_ref()
        .is_some_and(|text| clipboard_text.as_ref() != Some(text))
        || (text.is_none() && !pressed && clipboard_text.is_some())
    {
        return Vec::new();
    }
    let mut sources: Vec<MediaSource> = clipboard
        .get()
        .file_list()
        .unwrap_or_default()
        .into_iter()
        .filter(|path| BlockKind::from_media_path(path).is_some())
        .map(MediaSource::File)
        .collect();
    if sources.is_empty() {
        let Ok(image) = clipboard.get_image() else {
            return Vec::new();
        };
        let (Ok(width), Ok(height)) = (u32::try_from(image.width), u32::try_from(image.height))
        else {
            return Vec::new();
        };
        let Some(buffer) = image::RgbaImage::from_raw(width, height, image.bytes.into_owned())
        else {
            return Vec::new();
        };
        sources.push(MediaSource::Image(buffer));
    }
    ui.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(event, egui::Event::Paste(_))
                && !paste_key(event, true)
                && !paste_key(event, false)
        });
    });
    sources
}

#[cfg(target_os = "android")]
pub fn take_media_sources(ui: &Ui) -> Vec<MediaSource> {
    if !ui.is_enabled() {
        return Vec::new();
    }
    crate::platform::android::take_clipboard_media(ui.ctx())
        .into_iter()
        .map(MediaSource::File)
        .collect()
}

#[cfg(not(target_os = "android"))]
fn paste_key(event: &egui::Event, pressed: bool) -> bool {
    matches!(
        event,
        egui::Event::Key { key, physical_key, pressed: state, modifiers, .. }
            if (*key == egui::Key::V || *physical_key == Some(egui::Key::V))
                && *state == pressed && modifiers.command && !modifiers.alt && !modifiers.shift
    )
}
