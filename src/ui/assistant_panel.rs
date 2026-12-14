use eframe::egui::{self, FontFamily, FontId, RichText, ScrollArea, Stroke, TextEdit, TextFormat};

use crate::assistant::attachments::{ImagePreview, MAX_IMAGES};
use crate::assistant::{
    API_MODEL_PRESETS, Assistant, AssistantProvider, ChatMessage, DEFAULT_API_BASE_URL,
    DEFAULT_API_MODEL, DEFAULT_MODEL, EFFORT_LEVELS, Role, TaskOutcome, UndoTarget,
};
use crate::domain::markdown;
use crate::domain::model::{BlockKind, InlineFontFamily, InlineTextStyle, TextStyleRange};
use crate::ui::palette::Palette;
use crate::ui::{primary_button, quiet_button, small_label};

const INPUT_ID: &str = "assistant-input";
const UNDO_CONFIRM_ID: &str = "assistant-undo-message";
const UNREAD_BLUE: egui::Color32 = egui::Color32::from_rgb(50, 133, 248);
const MODEL_OPTIONS: [(&str, &str); 3] = [
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    (DEFAULT_MODEL, "GPT-6 Luna"),
];
const SUGGESTIONS: [&str; 4] = [
    "Summarize this page",
    "Create a table on this page for my tasks",
    "Turn the notes on this page into a to-do list",
    "Find notes about…",
];

pub(crate) fn input_id(chat: usize) -> egui::Id {
    egui::Id::new((INPUT_ID, chat))
}

pub(crate) fn panel_palette(workspace: Palette) -> Palette {
    let gray = egui::Color32::from_gray;
    if workspace.is_dark() {
        Palette {
            background: gray(0x10),
            sidebar: gray(0x1c),
            text: gray(0xf4),
            muted: gray(0xa4),
            border: gray(0x32),
            accent: gray(0xee),
            primary_text: gray(0x17),
            accent_soft: gray(0x30),
            hover: gray(0x3c),
            code: gray(0x24),
            field: gray(0x18),
            ..workspace
        }
    } else {
        Palette {
            background: gray(0xf5),
            sidebar: egui::Color32::WHITE,
            text: gray(0x20),
            muted: gray(0x60),
            border: gray(0xe0),
            accent: gray(0x28),
            primary_text: egui::Color32::WHITE,
            accent_soft: gray(0xe8),
            hover: gray(0xdd),
            code: gray(0xef),
            field: gray(0xfa),
            ..workspace
        }
    }
}

fn working_blue(palette: Palette) -> egui::Color32 {
    if palette.is_dark() {
        egui::Color32::from_rgb(117, 174, 255)
    } else {
        egui::Color32::from_rgb(36, 95, 195)
    }
}

fn style_panel(ui: &mut egui::Ui, palette: Palette) {
    let style = ui.style_mut();
    style.spacing.item_spacing.x = 6.0;
    style.visuals.extreme_bg_color = palette.field;
    style.visuals.window_fill = palette.sidebar;
    style.visuals.window_stroke.color = palette.border;
    style.visuals.selection.bg_fill = palette.hover;
    style.visuals.selection.stroke.color = palette.accent;
    style.visuals.text_cursor.stroke.color = palette.accent;
    style.visuals.widgets.noninteractive.fg_stroke.color = palette.text;
    style.visuals.widgets.noninteractive.bg_stroke.color = palette.border;
    let widgets = &mut style.visuals.widgets;
    for (widget, fill) in [
        (&mut widgets.inactive, palette.sidebar),
        (&mut widgets.hovered, palette.hover),
        (&mut widgets.active, palette.accent_soft),
        (&mut widgets.open, palette.accent_soft),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, palette.border);
        widget.fg_stroke.color = palette.text;
        widget.corner_radius = 10.into();
        widget.expansion = 0.0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssistantAction {
    Send,
    Stop,
    Undo(UndoTarget),
    Clear,
    Close,
    ToggleSettings,
    SettingsChanged,
}

pub fn show(
    ui: &mut egui::Ui,
    assistant: &mut Assistant,
    palette: Palette,
) -> Vec<AssistantAction> {
    let palette = panel_palette(palette);
    style_panel(ui, palette);
    let mut actions = Vec::new();
    let mobile = super::mobile::is_mobile(ui.ctx());
    show_header(ui, assistant, palette, mobile, &mut actions);
    show_chats(ui, assistant, palette, mobile);
    if ui.input(|input| input.focused) {
        assistant.mark_current_read();
    }
    let panel_rect = ui.max_rect().intersect(ui.clip_rect());
    let hovering_files = ui.is_enabled()
        && ui.rect_contains_pointer(panel_rect)
        && ui.input(|input| !input.raw.hovered_files.is_empty());
    if ui.is_enabled() && ui.rect_contains_pointer(panel_rect) {
        let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if !dropped.is_empty() {
            assistant
                .chat_mut()
                .attachments
                .drop_files(ui.ctx(), dropped);
        }
    }
    if assistant.settings_open {
        show_settings(ui, assistant, palette, &mut actions);
    }
    ui.separator();
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let editing = ui.memory(|memory| memory.has_focus(input_id(assistant.current())));
        let edge = if editing {
            palette.border.lerp_to_gamma(palette.accent, 0.55)
        } else {
            palette.border
        };
        egui::Frame::new()
            .fill(palette.sidebar)
            .stroke(Stroke::new(1.0_f32, edge))
            .corner_radius(16)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                show_input(ui, assistant, palette, mobile, &mut actions)
            });
        ui.add_space(4.0);
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ScrollArea::vertical()
                .id_salt(("assistant-history", assistant.current()))
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| show_history(ui, assistant, palette, mobile));
        });
    });
    if hovering_files && assistant.chat().attachments.can_add() {
        ui.painter().rect_stroke(
            panel_rect.shrink(1.0),
            8.0,
            Stroke::new(2.0_f32, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    show_undo_dialog(ui.ctx(), assistant, palette, &mut actions);
    actions
}

fn show_undo_dialog(
    context: &egui::Context,
    assistant: &Assistant,
    palette: Palette,
    actions: &mut Vec<AssistantAction>,
) {
    let id = egui::Id::new(UNDO_CONFIRM_ID);
    let Some(target) = context.data(|data| data.get_temp::<UndoTarget>(id)) else {
        return;
    };
    let mut close = false;
    let modal = egui::Modal::new(id).frame(
        egui::Frame::window(&context.style())
            .fill(palette.sidebar)
            .stroke(Stroke::new(1.0_f32, palette.border)),
    ).show(context, |ui| {
        style_panel(ui, palette);
        ui.set_width((context.screen_rect().width() - 40.0).clamp(160.0, 360.0));
        ui.heading("Undo to this message?");
        ui.label("The workspace will return to its state before this message, including changes made in other chats or by hand. This chat will keep the selected message and remove everything after it.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Cancel").clicked() {
                close = true;
            }
            if ui.add_enabled(assistant.can_undo_target(target), egui::Button::new("Undo changes")).clicked() {
                actions.push(AssistantAction::Undo(target));
                close = true;
            }
        });
    });
    if close || modal.should_close() {
        context.data_mut(|data| data.remove::<UndoTarget>(id));
    }
}

