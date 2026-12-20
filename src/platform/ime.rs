#![cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]

use std::collections::VecDeque;

use eframe::egui;

pub const EDITOR_FLAG_MULTILINE: i32 = 1 << 0;
pub const EDITOR_FLAG_AUTO_CORRECT: i32 = 1 << 1;
pub const EDITOR_FLAG_CAP_SENTENCES: i32 = 1 << 2;
pub const EDITOR_FLAG_PASSWORD: i32 = 1 << 3;
pub const DEFAULT_EDITOR_FLAGS: i32 =
    EDITOR_FLAG_MULTILINE | EDITOR_FLAG_AUTO_CORRECT | EDITOR_FLAG_CAP_SENTENCES;

const FOCUSED_TEXT_REPORT_KEY: &str = "noteon-ime-focused-text-report";
const MAX_SAME_FRAME_ARROW_STEPS: usize = 64;

#[derive(Clone, Debug, Default)]
struct FocusedTextReport {
    widget_id: u64,
    text: String,
    flags: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextDiff {
    pub start_char: usize,
    pub old_end_char: usize,
    pub replacement: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeSyncUpdate {
    pub widget_id: u64,
    pub revision: i64,
    pub text: String,
    pub sel_start_utf16: usize,
    pub sel_end_utf16: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaSyncCommand {
    pub widget_id: u64,
    pub acked_revision: i64,
    pub text: String,
    pub sel_start_utf16: usize,
    pub sel_end_utf16: usize,
    pub flags: i32,
}

#[derive(Clone, Debug)]
pub enum ImeOp {
    Sync(ImeSyncUpdate),
    Event(egui::Event),
}

#[derive(Debug)]
pub struct ImeBridgeState {
    active_widget: u64,
    last_applied_revision: i64,
    synced_text: String,
    synced_sel_chars: (usize, usize),
    synced_flags: i32,
    pending_ops: VecDeque<ImeOp>,
    pending_selection: Option<(u64, usize, usize)>,
}

impl Default for ImeBridgeState {
    fn default() -> Self {
        Self {
            active_widget: 0,
            last_applied_revision: 0,
            synced_text: String::new(),
            synced_sel_chars: (0, 0),
            synced_flags: DEFAULT_EDITOR_FLAGS,
            pending_ops: VecDeque::new(),
            pending_selection: None,
        }
    }
}

/// Convert a UTF-16 code-unit offset into a Unicode scalar (`char`) index,
/// stopping before any surrogate pair split.
pub fn utf16_to_char_index(text: &str, utf16_offset: usize) -> usize {
    let mut utf16_count = 0usize;
    let mut char_count = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if utf16_count + len > utf16_offset {
            break;
        }
        utf16_count += len;
        char_count += 1;
    }
    char_count
}

/// Convert a Unicode scalar (`char`) index into a UTF-16 code-unit offset.
pub fn char_to_utf16_index(text: &str, char_index: usize) -> usize {
    text.chars().take(char_index).map(char::len_utf16).sum()
}

/// Compute the minimal single-span character diff between `old` and `new`.
pub fn compute_text_diff(old: &str, new: &str) -> TextDiff {
    let old_chars: Vec<char> = old.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();
    let common_prefix = old_chars
        .iter()
        .zip(new_chars.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix = (old_chars.len() - common_prefix).min(new_chars.len() - common_prefix);
    let common_suffix = old_chars[common_prefix..]
        .iter()
        .rev()
        .zip(new_chars[common_prefix..].iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let old_end_char = old_chars.len() - common_suffix;
    let new_end_char = new_chars.len() - common_suffix;
    let replacement: String = new_chars[common_prefix..new_end_char].iter().collect();
    TextDiff {
        start_char: common_prefix,
        old_end_char,
        replacement,
    }
}

/// Report the live text content and IME flags of the currently focused `TextEdit`.
pub fn report_focused_text(ctx: &egui::Context, id: egui::Id, text: &str, flags: i32) {
    if ctx.memory(|m| m.has_focus(id)) {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(FOCUSED_TEXT_REPORT_KEY),
                FocusedTextReport {
                    widget_id: id.value(),
                    text: text.to_owned(),
                    flags,
                },
            );
        });
    }
}

fn take_focused_text_report(ctx: &egui::Context) -> Option<FocusedTextReport> {
    ctx.data_mut(|data| {
        data.remove_temp::<FocusedTextReport>(egui::Id::new(FOCUSED_TEXT_REPORT_KEY))
    })
}

fn push_key_press_release(events: &mut Vec<egui::Event>, key: egui::Key) {
    for pressed in [true, false] {
        events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
}

fn apply_selection_to_state(
    ctx: &egui::Context,
    focused_id: egui::Id,
    state: &mut egui::text_edit::TextEditState,
    text_char_len: usize,
    sel_start: usize,
    sel_end: usize,
    input: &mut egui::RawInput,
) {
    let sel_start = sel_start.min(text_char_len);
    let sel_end = sel_end.min(text_char_len);
    if sel_start == sel_end {
        if sel_start > 0 {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(sel_start - 1),
                    egui::text::CCursor::new(sel_start),
                )));
            state.clone().store(ctx, focused_id);
            push_key_press_release(&mut input.events, egui::Key::ArrowRight);
        } else if text_char_len > 0 {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(1),
                )));
            state.clone().store(ctx, focused_id);
            push_key_press_release(&mut input.events, egui::Key::ArrowLeft);
        } else {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(0),
                )));
            state.clone().store(ctx, focused_id);
        }
    } else {
        state.cursor.set_char_range(Some(egui::text::CCursorRange {
            secondary: egui::text::CCursor::new(sel_start),
            primary: egui::text::CCursor::new(sel_end),
        }));
        state.clone().store(ctx, focused_id);
    }
}

