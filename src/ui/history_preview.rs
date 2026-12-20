use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Stroke, Ui, text::LayoutJob};

use crate::config::UNTITLED;
use crate::domain::model::{Block, BlockId, BlockKind, PageId, PageSnapshot};
use crate::ui::{Intent, mobile, palette::Palette, primary_button};
use crate::worker::Action;

pub struct HistoryPreviewState {
    pub page_id: PageId,
    pub entry_id: u64,
    pub description: String,
    pub timestamp: i64,
    pub snapshot: PageSnapshot,
    pub current: PageSnapshot,
    pub only_changes: bool,
    pub diff: PageDiff,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageDiff {
    pub title_changed: bool,
    pub icon_changed: bool,
    pub items: Vec<DiffItem>,
    pub modified_count: usize,
    pub restored_count: usize,
    pub removed_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiffItem {
    /// Block is identical in both snapshot and current (possibly different position only ignored if trivial).
    Unchanged { block: Block },
    /// Block exists in snapshot with changes compared to current.
    Modified {
        snapshot: Block,
        current: Block,
        content_changed: bool,
        kind_changed: bool,
        checked_changed: bool,
        moved: bool,
        inline_diff: Vec<TextSegment>,
    },
    /// Block existed in snapshot, was deleted later (will be restored).
    OnlyInSnapshot { block: Block },
    /// Block exists only in current, was added after snapshot (will be removed on restore).
    OnlyInCurrent { block: Block },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSegment {
    pub text: String,
    pub changed: bool,
}

impl HistoryPreviewState {
    pub fn new(
        page_id: PageId,
        entry_id: u64,
        description: String,
        timestamp: i64,
        snapshot: PageSnapshot,
        current: PageSnapshot,
    ) -> Self {
        let diff = compute_diff(&snapshot, &current);
        Self {
            page_id,
            entry_id,
            description,
            timestamp,
            snapshot,
            current,
            only_changes: false,
            diff,
        }
    }
}

pub fn compute_diff(snapshot: &PageSnapshot, current: &PageSnapshot) -> PageDiff {
    let title_changed = snapshot.title != current.title;
    let icon_changed = snapshot.icon != current.icon;

    let current_by_id: HashMap<BlockId, (usize, &Block)> = current
        .blocks
        .iter()
        .enumerate()
        .map(|(idx, block)| (block.id, (idx, block)))
        .collect();
    let snapshot_ids: HashSet<BlockId> = snapshot.blocks.iter().map(|block| block.id).collect();

    // Track relative order among shared blocks using positions in current.
    let shared_current_positions: Vec<usize> = snapshot
        .blocks
        .iter()
        .filter_map(|block| current_by_id.get(&block.id).map(|(idx, _)| *idx))
        .collect();
    let moved_ids = detect_moved_blocks(&snapshot.blocks, &current_by_id, &shared_current_positions);

    let mut items = Vec::new();
    let mut emitted_current: HashSet<BlockId> = HashSet::new();
    let mut modified_count = 0;
    let mut restored_count = 0;
    let mut removed_count = 0;
    let mut next_current_idx = 0usize;

    let flush_current_only = |target_idx: usize,
                              next_idx: &mut usize,
                              emitted: &mut HashSet<BlockId>,
                              items: &mut Vec<DiffItem>,
                              removed: &mut usize| {
        while *next_idx < target_idx && *next_idx < current.blocks.len() {
            let cur_block = &current.blocks[*next_idx];
            if !snapshot_ids.contains(&cur_block.id) && emitted.insert(cur_block.id) {
                items.push(DiffItem::OnlyInCurrent {
                    block: cur_block.clone(),
                });
                *removed += 1;
            }
            *next_idx += 1;
        }
    };

    for snap_block in &snapshot.blocks {
        if let Some(&(cur_idx, cur_block)) = current_by_id.get(&snap_block.id) {
            flush_current_only(
                cur_idx,
                &mut next_current_idx,
                &mut emitted_current,
                &mut items,
                &mut removed_count,
            );
            emitted_current.insert(cur_block.id);
            if cur_idx >= next_current_idx {
                next_current_idx = cur_idx + 1;
            }

            let content_changed = snap_block.content != cur_block.content;
            let kind_changed = snap_block.kind != cur_block.kind;
            let checked_changed =
                snap_block.kind == BlockKind::Todo && snap_block.checked != cur_block.checked;
            let moved = moved_ids.contains(&snap_block.id);

            if content_changed || kind_changed || checked_changed || moved {
                let inline_diff = if content_changed {
                    diff_tokens(&snap_block.content, &cur_block.content)
                } else {
                    Vec::new()
                };
                items.push(DiffItem::Modified {
                    snapshot: snap_block.clone(),
                    current: cur_block.clone(),
                    content_changed,
                    kind_changed,
                    checked_changed,
                    moved,
                    inline_diff,
                });
                modified_count += 1;
            } else {
                items.push(DiffItem::Unchanged {
                    block: snap_block.clone(),
                });
            }
        } else {
            items.push(DiffItem::OnlyInSnapshot {
                block: snap_block.clone(),
            });
            restored_count += 1;
        }
    }

    flush_current_only(
        current.blocks.len(),
        &mut next_current_idx,
        &mut emitted_current,
        &mut items,
        &mut removed_count,
    );

    PageDiff {
        title_changed,
        icon_changed,
        items,
        modified_count,
        restored_count,
        removed_count,
    }
}

fn detect_moved_blocks(
    snapshot_blocks: &[Block],
    current_by_id: &HashMap<BlockId, (usize, &Block)>,
    shared_current_positions: &[usize],
) -> HashSet<BlockId> {
    if shared_current_positions.len() <= 1 {
        return HashSet::new();
    }
    // Check if sequence is already strictly increasing (no reordering).
    if shared_current_positions.windows(2).all(|w| w[0] < w[1]) {
        return HashSet::new();
    }
    // Simple LIS length/indices so only the out-of-order blocks are flagged as moved.
    let n = shared_current_positions.len();
    let mut dp = vec![1usize; n];
    let mut prev = vec![None::<usize>; n];
    let mut best_end = 0usize;
    for i in 0..n {
        for j in 0..i {
            if shared_current_positions[j] < shared_current_positions[i] && dp[j] + 1 > dp[i] {
                dp[i] = dp[j] + 1;
                prev[i] = Some(j);
            }
        }
        if dp[i] > dp[best_end] {
            best_end = i;
        }
    }
    let mut in_lis = vec![false; n];
    let mut cur = Some(best_end);
    while let Some(idx) = cur {
        in_lis[idx] = true;
        cur = prev[idx];
    }

    let mut moved = HashSet::new();
    let mut shared_idx = 0usize;
    for block in snapshot_blocks {
        if current_by_id.contains_key(&block.id) {
            if !in_lis[shared_idx] {
                moved.insert(block.id);
            }
            shared_idx += 1;
        }
    }
    moved
}

/// Splits text into word, whitespace, and punctuation tokens so inline diff stays readable.
fn tokenize(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let kind = if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        };
        let mut end = start + ch.len_utf8();
        while let Some(&(next_idx, next_ch)) = chars.peek() {
            let next_kind = if next_ch.is_whitespace() {
                0
            } else if next_ch.is_alphanumeric() || next_ch == '_' {
                1
            } else {
                2
            };
            if next_kind == kind && kind != 2 {
                end = next_idx + next_ch.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        tokens.push(&text[start..end]);
    }
    tokens
}

/// Computes inline diff segments for `snapshot_text`, marking tokens that differ from `current_text`.
pub fn diff_tokens(snapshot_text: &str, current_text: &str) -> Vec<TextSegment> {
    if snapshot_text == current_text {
        return vec![TextSegment {
            text: snapshot_text.to_owned(),
            changed: false,
        }];
    }
    let old_tokens = tokenize(snapshot_text);
    let new_tokens = tokenize(current_text);
    if old_tokens.is_empty() {
        return Vec::new();
    }
    if new_tokens.is_empty() {
        return vec![TextSegment {
            text: snapshot_text.to_owned(),
            changed: true,
        }];
    }

    let mut prefix = 0usize;
    while prefix < old_tokens.len()
        && prefix < new_tokens.len()
        && old_tokens[prefix] == new_tokens[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < old_tokens.len()
        && suffix + prefix < new_tokens.len()
        && old_tokens[old_tokens.len() - 1 - suffix] == new_tokens[new_tokens.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut flags = vec![false; old_tokens.len()];
    let old_mid = &old_tokens[prefix..old_tokens.len() - suffix];
    let new_mid = &new_tokens[prefix..new_tokens.len() - suffix];

    if !old_mid.is_empty() {
        if new_mid.is_empty() || old_mid.len().saturating_mul(new_mid.len()) > 16_384 {
            for flag in &mut flags[prefix..old_tokens.len() - suffix] {
                *flag = true;
            }
        } else {
            let m = old_mid.len();
            let n = new_mid.len();
            let cols = n + 1;
            let mut dp = vec![0u32; (m + 1) * cols];
            for i in (0..m).rev() {
                for j in (0..n).rev() {
                    dp[i * cols + j] = if old_mid[i] == new_mid[j] {
                        dp[(i + 1) * cols + j + 1] + 1
                    } else {
                        dp[(i + 1) * cols + j].max(dp[i * cols + j + 1])
                    };
                }
            }
            let mut i = 0usize;
            let mut j = 0usize;
            while i < m && j < n {
                if old_mid[i] == new_mid[j] {
                    i += 1;
                    j += 1;
                } else if dp[(i + 1) * cols + j] >= dp[i * cols + j + 1] {
                    flags[prefix + i] = true;
                    i += 1;
                } else {
                    j += 1;
                }
            }
            while i < m {
                flags[prefix + i] = true;
                i += 1;
            }
        }
    }

    // Merge consecutive segments with the same `changed` flag.
    let mut segments: Vec<TextSegment> = Vec::new();
    for (token, changed) in old_tokens.into_iter().zip(flags) {
        if let Some(last) = segments.last_mut()
            && last.changed == changed
        {
            last.text.push_str(token);
        } else {
            segments.push(TextSegment {
                text: token.to_owned(),
                changed,
            });
        }
    }
    segments
}

struct HighlightColors {
    modified_bg: Color32,
    modified_bar: Color32,
    modified_token_bg: Color32,
    restored_bg: Color32,
    restored_bar: Color32,
    removed_bg: Color32,
    removed_bar: Color32,
}

impl HighlightColors {
    fn for_palette(palette: Palette) -> Self {
        if palette.is_dark() {
            Self {
                modified_bg: Color32::from_rgba_unmultiplied(245, 190, 65, 28),
                modified_bar: Color32::from_rgb(240, 186, 68),
                modified_token_bg: Color32::from_rgba_unmultiplied(245, 190, 65, 85),
                restored_bg: Color32::from_rgba_unmultiplied(80, 195, 120, 28),
                restored_bar: Color32::from_rgb(92, 204, 130),
                removed_bg: Color32::from_rgba_unmultiplied(232, 110, 100, 24),
                removed_bar: Color32::from_rgb(232, 120, 110),
            }
        } else {
            Self {
                modified_bg: Color32::from_rgba_unmultiplied(255, 208, 70, 52),
                modified_bar: Color32::from_rgb(209, 146, 18),
                modified_token_bg: Color32::from_rgba_unmultiplied(255, 200, 55, 130),
                restored_bg: Color32::from_rgba_unmultiplied(64, 175, 100, 36),
                restored_bar: Color32::from_rgb(46, 145, 80),
                removed_bg: Color32::from_rgba_unmultiplied(210, 75, 65, 26),
                removed_bar: Color32::from_rgb(185, 65, 55),
            }
        }
    }
}

fn kind_label(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Text => "Metin",
        BlockKind::Heading1 => "Başlık 1",
        BlockKind::Heading2 => "Başlık 2",
        BlockKind::Heading3 => "Başlık 3",
        BlockKind::Bullet => "Madde işareti",
        BlockKind::Numbered => "Numaralı liste",
        BlockKind::Todo => "Yapılacak",
        BlockKind::Quote => "Alıntı",
        BlockKind::Callout => "Vurgu kutusu",
        BlockKind::Code => "Kod",
        BlockKind::Divider => "Ayırıcı",
        BlockKind::Database => "Veritabanı",
        BlockKind::Image => "Görsel",
        BlockKind::Video => "Video",
        BlockKind::PageLink => "Sayfa bağlantısı",
    }
}

fn block_font(kind: BlockKind) -> FontId {
    match kind {
        BlockKind::Heading1 => FontId::proportional(22.0),
        BlockKind::Heading2 => FontId::proportional(18.0),
        BlockKind::Heading3 => FontId::proportional(15.5),
        BlockKind::Code => FontId::new(13.0, FontFamily::Monospace),
        _ => FontId::proportional(14.0),
    }
}

fn format_timestamp(timestamp: i64) -> String {
    use chrono::{Datelike, Timelike};
    let Some(date_time) =
        chrono::DateTime::from_timestamp(timestamp, 0).map(|utc| utc.with_timezone(&chrono::Local))
    else {
        return "—".to_owned();
    };
    format!(
        "{:02}.{:02}.{} {:02}:{:02}",
        date_time.day(),
        date_time.month(),
        date_time.year(),
        date_time.hour(),
        date_time.minute()
    )
}

pub fn show(
    state: &mut HistoryPreviewState,
    context: &egui::Context,
    palette: Palette,
) -> (bool, Vec<Intent>) {
    let mut keep_open = true;
    let mut intents = Vec::new();
    let colors = HighlightColors::for_palette(palette);
    let screen = context.screen_rect();
    let is_mobile = mobile::is_mobile(context);
    let width = if is_mobile {
        (screen.width() - 16.0).max(200.0)
    } else {
        (screen.width() * 0.68).clamp(520.0, 860.0)
    };
    let height = if is_mobile {
        (screen.height() - 24.0).max(240.0)
    } else {
        (screen.height() * 0.80).clamp(380.0, 760.0)
    };

    let frame = egui::Frame::window(&context.style())
        .fill(palette.background)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(16));

    let modal = egui::Modal::new(egui::Id::new("noteon-history-preview"))
        .backdrop_color(Color32::from_black_alpha(150))
        .frame(frame)
        .show(context, |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.set_max_height(height);

            // Header
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Değişiklik Önizleme")
                            .font(FontId::proportional(17.0))
                            .strong()
                            .color(palette.text),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}  ·  {}",
                            state.description,
                            format_timestamp(state.timestamp)
                        ))
                        .font(FontId::proportional(12.0))
                        .color(palette.muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("✕")
                                    .font(FontId::proportional(14.0))
                                    .color(palette.muted),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Kapat (Esc)")
                        .clicked()
                    {
                        keep_open = false;
                    }
                });
            });

            ui.add_space(8.0);

            // Summary badges & filter toggle
            ui.horizontal_wrapped(|ui| {
                if state.diff.title_changed || state.diff.icon_changed {
                    badge(ui, "Başlık değişti", colors.modified_bar, colors.modified_bg);
                }
                if state.diff.modified_count > 0 {
                    badge(
                        ui,
                        &format!("{} düzenlenen", state.diff.modified_count),
                        colors.modified_bar,
                        colors.modified_bg,
                    );
                }
                if state.diff.restored_count > 0 {
                    badge(
                        ui,
                        &format!("{} silinmiş (geri gelecek)", state.diff.restored_count),
                        colors.restored_bar,
                        colors.restored_bg,
                    );
                }
                if state.diff.removed_count > 0 {
                    badge(
                        ui,
                        &format!("{} sonradan eklenen", state.diff.removed_count),
                        colors.removed_bar,
                        colors.removed_bg,
                    );
                }
                if !state.diff.title_changed
                    && !state.diff.icon_changed
                    && state.diff.modified_count == 0
                    && state.diff.restored_count == 0
                    && state.diff.removed_count == 0
                {
                    badge(ui, "Fark yok", palette.muted, palette.accent_soft);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .selectable_label(state.only_changes, "Sadece değişenler")
                        .clicked()
                    {
                        state.only_changes = true;
                    }
                    if ui.selectable_label(!state.only_changes, "Tümü").clicked() {
                        state.only_changes = false;
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            // Scrollable document preview
            let body_height = (height - 150.0).max(160.0);
            egui::ScrollArea::vertical()
                .id_salt(("history-preview-scroll", state.page_id, state.entry_id))
                .max_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    show_title_preview(ui, state, palette, &colors);
                    ui.add_space(8.0);

                    let mut visible_any = state.diff.title_changed || state.diff.icon_changed;
                    let mut numbered_index = 0usize;
                    for item in &state.diff.items {
                        if let DiffItem::Unchanged { block } = item {
                            if block.kind == BlockKind::Numbered {
                                numbered_index += 1;
                            } else {
                                numbered_index = 0;
                            }
                            if state.only_changes {
                                continue;
                            }
                            visible_any = true;
                            show_unchanged_block(ui, block, numbered_index, palette);
                        } else {
                            let kind = match item {
                                DiffItem::Modified { snapshot, .. } => snapshot.kind,
                                DiffItem::OnlyInSnapshot { block } => block.kind,
                                DiffItem::OnlyInCurrent { block } => block.kind,
                                DiffItem::Unchanged { .. } => unreachable!(),
                            };
                            if kind == BlockKind::Numbered {
                                numbered_index += 1;
                            } else {
                                numbered_index = 0;
                            }
                            visible_any = true;
                            show_changed_item(ui, item, numbered_index, palette, &colors);
                        }
                        ui.add_space(4.0);
                    }

                    if !visible_any {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(
                                    "Bu sürüm ile güncel sayfa arasında içerik farkı bulunmuyor.",
                                )
                                .color(palette.muted),
                            );
                        });
                    }
                });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // Footer
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Sarı: düzenlenen  ·  Yeşil: geri gelecek  ·  Kırmızı: silinecek")
                        .font(FontId::proportional(11.0))
                        .color(palette.muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(primary_button("Bu sürümü geri yükle", palette))
                        .clicked()
                    {
                        intents.push(Intent::Action(Action::RestorePageHistory {
                            page: state.page_id,
                            entry_id: state.entry_id,
                        }));
                        keep_open = false;
                    }
                    if ui.button("Kapat").clicked() {
                        keep_open = false;
                    }
                });
            });
        });

    if modal.should_close() {
        keep_open = false;
    }

    (keep_open, intents)
}