fn show_chats(ui: &mut egui::Ui, assistant: &mut Assistant, palette: Palette, mobile: bool) {
    let row_height = if mobile { 36.0 } else { 26.0 };
    ui.horizontal(|ui| {
        if ui
            .add(
                egui::Button::new("Chats")
                    .selected(assistant.chats_open)
                    .min_size(egui::vec2(0.0, row_height)),
            )
            .clicked()
        {
            assistant.chats_open = !assistant.chats_open;
        }
        if assistant.has_unread() {
            unread_dot(ui);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("+ New chat").color(palette.accent).strong())
                        .fill(palette.accent_soft)
                        .min_size(egui::vec2(0.0, row_height)),
                )
                .clicked()
            {
                assistant.new_chat();
                if mobile {
                    assistant.chats_open = false;
                }
            }
        });
    });
    if !assistant.chats_open {
        return;
    }

    let mut ids: Vec<_> = (0..assistant.chats().len()).rev().collect();
    ids.sort_by_key(|&id| {
        (
            !assistant.chat_is_running(id),
            !assistant.chat_is_queued(id),
        )
    });
    let selected = ScrollArea::vertical()
        .id_salt("assistant-chats")
        .max_height((ui.available_height() * 0.34).clamp(row_height, 144.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut selected = None;
            for id in ids {
                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        let running = assistant.chat_is_running(id);
                        let queued = assistant.chat_is_queued(id);
                        let title = assistant.chat_title(id);
                        let label_width = (ui.available_width() - 72.0).max(0.0);
                        let response = ui.add_sized(
                            [label_width, row_height],
                            egui::Button::new(title)
                                .selected(id == assistant.current())
                                .truncate(),
                        );
                        if response.on_hover_text(title).clicked() {
                            selected = Some(id);
                        }
                        if running {
                            ui.add(egui::Spinner::new().size(14.0).color(working_blue(palette)))
                                .on_hover_text("Working…");
                        } else if queued {
                            small_label(ui, "Queued", palette.muted);
                        } else if let Some(outcome) = assistant.chats()[id].latest_outcome() {
                            show_task_outcome(ui, palette, outcome, true);
                        }
                        if assistant.chats()[id].unread {
                            unread_dot(ui);
                        }
                    });
                });
            }
            selected
        })
        .inner;
    if let Some(id) = selected {
        assistant.select_chat(id);
        if mobile {
            assistant.chats_open = false;
        }
    }
}

fn unread_dot(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, UNREAD_BLUE);
    response.on_hover_text("Unread reply");
}