impl ImeBridgeState {
    /// Queue a full-buffer sync update from Android, coalescing consecutive syncs
    /// for the same widget.
    pub fn push_sync(&mut self, update: ImeSyncUpdate) {
        if let Some(ImeOp::Sync(prev)) = self.pending_ops.back_mut()
            && prev.widget_id == update.widget_id
        {
            *prev = update;
            return;
        }
        self.pending_ops.push_back(ImeOp::Sync(update));
    }

    /// Queue a discrete egui input event from Android.
    pub fn push_event(&mut self, event: egui::Event) {
        self.pending_ops.push_back(ImeOp::Event(event));
    }

    /// Drain queued Android IME operations into `egui::RawInput` before a frame runs.
    pub fn apply_to_raw_input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(focused_id) = ctx.memory(|m| m.focused()) else {
            self.pending_selection = None;
            while let Some(op) = self.pending_ops.pop_front() {
                if let ImeOp::Event(
                    event @ egui::Event::Key {
                        key: egui::Key::Escape,
                        ..
                    },
                ) = op
                {
                    input.events.push(event);
                }
            }
            return;
        };

        let focused_u64 = focused_id.value();
        if let Some((target, sel_start, sel_end)) = self.pending_selection.take()
            && target == focused_u64
        {
            let mut state =
                egui::text_edit::TextEditState::load(ctx, focused_id).unwrap_or_default();
            apply_selection_to_state(
                ctx,
                focused_id,
                &mut state,
                self.synced_text.chars().count(),
                sel_start,
                sel_end,
                input,
            );
        }

        let mut applied_sync = false;
        while let Some(op) = self.pending_ops.pop_front() {
            match op {
                ImeOp::Sync(update) => {
                    if update.widget_id != focused_u64
                        || update.revision < self.last_applied_revision
                    {
                        continue;
                    }
                    if applied_sync {
                        self.pending_ops.push_front(ImeOp::Sync(update));
                        ctx.request_repaint();
                        break;
                    }

                    let sel_start = utf16_to_char_index(&update.text, update.sel_start_utf16);
                    let sel_end = utf16_to_char_index(&update.text, update.sel_end_utf16);
                    let diff = compute_text_diff(&self.synced_text, &update.text);
                    let mut state =
                        egui::text_edit::TextEditState::load(ctx, focused_id).unwrap_or_default();

                    if diff.start_char < diff.old_end_char || !diff.replacement.is_empty() {
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(diff.start_char),
                                egui::text::CCursor::new(diff.old_end_char),
                            )));
                        state.store(ctx, focused_id);

                        if !diff.replacement.is_empty() {
                            if diff.replacement == "\n" || diff.replacement == "\r" {
                                push_key_press_release(&mut input.events, egui::Key::Enter);
                            } else {
                                input
                                    .events
                                    .push(egui::Event::Text(diff.replacement.clone()));
                            }
                        } else {
                            push_key_press_release(&mut input.events, egui::Key::Backspace);
                        }

                        let after_pos = diff.start_char + diff.replacement.chars().count();
                        if (sel_start, sel_end) != (after_pos, after_pos) {
                            if sel_start == sel_end {
                                let delta = sel_start.abs_diff(after_pos);
                                if delta <= MAX_SAME_FRAME_ARROW_STEPS {
                                    let key = if sel_start > after_pos {
                                        egui::Key::ArrowRight
                                    } else {
                                        egui::Key::ArrowLeft
                                    };
                                    for _ in 0..delta {
                                        push_key_press_release(&mut input.events, key);
                                    }
                                } else {
                                    self.pending_selection =
                                        Some((focused_u64, sel_start, sel_end));
                                    ctx.request_repaint();
                                }
                            } else {
                                self.pending_selection = Some((focused_u64, sel_start, sel_end));
                                ctx.request_repaint();
                            }
                        }
                    } else {
                        apply_selection_to_state(
                            ctx,
                            focused_id,
                            &mut state,
                            update.text.chars().count(),
                            sel_start,
                            sel_end,
                            input,
                        );
                    }