fn badge(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.linear_multiply(0.45)))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::proportional(11.0))
                    .strong()
                    .color(fg),
            );
        });
}

fn show_title_preview(
    ui: &mut Ui,
    state: &HistoryPreviewState,
    palette: Palette,
    colors: &HighlightColors,
) {
    let snap_title = if state.snapshot.title.trim().is_empty() {
        UNTITLED
    } else {
        state.snapshot.title.as_str()
    };
    let cur_title = if state.current.title.trim().is_empty() {
        UNTITLED
    } else {
        state.current.title.as_str()
    };

    if state.diff.title_changed || state.diff.icon_changed {
        let mut inner = |ui: &mut Ui| {
            ui.horizontal_wrapped(|ui| {
                if !state.snapshot.icon.is_empty() {
                    ui.label(
                        RichText::new(crate::ui::page_icon_text(&state.snapshot.icon))
                            .font(FontId::proportional(24.0)),
                    );
                }
                if state.diff.title_changed {
                    let segments = diff_tokens(snap_title, cur_title);
                    paint_inline_diff(
                        ui,
                        &segments,
                        FontId::proportional(24.0),
                        palette.text,
                        colors.modified_token_bg,
                        false,
                    );
                } else {
                    ui.label(
                        RichText::new(snap_title)
                            .font(FontId::proportional(24.0))
                            .strong()
                            .color(palette.text),
                    );
                }
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                badge(
                    ui,
                    if state.diff.title_changed && state.diff.icon_changed {
                        "Başlık ve simge değişti"
                    } else if state.diff.title_changed {
                        "Başlık değişti"
                    } else {
                        "Simge değişti"
                    },
                    colors.modified_bar,
                    colors.modified_bg,
                );
                if state.diff.title_changed {
                    ui.label(
                        RichText::new(format!("Şimdiki: {cur_title}"))
                            .font(FontId::proportional(11.5))
                            .color(palette.muted),
                    );
                }
            });
        };
        highlighted_box(ui, colors.modified_bg, colors.modified_bar, &mut inner);
    } else if !state.only_changes {
        ui.horizontal_wrapped(|ui| {
            if !state.snapshot.icon.is_empty() {
                ui.label(
                    RichText::new(crate::ui::page_icon_text(&state.snapshot.icon))
                        .font(FontId::proportional(24.0)),
                );
            }
            ui.label(
                RichText::new(snap_title)
                    .font(FontId::proportional(24.0))
                    .strong()
                    .color(palette.text),
            );
        });
    }
}