fn show_header(
    ui: &mut egui::Ui,
    assistant: &Assistant,
    palette: Palette,
    mobile: bool,
    actions: &mut Vec<AssistantAction>,
) {
    if mobile {
        ui.horizontal_wrapped(|ui| {
            let undo = ui.add_enabled(
                assistant.can_undo(),
                egui::Button::new(RichText::new("↶ Undo AI").color(palette.text))
                    .min_size(egui::vec2(0.0, 36.0)),
            );
            if undo.clicked() {
                actions.push(AssistantAction::Undo(UndoTarget::Latest));
            }
            if ui
                .add(egui::Button::new("Clear").min_size(egui::vec2(0.0, 36.0)))
                .clicked()
            {
                actions.push(AssistantAction::Clear);
            }
            if ui
                .add(egui::Button::new("⚙ Model").min_size(egui::vec2(0.0, 36.0)))
                .clicked()
            {
                actions.push(AssistantAction::ToggleSettings);
            }
        });
        return;
    }
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(palette.accent_soft)
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.label(RichText::new("✦").size(15.0).color(palette.accent));
            });
        ui.label(
            RichText::new("Assistant")
                .size(16.0)
                .strong()
                .color(palette.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().button_padding.x = 4.0;
            ui.spacing_mut().item_spacing.x = 2.0;
            if quiet_button(ui, "×", palette.muted)
                .on_hover_text("Close (Ctrl+J)")
                .clicked()
            {
                actions.push(AssistantAction::Close);
            }
            if quiet_button(ui, "⚙", palette.muted)
                .on_hover_text("Model settings")
                .clicked()
            {
                actions.push(AssistantAction::ToggleSettings);
            }
            if quiet_button(ui, "⌫", palette.muted)
                .on_hover_text("Clear chat")
                .clicked()
            {
                actions.push(AssistantAction::Clear);
            }
            let undo = ui.add_enabled(
                assistant.can_undo(),
                egui::Button::new(RichText::new("↶").color(palette.muted))
                    .frame(false)
                    .min_size(egui::vec2(28.0, 28.0)),
            );
            if undo
                .on_hover_text("Restore the workspace to just before the last AI change")
                .clicked()
            {
                actions.push(AssistantAction::Undo(UndoTarget::Latest));
            }
        });
    });
}

fn show_settings(
    ui: &mut egui::Ui,
    assistant: &mut Assistant,
    palette: Palette,
    actions: &mut Vec<AssistantAction>,
) {
    let mobile = super::mobile::is_mobile(ui.ctx()) || cfg!(target_os = "android");
    egui::Frame::new()
        .fill(palette.sidebar)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(14)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            let mut changed = false;
            small_label(ui, "Provider", palette.muted);
            ui.horizontal_wrapped(|ui| {
                let codex_label = if mobile {
                    "PC Codex plan"
                } else {
                    "Codex account"
                };
                if ui
                    .selectable_label(
                        assistant.settings.provider == AssistantProvider::Codex,
                        codex_label,
                    )
                    .clicked()
                    && assistant.settings.provider != AssistantProvider::Codex
                {
                    assistant.settings.provider = AssistantProvider::Codex;
                    changed = true;
                }
                if ui
                    .selectable_label(
                        assistant.settings.provider == AssistantProvider::OpenAiApi,
                        "OpenAI API",
                    )
                    .clicked()
                    && assistant.settings.provider != AssistantProvider::OpenAiApi
                {
                    assistant.settings.provider = AssistantProvider::OpenAiApi;
                    changed = true;
                }
            });
            ui.add_space(4.0);
            match assistant.settings.provider {
                AssistantProvider::Codex => {
                    small_label(ui, "Model", palette.muted);
                    let model = &mut assistant.settings.model;
                    let selected = model.trim();
                    let selected_label = MODEL_OPTIONS
                        .iter()
                        .find(|(id, _)| *id == selected)
                        .map_or(selected, |(_, label)| *label);
                    egui::ComboBox::from_id_salt("assistant-model")
                        .selected_text(selected_label)
                        .width(ui.available_width())
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .show_ui(ui, |ui| {
                            for (id, label) in MODEL_OPTIONS {
                                changed |=
                                    ui.selectable_value(model, id.to_owned(), label).changed();
                            }
                        });
                    small_label(ui, "Reasoning effort", palette.muted);
                    ui.horizontal_wrapped(|ui| {
                        for level in EFFORT_LEVELS {
                            let selected = assistant.settings.effort == level;
                            if ui.selectable_label(selected, level).clicked() {
                                assistant.settings.effort = level.to_string();
                                changed = true;
                            }
                        }
                    });
                }
                AssistantProvider::OpenAiApi => {
                    small_label(ui, "Base URL (OpenAI-compatible)", palette.muted);
                    let url_resp = ui.add(
                        TextEdit::singleline(&mut assistant.settings.api_base_url)
                            .hint_text(DEFAULT_API_BASE_URL)
                            .desired_width(f32::INFINITY),
                    );
                    crate::platform::ime::report_focused_text(
                        ui.ctx(),
                        url_resp.id,
                        &assistant.settings.api_base_url,
                        0,
                    );
                    changed |= url_resp.changed();
                    ui.add_space(2.0);
                    small_label(ui, "API Key", palette.muted);
                    ui.horizontal(|ui| {
                        let toggle_width = 50.0;
                        let field_width = (ui.available_width() - toggle_width - 6.0).max(80.0);
                        let key_resp = ui.add(
                            TextEdit::singleline(&mut assistant.settings.api_key)
                                .password(!assistant.show_api_key)
                                .hint_text("sk-...")
                                .desired_width(field_width),
                        );
                        crate::platform::ime::report_focused_text(
                            ui.ctx(),
                            key_resp.id,
                            &assistant.settings.api_key,
                            crate::platform::ime::EDITOR_FLAG_PASSWORD,
                        );
                        changed |= key_resp.changed();
                        let toggle_label = if assistant.show_api_key {
                            "Hide"
                        } else {
                            "Show"
                        };
                        if ui
                            .add_sized([toggle_width, 22.0], egui::Button::new(toggle_label))
                            .clicked()
                        {
                            assistant.show_api_key = !assistant.show_api_key;
                        }
                    });
                    ui.add_space(2.0);
                    small_label(ui, "Model", palette.muted);
                    let model_resp = ui.add(
                        TextEdit::singleline(&mut assistant.settings.api_model)
                            .hint_text(DEFAULT_API_MODEL)
                            .desired_width(f32::INFINITY),
                    );
                    crate::platform::ime::report_focused_text(
                        ui.ctx(),
                        model_resp.id,
                        &assistant.settings.api_model,
                        0,
                    );
                    changed |= model_resp.changed();
                    ui.horizontal_wrapped(|ui| {
                        for preset in API_MODEL_PRESETS {
                            let selected = assistant.settings.api_model.trim() == preset;
                            if ui.selectable_label(selected, preset).clicked() {
                                assistant.settings.api_model = preset.to_owned();
                                changed = true;
                            }
                        }
                    });
                }
            }
            if changed {
                actions.push(AssistantAction::SettingsChanged);
            }
        });
}