                    self.last_applied_revision = update.revision;
                    self.synced_text = update.text;
                    self.synced_sel_chars = (sel_start, sel_end);
                    applied_sync = true;
                }
                ImeOp::Event(event) => {
                    let is_enter_release = matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            pressed: false,
                            ..
                        }
                    );
                    input.events.push(event);
                    if is_enter_release && !self.pending_ops.is_empty() {
                        ctx.request_repaint();
                        break;
                    }
                }
            }
        }
    }

    /// Reconcile the focused widget's post-frame state with what Android knows,
    /// returning a sync command only if Android needs an update.
    pub fn reconcile_after_frame(&mut self, ctx: &egui::Context) -> Option<JavaSyncCommand> {
        let report = take_focused_text_report(ctx);
        let allow = ctx.output(|out| out.ime.is_some());
        let focused_id = ctx.memory(|m| m.focused());

        if !allow || focused_id.is_none() {
            self.active_widget = 0;
            self.last_applied_revision = 0;
            self.synced_text.clear();
            self.synced_sel_chars = (0, 0);
            self.synced_flags = DEFAULT_EDITOR_FLAGS;
            self.pending_selection = None;
            return None;
        }

        let focused_id = focused_id.unwrap();
        let widget_id = focused_id.value();

        let (actual_text, flags) = if let Some(report) = report
            && report.widget_id == widget_id
        {
            (report.text, report.flags)
        } else if let Some(text) = ctx.output(|out| {
            out.events.iter().rev().find_map(|event| {
                let info = event.widget_info();
                if info.typ == egui::WidgetType::TextEdit {
                    info.current_text_value.clone()
                } else {
                    None
                }
            })
        }) {
            let flags = if widget_id == self.active_widget {
                self.synced_flags
            } else {
                DEFAULT_EDITOR_FLAGS
            };
            (text, flags)
        } else if widget_id == self.active_widget {
            (self.synced_text.clone(), self.synced_flags)
        } else {
            (String::new(), DEFAULT_EDITOR_FLAGS)
        };

        let char_len = actual_text.chars().count();
        let (sel_start_chars, sel_end_chars) =
            egui::text_edit::TextEditState::load(ctx, focused_id)
                .and_then(|state| state.cursor.char_range())
                .map_or((char_len, char_len), |range| {
                    (
                        range.secondary.index.min(char_len),
                        range.primary.index.min(char_len),
                    )
                });

        let widget_changed = widget_id != self.active_widget;
        let state_changed = actual_text != self.synced_text
            || (sel_start_chars, sel_end_chars) != self.synced_sel_chars
            || flags != self.synced_flags;

        if !widget_changed && !state_changed {
            return None;
        }

        if widget_changed {
            self.active_widget = widget_id;
            self.last_applied_revision = 0;
        }
        self.synced_text = actual_text;
        self.synced_sel_chars = (sel_start_chars, sel_end_chars);
        self.synced_flags = flags;

        Some(JavaSyncCommand {
            widget_id,
            acked_revision: self.last_applied_revision,
            text: self.synced_text.clone(),
            sel_start_utf16: char_to_utf16_index(&self.synced_text, sel_start_chars),
            sel_end_utf16: char_to_utf16_index(&self.synced_text, sel_end_chars),
            flags,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Event, Id, Key, Modifiers, Pos2, Rect, vec2};

    fn run_text_frame(
        ctx: &egui::Context,
        bridge: &mut ImeBridgeState,
        field_id: Id,
        text: &mut String,
        flags: i32,
        extra_events: Vec<Event>,
    ) -> Option<JavaSyncCommand> {
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
            focused: true,
            events: extra_events,
            ..Default::default()
        };
        bridge.apply_to_raw_input(ctx, &mut raw);
        let mut cmd = None;
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(egui::TextEdit::multiline(text).id(field_id));
                report_focused_text(ctx, field_id, text, flags);
            });
            cmd = bridge.reconcile_after_frame(ctx);
        });
        cmd
    }

    #[test]
    fn utf16_and_char_indices_roundtrip_with_turkish_and_emoji() {
        let text = "a🚀çğİöşü🐦b";
        let chars: Vec<char> = text.chars().collect();
        for char_idx in 0..=chars.len() {
            let utf16_idx = char_to_utf16_index(text, char_idx);
            assert_eq!(utf16_to_char_index(text, utf16_idx), char_idx);
        }
        // Offset inside the first surrogate pair (🚀 starts at UTF-16 index 1, len 2)
        // must not advance past the emoji.
        assert_eq!(utf16_to_char_index(text, 2), 1);
        assert_eq!(utf16_to_char_index(text, 3), 2);
    }

    #[test]
    fn compute_text_diff_handles_autocorrect_and_mid_word_edits() {
        assert_eq!(
            compute_text_diff("merhba", "merhaba "),
            TextDiff {
                start_char: 4,
                old_end_char: 6,
                replacement: "aba ".to_owned(),
            }
        );
        assert_eq!(
            compute_text_diff("selam dunya nasılsın", "selam dünya nasılsın"),
            TextDiff {
                start_char: 7,
                old_end_char: 8,
                replacement: "ü".to_owned(),
            }
        );
        assert_eq!(
            compute_text_diff("abc", "ac"),
            TextDiff {
                start_char: 1,
                old_end_char: 2,
                replacement: String::new(),
            }
        );
        assert_eq!(
            compute_text_diff("same", "same"),
            TextDiff {
                start_char: 4,
                old_end_char: 4,
                replacement: String::new(),
            }
        );
    }

    #[test]
    fn autocorrect_on_space_replaces_word_and_keeps_clean_sync() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let widget_id = field_id.value();
        let mut text = "merhba".to_owned();

        ctx.memory_mut(|m| m.request_focus(field_id));
        let cmd = run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );
        let cmd = cmd.expect("initial focus should sync to Java");
        assert_eq!(cmd.widget_id, widget_id);
        assert_eq!(cmd.text, "merhba");

        // Android IME autocorrects "merhba" -> "merhaba " on space.
        bridge.push_sync(ImeSyncUpdate {
            widget_id,
            revision: 1,
            text: "merhaba ".to_owned(),
            sel_start_utf16: 8,
            sel_end_utf16: 8,
        });
        let cmd = run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );
        assert_eq!(text, "merhaba ");
        // State matches what Java sent, so no echo command is emitted.
        assert!(cmd.is_none());
    }

    #[test]
    fn mid_sentence_suggestion_positions_cursor_at_end_of_corrected_word() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let widget_id = field_id.value();
        let mut text = "selam dunya nasılsın".to_owned();

        ctx.memory_mut(|m| m.request_focus(field_id));
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );

        // Autocorrect changes "dunya" -> "dünya" and places cursor at char 11 ("selam dünya| nasılsın").
        let corrected = "selam dünya nasılsın";
        let cursor_utf16 = char_to_utf16_index(corrected, 11);
        bridge.push_sync(ImeSyncUpdate {
            widget_id,
            revision: 1,
            text: corrected.to_owned(),
            sel_start_utf16: cursor_utf16,
            sel_end_utf16: cursor_utf16,
        });
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );
        assert_eq!(text, corrected);

        let range = egui::text_edit::TextEditState::load(&ctx, field_id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert_eq!(range.primary.index, 11);
        assert_eq!(range.secondary.index, 11);
    }

    #[test]
    fn spacebar_cursor_sliding_via_set_selection_moves_cursor_with_turkish_and_emoji() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let widget_id = field_id.value();
        let mut text = "merhaba 🌍 dünya".to_owned();

        ctx.memory_mut(|m| m.request_focus(field_id));
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );

        // Slide left onto char 8 (right before 🌍) -> char 10 (right after space), then char 0.
        for (rev, target_char) in [(1, 8usize), (2, 10), (3, 0), (4, 15)] {
            let utf16 = char_to_utf16_index(&text, target_char);
            bridge.push_sync(ImeSyncUpdate {
                widget_id,
                revision: rev,
                text: text.clone(),
                sel_start_utf16: utf16,
                sel_end_utf16: utf16,
            });
            let cmd = run_text_frame(
                &ctx,
                &mut bridge,
                field_id,
                &mut text,
                DEFAULT_EDITOR_FLAGS,
                vec![],
            );
            assert!(cmd.is_none());
            let range = egui::text_edit::TextEditState::load(&ctx, field_id)
                .unwrap()
                .cursor
                .char_range()
                .unwrap();
            assert_eq!(range.primary.index, target_char);
            assert_eq!(range.secondary.index, target_char);
        }
    }

    #[test]
    fn spacebar_cursor_sliding_via_arrow_keys_updates_java_selection() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let mut text = "merhaba".to_owned();

        ctx.memory_mut(|m| m.request_focus(field_id));
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );

        for expected_pos in [6usize, 5, 6] {
            let key = if expected_pos == 6 && bridge.synced_sel_chars.0 == 5 {
                Key::ArrowRight
            } else {
                Key::ArrowLeft
            };
            bridge.push_event(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            bridge.push_event(Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let cmd = run_text_frame(
                &ctx,
                &mut bridge,
                field_id,
                &mut text,
                DEFAULT_EDITOR_FLAGS,
                vec![],
            )
            .expect("arrow movement must sync updated selection back to Java");
            assert_eq!(cmd.sel_start_utf16, expected_pos);
            assert_eq!(cmd.sel_end_utf16, expected_pos);
        }
    }

    #[test]
    fn stale_widget_or_revision_is_ignored_and_escape_survives_unfocused() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let widget_id = field_id.value();
        let mut text = "hello".to_owned();

        // Unfocused: Escape must survive while stale Sync is dropped.
        bridge.push_sync(ImeSyncUpdate {
            widget_id,
            revision: 1,
            text: "ignored".to_owned(),
            sel_start_utf16: 7,
            sel_end_utf16: 7,
        });
        bridge.push_event(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let mut raw = egui::RawInput::default();
        bridge.apply_to_raw_input(&ctx, &mut raw);
        assert_eq!(raw.events.len(), 1);
        assert!(matches!(
            raw.events[0],
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            }
        ));

        // Now focus the widget and verify stale widget ID and older revision are ignored.
        ctx.memory_mut(|m| m.request_focus(field_id));
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );

        bridge.push_sync(ImeSyncUpdate {
            widget_id: widget_id + 999,
            revision: 10,
            text: "wrong widget".to_owned(),
            sel_start_utf16: 5,
            sel_end_utf16: 5,
        });
        bridge.push_sync(ImeSyncUpdate {
            widget_id,
            revision: 2,
            text: "hello!".to_owned(),
            sel_start_utf16: 6,
            sel_end_utf16: 6,
        });
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );
        assert_eq!(text, "hello!");

        bridge.push_sync(ImeSyncUpdate {
            widget_id,
            revision: 1,
            text: "older".to_owned(),
            sel_start_utf16: 5,
            sel_end_utf16: 5,
        });
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );
        assert_eq!(text, "hello!");
    }

    #[test]
    fn backspace_at_zero_forwards_backspace_key_event() {
        let ctx = egui::Context::default();
        let mut bridge = ImeBridgeState::default();
        let field_id = Id::new("editor-block");
        let mut text = String::new();

        ctx.memory_mut(|m| m.request_focus(field_id));
        run_text_frame(
            &ctx,
            &mut bridge,
            field_id,
            &mut text,
            DEFAULT_EDITOR_FLAGS,
            vec![],
        );

        bridge.push_event(Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        bridge.push_event(Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        });

        let mut raw = egui::RawInput::default();
        bridge.apply_to_raw_input(&ctx, &mut raw);
        assert!(raw.events.iter().any(|ev| matches!(
            ev,
            Event::Key {
                key: Key::Backspace,
                pressed: true,
                ..
            }
        )));
    }
}