fn show_unchanged_block(ui: &mut Ui, block: &Block, numbered_index: usize, palette: Palette) {
    ui.horizontal_top(|ui| {
        ui.add_space(10.0);
        paint_block_prefix(ui, block, numbered_index, palette.muted);
        paint_block_content_plain(ui, block, palette.text.linear_multiply(0.85), palette.muted, false);
    });
}

fn show_changed_item(
    ui: &mut Ui,
    item: &DiffItem,
    numbered_index: usize,
    palette: Palette,
    colors: &HighlightColors,
) {
    match item {
        DiffItem::Modified {
            snapshot,
            current,
            content_changed,
            kind_changed,
            checked_changed,
            moved,
            inline_diff,
        } => {
            let mut inner = |ui: &mut Ui| {
                ui.horizontal_top(|ui| {
                    paint_block_prefix(ui, snapshot, numbered_index, colors.modified_bar);
                    if snapshot.kind == BlockKind::Divider {
                        ui.label(RichText::new("────────").color(palette.muted));
                    } else if *content_changed && !inline_diff.is_empty() {
                        paint_inline_diff(
                            ui,
                            inline_diff,
                            block_font(snapshot.kind),
                            palette.text,
                            colors.modified_token_bg,
                            false,
                        );
                    } else {
                        paint_block_content_plain(
                            ui,
                            snapshot,
                            palette.text,
                            palette.muted,
                            false,
                        );
                    }
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    badge(ui, "Düzenlendi", colors.modified_bar, colors.modified_bg);
                    if *kind_changed {
                        ui.label(
                            RichText::new(format!(
                                "Tür: {} ← {}",
                                kind_label(snapshot.kind),
                                kind_label(current.kind)
                            ))
                            .font(FontId::proportional(11.0))
                            .color(palette.muted),
                        );
                    }
                    if *checked_changed {
                        let old_state = if snapshot.checked { "☑" } else { "☐" };
                        let new_state = if current.checked { "☑" } else { "☐" };
                        ui.label(
                            RichText::new(format!("Görev: {old_state} ← {new_state}"))
                                .font(FontId::proportional(11.0))
                                .color(palette.muted),
                        );
                    }
                    if *moved {
                        ui.label(
                            RichText::new("Sıra değişti")
                                .font(FontId::proportional(11.0))
                                .color(palette.muted),
                        );
                    }
                });
                if *content_changed && !current.content.trim().is_empty() {
                    ui.label(
                        RichText::new(format!("Şimdiki: {}", truncate_single_line(&current.content, 160)))
                            .font(FontId::proportional(11.0))
                            .color(palette.muted),
                    );
                }
            };
            highlighted_box(ui, colors.modified_bg, colors.modified_bar, &mut inner);
        }
        DiffItem::OnlyInSnapshot { block } => {
            let mut inner = |ui: &mut Ui| {
                ui.horizontal_top(|ui| {
                    paint_block_prefix(ui, block, numbered_index, colors.restored_bar);
                    paint_block_content_plain(ui, block, palette.text, palette.muted, false);
                });
                ui.add_space(2.0);
                badge(
                    ui,
                    "Silinmişti · geri gelecek",
                    colors.restored_bar,
                    colors.restored_bg,
                );
            };
            highlighted_box(ui, colors.restored_bg, colors.restored_bar, &mut inner);
        }
        DiffItem::OnlyInCurrent { block } => {
            let mut inner = |ui: &mut Ui| {
                ui.horizontal_top(|ui| {
                    paint_block_prefix(ui, block, numbered_index, colors.removed_bar);
                    paint_block_content_plain(
                        ui,
                        block,
                        palette.muted,
                        palette.muted,
                        true,
                    );
                });
                ui.add_space(2.0);
                badge(
                    ui,
                    "Sonradan eklendi · silinecek",
                    colors.removed_bar,
                    colors.removed_bg,
                );
            };
            highlighted_box(ui, colors.removed_bg, colors.removed_bar, &mut inner);
        }
        DiffItem::Unchanged { .. } => {}
    }
}