fn show_history(ui: &mut egui::Ui, assistant: &mut Assistant, palette: Palette, mobile: bool) {
    ui.add_space(6.0);
    if assistant.chat().messages.is_empty() && !assistant.chat_is_queued(assistant.current()) {
        show_welcome(ui, assistant, palette, mobile);
    }
    let mut outcome = None;
    for (idx, message) in assistant.chat().messages.iter().enumerate() {
        if message.role == Role::User {
            if let Some(previous) = outcome {
                show_task_outcome(ui, palette, previous, false);
            }
            outcome = if message.reverted {
                None
            } else {
                message.outcome
            };
        }
        let target = UndoTarget::Message {
            chat: assistant.current(),
            index: idx,
        };
        ui.push_id(idx, |ui| {
            show_message(ui, message, palette, mobile, assistant, target)
        });
    }
    if assistant.chat_is_running(assistant.current()) {
        ui.horizontal(|ui| {
            let blue = working_blue(palette);
            ui.add(egui::Spinner::new().size(14.0).color(blue));
            small_label(ui, "Working…", blue);
        });
    } else if let Some(outcome) = outcome {
        show_task_outcome(ui, palette, outcome, false);
    }
    let mut remove = None;
    let remove_size = egui::Vec2::splat(if mobile { 38.0 } else { 22.0 });
    for (index, message) in assistant.queued_messages().enumerate() {
        ui.push_id(("queued", index), |ui| {
            ui.horizontal(|ui| {
                small_label(ui, "Queued", palette.muted);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("×").frame(false).min_size(remove_size))
                        .on_hover_text("Remove from queue")
                        .clicked()
                    {
                        remove = Some(index);
                    }
                });
            });
            show_bubble(ui, message, palette.code, palette, BubbleFooter::None);
            ui.add_space(4.0);
        });
    }
    if let Some(index) = remove {
        assistant.remove_queued(index);
    }
}

fn show_task_outcome(ui: &mut egui::Ui, palette: Palette, outcome: TaskOutcome, compact: bool) {
    let (icon, label, color) = match outcome {
        TaskOutcome::Completed => {
            let green = if palette.is_dark() {
                egui::Color32::from_rgb(101, 211, 158)
            } else {
                egui::Color32::from_rgb(8, 116, 72)
            };
            ("✓", "Completed", green)
        }
        TaskOutcome::Failed => ("!", "Failed", palette.danger),
        TaskOutcome::Stopped => ("■", "Stopped", palette.muted),
    };
    if compact {
        ui.label(RichText::new(icon).strong().color(color))
            .on_hover_text(label);
    } else {
        small_label(ui, &format!("{icon} {label}"), color);
        ui.add_space(6.0);
    }
}

fn show_welcome(ui: &mut egui::Ui, assistant: &mut Assistant, palette: Palette, mobile: bool) {
    egui::Frame::new()
        .fill(palette.accent_soft)
        .corner_radius(16)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Work with your notes")
                    .size(18.0)
                    .strong()
                    .color(palette.text),
            );
            ui.label(
                RichText::new("Ask a question or make a change to your workspace.")
                    .color(palette.muted),
            );
        });
    ui.add_space(5.0);
    for suggestion in SUGGESTIONS {
        if ui
            .add(egui::Button::new(suggestion).wrap().min_size(egui::vec2(
                ui.available_width(),
                if mobile { 40.0 } else { 34.0 },
            )))
            .clicked()
        {
            assistant.chat_mut().input = suggestion.to_string();
            assistant.focus_input = true;
        }
    }
}