fn highlighted_box(
    ui: &mut Ui,
    fill: Color32,
    bar: Color32,
    content: &mut dyn FnMut(&mut Ui),
) {
    let response = egui::Frame::new()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(egui::Margin {
            left: 12,
            right: 10,
            top: 6,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
    let rect = response.response.rect;
    let bar_rect = egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + 3.5, rect.bottom()));
    ui.painter().rect_filled(bar_rect, 2.0, bar);
}

fn paint_block_prefix(ui: &mut Ui, block: &Block, numbered_index: usize, color: Color32) {
    match block.kind {
        BlockKind::Bullet => {
            ui.label(RichText::new("•").font(FontId::proportional(14.0)).color(color));
        }
        BlockKind::Numbered => {
            ui.label(
                RichText::new(format!("{numbered_index}."))
                    .font(FontId::proportional(13.0))
                    .color(color),
            );
        }
        BlockKind::Todo => {
            ui.label(
                RichText::new(if block.checked { "☑" } else { "☐" })
                    .font(FontId::proportional(14.0))
                    .color(color),
            );
        }
        BlockKind::Quote => {
            ui.label(RichText::new("│").font(FontId::proportional(14.0)).color(color));
        }
        BlockKind::Callout => {
            ui.label(RichText::new("💡").font(FontId::proportional(13.0)));
        }
        _ => {}
    }
}

fn paint_block_content_plain(
    ui: &mut Ui,
    block: &Block,
    text_color: Color32,
    muted: Color32,
    strikethrough: bool,
) {
    let text = if block.kind == BlockKind::Divider {
        "────────────────────────".to_owned()
    } else if block.kind == BlockKind::Image {
        format!("[Görsel: {}]", block.content)
    } else if block.kind == BlockKind::Video {
        format!("[Video: {}]", block.content)
    } else if block.kind == BlockKind::Database {
        "[Veritabanı]".to_owned()
    } else if block.content.is_empty() {
        "(Boş satır)".to_owned()
    } else {
        block.content.clone()
    };
    let color = if block.content.is_empty() && block.kind != BlockKind::Divider {
        muted
    } else {
        text_color
    };
    let mut rich = RichText::new(text).font(block_font(block.kind)).color(color);
    if strikethrough {
        rich = rich.strikethrough();
    }
    if matches!(
        block.kind,
        BlockKind::Heading1 | BlockKind::Heading2 | BlockKind::Heading3
    ) {
        rich = rich.strong();
    }
    ui.add(egui::Label::new(rich).wrap());
}

fn paint_inline_diff(
    ui: &mut Ui,
    segments: &[TextSegment],
    font_id: FontId,
    text_color: Color32,
    highlight_bg: Color32,
    strikethrough: bool,
) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(60.0);
    for segment in segments {
        let mut format = egui::TextFormat {
            font_id: font_id.clone(),
            color: text_color,
            ..Default::default()
        };
        if segment.changed {
            format.background = highlight_bg;
        }
        if strikethrough {
            format.strikethrough = Stroke::new(1.0_f32, text_color);
        }
        job.append(&segment.text, 0.0, format);
    }
    ui.add(egui::Label::new(job).wrap());
}