fn show_message(
    ui: &mut egui::Ui,
    message: &ChatMessage,
    palette: Palette,
    mobile: bool,
    assistant: &Assistant,
    target: UndoTarget,
) {
    match message.role {
        Role::Activity => {
            small_label(ui, &format!("• {}", message.text), palette.muted);
        }
        Role::Error => {
            ui.label(RichText::new(&message.text).color(palette.danger));
        }
        Role::User => show_bubble(
            ui,
            message,
            palette.accent_soft,
            palette,
            BubbleFooter::Undo {
                target,
                enabled: assistant.can_undo_target(target),
                available: assistant.has_checkpoint(target),
            },
        ),
        Role::Assistant => {
            let footer = if mobile {
                BubbleFooter::Copy
            } else {
                BubbleFooter::None
            };
            show_bubble(ui, message, palette.sidebar, palette, footer);
        }
    }
    ui.add_space(6.0);
}

enum BubbleFooter {
    None,
    Copy,
    Undo {
        target: UndoTarget,
        enabled: bool,
        available: bool,
    },
}

fn show_bubble(
    ui: &mut egui::Ui,
    message: &ChatMessage,
    fill: egui::Color32,
    palette: Palette,
    footer: BubbleFooter,
) {
    let mut margin = egui::Margin::ZERO;
    match message.role {
        Role::User if !matches!(footer, BubbleFooter::None) => margin.left = 18,
        Role::Assistant => margin.right = 12,
        _ => {}
    }
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(15)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .outer_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !message.images.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for preview in &message.images {
                        show_preview(ui, preview, 64.0);
                    }
                });
            }
            show_markdown(ui, &message.text, palette);
            if matches!(footer, BubbleFooter::Copy) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("📋 Copy").small().color(palette.muted),
                            )
                            .frame(false)
                            .min_size(egui::vec2(0.0, 28.0)),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(message.text.clone());
                    }
                });
            }
            if let BubbleFooter::Undo {
                target,
                enabled,
                available,
            } = footer
            {
                ui.add_space(4.0);
                let response = ui.add_enabled(
                    enabled,
                    egui::Button::new(RichText::new("↶ Undo").small().color(palette.muted))
                        .frame(false)
                        .min_size(egui::vec2(0.0, 28.0)),
                );
                if response
                    .on_hover_text("Restore the workspace and remove later messages in this chat")
                    .on_disabled_hover_text(if available {
                        "Wait for the assistant to finish."
                    } else {
                        "This message has no available restore point."
                    })
                    .clicked()
                {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(egui::Id::new(UNDO_CONFIRM_ID), target));
                }
                if message.reverted {
                    small_label(ui, "Undone", palette.muted);
                }
            }
        });
}

fn show_markdown(ui: &mut egui::Ui, source: &str, palette: Palette) {
    let blocks = markdown::parse_styled_blocks(source);
    let mut numbered_index = 0usize;
    for (index, (kind, content, checked, styles)) in blocks.iter().enumerate() {
        if index > 0 {
            ui.add_space(4.0);
        }
        if *kind == BlockKind::Numbered {
            numbered_index += 1;
        } else {
            numbered_index = 0;
        }
        show_markdown_block(
            ui,
            *kind,
            content,
            *checked,
            numbered_index,
            styles,
            palette,
        );
    }
}

fn show_markdown_block(
    ui: &mut egui::Ui,
    kind: BlockKind,
    content: &str,
    checked: bool,
    numbered_index: usize,
    styles: &[TextStyleRange],
    palette: Palette,
) {
    match kind {
        BlockKind::Divider => {
            ui.separator();
        }
        BlockKind::Code => {
            egui::Frame::new()
                .fill(palette.code)
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::horizontal().show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(content)
                                    .font(FontId::monospace(12.5))
                                    .color(palette.text),
                            )
                            .selectable(true),
                        );
                    });
                });
        }
        BlockKind::Quote | BlockKind::Callout => {
            egui::Frame::new()
                .fill(palette.hover)
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .stroke(Stroke::new(1.0_f32, palette.border))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    show_styled_line(ui, content, styles, 13.5, true, palette);
                });
        }
        BlockKind::Bullet | BlockKind::Numbered | BlockKind::Todo => {
            let marker = match kind {
                BlockKind::Bullet => "•".to_string(),
                BlockKind::Numbered => format!("{numbered_index}."),
                BlockKind::Todo if checked => "☑".to_string(),
                _ => "☐".to_string(),
            };
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(marker).color(palette.muted));
                ui.vertical(|ui| {
                    show_styled_line(ui, content, styles, 13.5, false, palette);
                });
            });
        }
        BlockKind::Heading1 | BlockKind::Heading2 | BlockKind::Heading3 => {
            let size = match kind {
                BlockKind::Heading1 => 17.5,
                BlockKind::Heading2 => 15.5,
                _ => 14.2,
            };
            let bold_all = [TextStyleRange {
                start: 0,
                end: content.chars().count(),
                style: InlineTextStyle {
                    bold: true,
                    ..Default::default()
                },
            }];
            show_styled_line(ui, content, &bold_all, size, false, palette);
        }
        _ => {
            show_styled_line(ui, content, styles, 13.5, false, palette);
        }
    }
}