fn truncate_single_line(text: &str, max_chars: usize) -> String {
    let single = text.replace(['\r', '\n'], " ");
    if single.chars().count() <= max_chars {
        single
    } else {
        let mut out: String = single.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: BlockId, position: usize, kind: BlockKind, content: &str) -> Block {
        Block {
            id,
            page_id: 1,
            position,
            kind,
            content: content.to_owned(),
            text_styles: Vec::new(),
            checked: false,
            column_group: None,
            column_index: 0,
            media_width: 0.0,
        }
    }

    fn snapshot(title: &str, blocks: Vec<Block>) -> PageSnapshot {
        PageSnapshot {
            page_id: 1,
            title: title.to_owned(),
            icon: String::new(),
            blocks,
        }
    }

    #[test]
    fn diff_tokens_highlights_only_changed_words() {
        let segments = diff_tokens("Merhaba eski dünya", "Merhaba yeni dünya");
        assert!(segments.iter().any(|s| s.changed && s.text == "eski"));
        assert!(segments.iter().any(|s| !s.changed && s.text.contains("Merhaba")));
        assert!(segments.iter().any(|s| !s.changed && s.text.contains("dünya")));
    }

    #[test]
    fn compute_diff_detects_modified_restored_removed_and_title() {
        let old = snapshot(
            "Eski Başlık",
            vec![
                block(1, 0, BlockKind::Text, "Aynı satır"),
                block(2, 1, BlockKind::Text, "Eski metin burada"),
                block(3, 2, BlockKind::Todo, "Silinen görev"),
            ],
        );
        let cur = snapshot(
            "Yeni Başlık",
            vec![
                block(1, 0, BlockKind::Text, "Aynı satır"),
                block(2, 1, BlockKind::Text, "Yeni metin burada"),
                block(4, 2, BlockKind::Text, "Sonradan eklenen"),
            ],
        );

        let diff = compute_diff(&old, &cur);
        assert!(diff.title_changed);
        assert_eq!(diff.modified_count, 1);
        assert_eq!(diff.restored_count, 1);
        assert_eq!(diff.removed_count, 1);
        assert!(matches!(diff.items[0], DiffItem::Unchanged { .. }));
        assert!(matches!(diff.items[1], DiffItem::Modified { .. }));
        assert!(matches!(diff.items[2], DiffItem::OnlyInSnapshot { .. }));
        assert!(matches!(diff.items[3], DiffItem::OnlyInCurrent { .. }));
    }

    #[test]
    fn compute_diff_detects_reordered_blocks() {
        let old = snapshot(
            "Not",
            vec![
                block(1, 0, BlockKind::Text, "Birinci"),
                block(2, 1, BlockKind::Text, "İkinci"),
                block(3, 2, BlockKind::Text, "Üçüncü"),
            ],
        );
        let cur = snapshot(
            "Not",
            vec![
                block(3, 0, BlockKind::Text, "Üçüncü"),
                block(1, 1, BlockKind::Text, "Birinci"),
                block(2, 2, BlockKind::Text, "İkinci"),
            ],
        );

        let diff = compute_diff(&old, &cur);
        assert_eq!(diff.modified_count, 1);
        assert!(diff.items.iter().any(|item| matches!(
            item,
            DiffItem::Modified { snapshot, moved: true, .. } if snapshot.id == 3
        )));
    }
}