fn show_styled_line(
    ui: &mut egui::Ui,
    text: &str,
    styles: &[TextStyleRange],
    font_size: f32,
    force_italic: bool,
    palette: Palette,
) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let style_at = |char_idx: usize| -> InlineTextStyle {
        let mut merged = InlineTextStyle {
            italic: force_italic,
            ..Default::default()
        };
        for range in styles {
            if range.start <= char_idx && char_idx < range.end {
                merged.bold |= range.style.bold;
                merged.italic |= range.style.italic;
                merged.strikethrough |= range.style.strikethrough;
                merged.font_family = range.style.font_family.or(merged.font_family);
            }
        }
        merged
    };
    let mut start = 0usize;
    while start < chars.len() {
        let style = style_at(start);
        let mut end = start + 1;
        while end < chars.len() && style_at(end) == style {
            end += 1;
        }
        let byte_start = chars[start].0;
        let byte_end = chars.get(end).map_or(text.len(), |(idx, _)| *idx);
        job.append(
            &text[byte_start..byte_end],
            0.0,
            text_format_for(&style, font_size, palette),
        );
        start = end;
    }
    ui.add(egui::Label::new(job).selectable(true));
}

fn text_format_for(style: &InlineTextStyle, font_size: f32, palette: Palette) -> TextFormat {
    let is_code = style.font_family == Some(InlineFontFamily::Monospace);
    let family = if is_code {
        FontFamily::Monospace
    } else if style.bold {
        FontFamily::Name("noteon-bold".into())
    } else {
        FontFamily::Proportional
    };
    let size = if is_code { font_size - 1.0 } else { font_size };
    let mut format = TextFormat::simple(FontId::new(size, family), palette.text);
    format.line_height = Some(font_size * 1.42);
    format.italics = style.italic;
    if style.strikethrough {
        format.strikethrough = Stroke::new(1.0_f32, palette.muted);
    }
    if is_code {
        format.background = palette.code;
    }
    format
}

fn show_input(
    ui: &mut egui::Ui,
    assistant: &mut Assistant,
    palette: Palette,
    mobile: bool,
    actions: &mut Vec<AssistantAction>,
) {
    let id = input_id(assistant.current());
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let submit = !mobile
        && has_focus
        && assistant.can_submit()
        && ui.input_mut(|input| {
            !input.modifiers.shift && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
        });
    let (status, color) = match assistant.settings.provider {
        AssistantProvider::Codex => {
            let status = assistant.quota.as_ref().map_or_else(
                || {
                    if mobile || cfg!(target_os = "android") {
                        "Uses paired computer’s Codex plan".to_owned()
                    } else {
                        "Uses your Codex plan".to_owned()
                    }
                },
                |quota| quota.compact_label(),
            );
            let color = if assistant
                .quota
                .as_ref()
                .is_some_and(|quota| quota.remaining_percent <= 10.0)
            {
                palette.danger
            } else {
                palette.muted
            };
            (status, color)
        }
        AssistantProvider::OpenAiApi => {
            if assistant.settings.requires_api_key() {
                ("OpenAI API · Add API key in ⚙".to_owned(), palette.danger)
            } else {
                (
                    format!("OpenAI API · {}", assistant.settings.effective_api_model()),
                    palette.muted,
                )
            }
        }
    };
    ui.horizontal_wrapped(|ui| {
        small_label(ui, &status, color);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut switched = false;
            if ui
                .selectable_label(
                    assistant.settings.provider == AssistantProvider::OpenAiApi,
                    RichText::new("API").small(),
                )
                .on_hover_text("Use OpenAI-compatible API")
                .clicked()
                && assistant.settings.provider != AssistantProvider::OpenAiApi
            {
                assistant.settings.provider = AssistantProvider::OpenAiApi;
                if assistant.settings.requires_api_key() {
                    assistant.settings_open = true;
                }
                switched = true;
            }
            if ui
                .selectable_label(
                    assistant.settings.provider == AssistantProvider::Codex,
                    RichText::new("Codex").small(),
                )
                .on_hover_text("Use your PC Codex account plan")
                .clicked()
                && assistant.settings.provider != AssistantProvider::Codex
            {
                assistant.settings.provider = AssistantProvider::Codex;
                switched = true;
            }
            if switched {
                actions.push(AssistantAction::SettingsChanged);
            }
        });
    });
    let button_height = if mobile { 38.0 } else { 26.0 };
    let send = ui
        .horizontal(|ui| {
            let attach = ui.add_enabled(
                assistant.chat().attachments.can_add(),
                egui::Button::new("Add image").min_size(egui::vec2(0.0, button_height)),
            );
            if attach
                .on_hover_text(format!(
                    "Choose images or drop them onto the panel. Up to {MAX_IMAGES} per message."
                ))
                .clicked()
            {
                assistant.chat_mut().attachments.pick(ui.ctx());
            }
            if assistant.chat_is_running(assistant.current())
                && ui
                    .add(egui::Button::new("Stop").min_size(egui::vec2(0.0, button_height)))
                    .clicked()
            {
                actions.push(AssistantAction::Stop);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().interact_size.y = button_height;
                let send = ui.add_enabled(assistant.can_submit(), primary_button("Send", palette));
                if mobile {
                    send.clicked()
                } else {
                    send.on_hover_text("Enter to send · Shift+Enter for a new line")
                        .clicked()
                }
            })
            .inner
                || submit
        })
        .inner;
    if send {
        actions.push(AssistantAction::Send);
    }
    ui.separator();
    let mut remove = None;
    if !assistant.chat().attachments.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (index, preview) in assistant.chat().attachments.previews().enumerate() {
                ui.horizontal(|ui| {
                    show_preview(ui, preview, 36.0);
                    if ui
                        .add(
                            egui::Button::new("×")
                                .frame(false)
                                .min_size(egui::vec2(26.0, 36.0)),
                        )
                        .on_hover_text(format!("Remove {}", preview.name))
                        .clicked()
                    {
                        remove = Some(index);
                    }
                });
            }
        });
    }
    if let Some(index) = remove {
        assistant.chat_mut().attachments.remove(index);
    }
    if let Some(error) = &assistant.chat().attachments.error {
        ui.label(RichText::new(error).small().color(palette.danger));
    }
    if assistant.chat().attachments.is_loading() {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0).color(working_blue(palette)));
            small_label(ui, "Preparing image…", palette.muted);
        });
    }
    let response = ui.add(
        TextEdit::multiline(&mut assistant.chat_mut().input)
            .id(id)
            .frame(false)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .text_color(palette.text)
            .hint_text(RichText::new("Message the assistant…").color(palette.muted)),
    );
    crate::platform::ime::report_focused_text(
        ui.ctx(),
        response.id,
        &assistant.chat().input,
        crate::platform::ime::DEFAULT_EDITOR_FLAGS,
    );
    if std::mem::take(&mut assistant.focus_input) || send {
        response.request_focus();
    }
}

fn show_preview(ui: &mut egui::Ui, preview: &ImagePreview, edge: f32) {
    let Some(texture) = preview.texture(ui.ctx()) else {
        ui.label(&preview.name);
        return;
    };
    let size = texture.size_vec2();
    let size = size * (edge / size.x.max(size.y));
    ui.add(egui::Image::new((texture.id(), size)).corner_radius(4.0))
        .on_hover_text(&preview.name);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{CodexQuota, PageContext, attachments::validate_jpeg, runner};

    #[test]
    fn messages_and_composer_keep_their_visual_order_at_narrow_widths() {
        for mobile in [false, true] {
            let context = egui::Context::default();
            crate::ui::mobile::set_mobile_mode(&context, mobile);
            let mut assistant = Assistant::default();
            assistant.note(Role::User, "Summarize the page.");
            assistant.note(Role::Assistant, "The summary is ready.\n\n- First action");
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(if mobile { 320.0 } else { 600.0 }, 520.0),
                )),
                ..Default::default()
            };
            let output = context.run(input, |context| {
                if mobile {
                    egui::CentralPanel::default().show(context, |ui| {
                        show(ui, &mut assistant, Palette::new(false));
                    });
                } else {
                    egui::SidePanel::right("assistant")
                        .exact_width(250.0)
                        .show(context, |ui| {
                            show(ui, &mut assistant, Palette::new(true));
                        });
                }
            });
            let y = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            let center = text.pos + text.galley.size() * 0.5;
                            shape.clip_rect.contains(center).then_some(center.y)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing visible label: {label}"))
            };
            let positions = [
                y("Summarize the page."),
                y("The summary is ready."),
                y("First action"),
                y("Message the assistant…"),
                y("Send"),
            ];
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "mobile={mobile}, label positions={positions:?}"
            );
        }
    }

    #[test]
    fn chat_list_shows_unread_replies_and_opens_the_selected_chat() {
        let context = egui::Context::default();
        super::super::mobile::set_mobile_mode(&context, false);
        let mut assistant = Assistant::default();
        assistant.note(Role::User, "Earlier chat");
        assistant.new_chat();
        assistant.note(Role::User, "Current chat");
        assistant.select_chat(0);
        assistant.note(Role::Assistant, "Unread answer");
        assistant.select_chat(1);

        let render = |assistant: &mut Assistant, events| {
            context.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    ..Default::default()
                },
                |context| {
                    egui::SidePanel::right("assistant")
                        .exact_width(280.0)
                        .show(context, |ui| {
                            show(ui, assistant, Palette::new(false));
                        });
                },
            )
        };
        let click = |assistant: &mut Assistant, output: &egui::FullOutput, label: &str| {
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing control: {label}"));
            render(assistant, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                render(
                    assistant,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
            render(assistant, Vec::new())
        };
        let initial = render(&mut assistant, Vec::new());
        let list = click(&mut assistant, &initial, "Chats");
        assert!(assistant.chats_open);
        assert!(list.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Circle(circle) if circle.fill == UNREAD_BLUE
        )));
        let opened = click(&mut assistant, &list, "Earlier chat");
        assert_eq!(assistant.current(), 0);
        assert!(!assistant.has_unread());
        click(&mut assistant, &opened, "+ New chat");
        assert_eq!(assistant.chats().len(), 3);
        assert!(assistant.chat().messages.is_empty());
    }

    #[test]
    fn enter_queues_multiple_messages_while_a_task_is_running() {
        use std::time::{Duration, Instant};

        let context = egui::Context::default();
        crate::ui::mobile::set_mobile_mode(&context, false);
        let directory = tempfile::tempdir().unwrap();
        let mut assistant = Assistant::default();
        assistant.quota = Some(CodexQuota {
            remaining_percent: 100.0,
            resets_at: None,
            plan_type: None,
        });
        assistant.chat_mut().input = "First task".into();
        assistant.enqueue(None);
        let (finish, release) = std::sync::mpsc::channel();
        assistant.start_next(&context, directory.path(), |request| {
            runner::start_remote_task(request.context, move |events, _| {
                release.recv_timeout(Duration::from_secs(5)).unwrap();
                let _ = events.send(runner::RunEvent::Message("First task answered".into()));
                Ok(())
            })
        });
        let render = |assistant: &mut Assistant, events| {
            let mut actions = Vec::new();
            let _ = context.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |context| {
                    egui::SidePanel::right("assistant")
                        .exact_width(280.0)
                        .show(context, |ui| {
                            actions = show(ui, assistant, Palette::new(false));
                        });
                },
            );
            actions
        };
        assistant.focus_input = true;
        render(&mut assistant, Vec::new());
        for (text, page, model) in [
            ("Second task", 2, "gpt-6.1-terra"),
            ("Third task", 3, "gpt-6.2-sol"),
        ] {
            assistant.chat_mut().input = text.into();
            assistant.settings.model = model.into();
            let actions = render(
                &mut assistant,
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert_eq!(actions, [AssistantAction::Send]);
            assistant.enqueue(Some(PageContext {
                id: page,
                title: format!("Page {page}"),
                is_database: false,
            }));
            assert!(assistant.chat().input.is_empty());
        }
        assert_eq!(assistant.queued_messages().count(), 2);
        assistant.chat_mut().input = "Unsent draft".into();
        assistant.start_next(&context, directory.path(), |_| {
            panic!("The first task is still running")
        });
        finish.send(()).unwrap();
        let wait_for_completion = |assistant: &mut Assistant| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while assistant.is_running() {
                assert!(Instant::now() < deadline, "Assistant did not finish");
                assistant.poll();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        wait_for_completion(&mut assistant);
        assert_eq!(
            assistant.chat().latest_outcome(),
            Some(TaskOutcome::Completed)
        );
        assistant.start_next(&context, directory.path(), |request| {
            assert_eq!(request.model, "gpt-6.1-terra");
            assert!(request.prompt.contains("Active page: id=2"));
            assert!(request.prompt.contains("Assistant: First task answered"));
            assert!(request.prompt.ends_with("User: Second task\n"));
            assert!(!request.prompt.contains("Third task"));
            runner::start_remote_task(request.context, |_, _| {
                Err(crate::error::Error::WorkerUnavailable)
            })
        });
        wait_for_completion(&mut assistant);
        assert_eq!(assistant.chat().latest_outcome(), Some(TaskOutcome::Failed));
        assistant.start_next(&context, directory.path(), |request| {
            assert_eq!(request.model, "gpt-6.2-sol");
            assert!(request.prompt.contains("Active page: id=3"));
            assert!(request.prompt.ends_with("User: Third task\n"));
            runner::start_remote_task(request.context, |_, _| Ok(()))
        });
        assert!(!assistant.has_queued());
        assert_eq!(assistant.chat().input, "Unsent draft");
    }

    #[test]
    fn file_drop_targets_the_assistant_and_can_send_an_image_without_text() {
        let context = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("diagram.png");
        image::RgbImage::new(24, 12).save(&path).unwrap();
        let mut assistant = Assistant::default();
        let mut drop_file = |x| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                events: vec![egui::Event::PointerMoved(egui::pos2(x, 200.0))],
                dropped_files: vec![egui::DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let _ = context.run(input, |context| {
                egui::SidePanel::right("assistant")
                    .exact_width(280.0)
                    .show(context, |ui| {
                        show(ui, &mut assistant, Palette::new(false));
                    });
                assert_eq!(
                    context.input(|input| input.raw.dropped_files.len()),
                    usize::from(x < 360.0)
                );
            });
        };
        drop_file(100.0);
        drop_file(520.0);
        assert!(assistant.chat().attachments.is_loading());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while assistant.chat().attachments.is_loading() {
            assert!(std::time::Instant::now() < deadline, "Image load timed out");
            assistant.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(assistant.can_submit());
        assistant.enqueue(None);
        assert!(assistant.chat().attachments.is_empty());
        assistant.start_next(&context, directory.path(), |request| {
            assert_eq!(request.images.len(), 1);
            validate_jpeg(&request.images[0]).unwrap();
            assert!(
                request
                    .prompt
                    .contains("Please describe the attached images.")
            );
            runner::start_remote_task(request.context, |_, _| Ok(()))
        });
        assert_eq!(assistant.chat().messages[0].images[0].name, "diagram.png");
        assistant.save_history(directory.path()).unwrap();
        let saved = Assistant::load(directory.path());
        let preview = &saved.chat().messages[0].images[0];
        assert_eq!(preview.name, "diagram.png");
        assert!(preview.texture(&context).is_some());
        assert!(path.is_file());
    }
}
