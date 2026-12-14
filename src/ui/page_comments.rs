use eframe::egui::{self, FontId, RichText, Stroke, Ui, pos2, vec2};

use crate::domain::model::{MAX_PAGE_COMMENT_CHARS, PageComment, PageId};

use super::{Intent, palette::Palette, primary_button};

#[derive(Clone, Default)]
struct CommentDraft {
    new_body: String,
    edit: Option<(i64, String)>,
    pending: bool,
}

fn draft_id(page: PageId) -> egui::Id {
    egui::Id::new(("page-comment-draft", page))
}

pub(crate) fn save_finished(ctx: &egui::Context, page: PageId, saved: bool) {
    ctx.data_mut(|data| {
        let Some(mut draft) = data.get_temp::<CommentDraft>(draft_id(page)) else {
            return;
        };
        draft.pending = false;
        if saved && draft.edit.take().is_none() {
            draft.new_body.clear();
        }
        if draft.new_body.is_empty() && draft.edit.is_none() {
            data.remove::<CommentDraft>(draft_id(page));
        } else {
            data.insert_temp(draft_id(page), draft);
        }
    });
}

pub(crate) fn clear_drafts(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove_by_type::<CommentDraft>());
}

pub(crate) fn show(
    ui: &mut Ui,
    page: PageId,
    comments: &[PageComment],
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let mobile = super::mobile::is_mobile(ui.ctx());
    let size = if mobile {
        vec2(44.0, 28.0)
    } else {
        vec2(40.0, 28.0)
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let popup_id = ui.make_persistent_id(("page-comments", page));
    if response.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup_id));
    }
    let open = ui.memory(|memory| memory.is_popup_open(popup_id));
    let label = format!("Yorumlar ({})", comments.len());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
    });
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&label);

    if open || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            6.0,
            if open {
                palette.accent_soft
            } else {
                palette.hover
            },
        );
    }
    let color = if open { palette.accent } else { palette.muted };
    let center = rect.center() + vec2(-4.0, 1.0);
    ui.painter().add(egui::Shape::closed_line(
        [
            (-8.0, -6.0),
            (8.0, -6.0),
            (8.0, 5.0),
            (-1.0, 5.0),
            (-5.0, 8.0),
            (-5.0, 5.0),
            (-8.0, 5.0),
        ]
        .map(|(x, y)| center + vec2(x, y))
        .to_vec(),
        Stroke::new(1.5_f32, color),
    ));
    for x in [-4.0, 0.0, 4.0] {
        ui.painter()
            .circle_filled(center + vec2(x, -0.5), 0.85, color);
    }

    let number = comments.len().to_string();
    let count =
        ui.painter()
            .layout_no_wrap(number, FontId::proportional(10.0), palette.primary_text);
    let badge = egui::Rect::from_min_size(
        pos2(
            rect.right() - (count.size().x + 7.0).max(15.0),
            rect.top() + 1.0,
        ),
        vec2((count.size().x + 7.0).max(15.0), 14.0),
    );
    ui.painter().rect_filled(badge, 7.0, palette.accent);
    ui.painter().galley(
        badge.center() - count.size() * 0.5,
        count,
        palette.primary_text,
    );

    super::menus::popup_below_widget(ui, popup_id, &response, |ui| {
        show_panel(ui, page, comments, busy, palette, intents);
    });
}

fn show_panel(
    ui: &mut Ui,
    page: PageId,
    comments: &[PageComment],
    busy: bool,
    palette: Palette,
    intents: &mut Vec<Intent>,
) {
    let screen = ui.ctx().screen_rect();
    ui.set_width((screen.width() - 32.0).clamp(180.0, 360.0));
    if super::mobile::is_mobile(ui.ctx()) {
        ui.set_min_height((screen.height() * 0.56).clamp(160.0, 440.0));
    }
    let id = draft_id(page);
    let mut draft = ui
        .ctx()
        .data(|data| data.get_temp::<CommentDraft>(id))
        .unwrap_or_default();
    let editable = !busy && !draft.pending;
    let mut focus_edit = false;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Yorumlar").size(15.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("×")
                .on_hover_text("Yorum panelini kapat")
                .clicked()
            {
                ui.close_menu();
            }
        });
    });

    if comments.is_empty() {
        ui.weak("Henüz yorum yok.");
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("page-comment-list", page))
            .max_height((screen.height() * 0.29).clamp(50.0, 250.0))
            .show(ui, |ui| {
                for comment in comments {
                    ui.push_id(comment.id, |ui| {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(timestamp(comment.created_at))
                                    .small()
                                    .color(palette.muted),
                            );
                            if ui
                                .add_enabled(editable, egui::Button::new("Düzenle").frame(false))
                                .clicked()
                            {
                                draft.edit = Some((comment.id, comment.body.clone()));
                                focus_edit = true;
                                changed = true;
                            }
                        });
                        if let Some(edited_at) = comment.edited_at {
                            ui.label(
                                RichText::new(format!("Düzenlendi · {}", timestamp(edited_at)))
                                    .small()
                                    .color(palette.muted),
                            );
                        }
                        ui.add(egui::Label::new(&comment.body).wrap());
                    });
                }
            });
    }
    ui.separator();

    let editing = draft.edit.as_ref().map(|(id, _)| *id);
    let body = match &mut draft.edit {
        Some((_, body)) => body,
        None => &mut draft.new_body,
    };
    let composer = egui::ScrollArea::vertical()
        .id_salt(("page-comment-compose-scroll", page))
        .max_height(80.0)
        .drag_to_scroll(false)
        .show(ui, |ui| {
            let resp = ui.add_enabled(
                editable,
                egui::TextEdit::multiline(body)
                    .id_salt(("page-comment-composer", page))
                    .hint_text("Yorum yaz…")
                    .char_limit(MAX_PAGE_COMMENT_CHARS)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2),
            );
            crate::platform::ime::report_focused_text(
                ui.ctx(),
                resp.id,
                body,
                crate::platform::ime::DEFAULT_EDITOR_FLAGS,
            );
            resp
        })
        .inner;
    if focus_edit {
        composer.request_focus();
    }
    changed |= composer.changed();
    let body = body.trim();
    let mut cancel = false;
    ui.horizontal_wrapped(|ui| {
        let submit = if editing.is_some() {
            "Kaydet"
        } else {
            "Yorum ekle"
        };
        let can_save = editable && !body.is_empty();
        if ui
            .add_enabled(can_save, primary_button(submit, palette))
            .clicked()
        {
            intents.push(Intent::SavePageComment {
                page,
                comment: editing,
                body: body.to_owned(),
            });
            draft.pending = true;
            changed = true;
        }
        if editing.is_some()
            && ui
                .add_enabled(editable, egui::Button::new("Vazgeç"))
                .clicked()
        {
            cancel = true;
        }
        if draft.pending {
            ui.spinner();
        }
    });
    if cancel {
        draft.edit = None;
        changed = true;
    }
    if changed {
        ui.ctx().data_mut(|data| data.insert_temp(id, draft));
    }
}

fn timestamp(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis).map_or_else(
        || "—".into(),
        |date| {
            date.with_timezone(&chrono::Local)
                .format("%d.%m.%Y · %H:%M")
                .to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    fn label_position(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
        fn center(shape: &Shape, label: &str) -> Option<Pos2> {
            match shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| center(shape, label)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|shape| {
            center(&shape.shape, label).filter(|position| shape.clip_rect.contains(*position))
        })
    }

    fn click(
        frame: &mut impl FnMut(Vec<Event>) -> egui::FullOutput,
        pos: Pos2,
    ) -> egui::FullOutput {
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        frame(Vec::new())
    }

    #[test]
    fn comment_badge_opens_an_anchored_editor_on_desktop_and_mobile() {
        for mobile in [false, true] {
            let context = egui::Context::default();
            super::super::mobile::set_mobile_mode(&context, mobile);
            super::super::theme::configure(&context);
            let directory = tempfile::tempdir().unwrap();
            let mut repository =
                crate::storage::Repository::open(&directory.path().join("test.sqlite")).unwrap();
            let page = repository.create_page(None, "Test").unwrap();
            let mut comments = Vec::new();
            let mut frame = |events| {
                let mut intents = Vec::new();
                let output = context.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 720.0))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                show(ui, page, &comments, false, Palette::new(true), &mut intents);
                            });
                        });
                    },
                );
                for intent in intents {
                    if let Intent::SavePageComment {
                        page,
                        comment,
                        body,
                    } = intent
                    {
                        comments = repository.save_page_comment(page, comment, &body).unwrap();
                        save_finished(&context, page, true);
                    }
                }
                output
            };
            let initial = frame(Vec::new());
            let badge = label_position(&initial, "0").unwrap();
            assert!(label_position(&initial, "Yorumlar").is_none());
            let opened = click(&mut frame, badge);
            assert!(label_position(&opened, "Henüz yorum yok.").is_some());
            let composer = label_position(&opened, "Yorum yaz…").unwrap();
            click(&mut frame, composer);
            let filled = frame(vec![Event::Text("İlk yorum".into())]);
            let add = label_position(&filled, "Yorum ekle").unwrap();
            let added = click(&mut frame, add);
            assert!(label_position(&added, "İlk yorum").is_some());
            assert!(label_position(&added, "1").is_some());

            click(&mut frame, label_position(&added, "Düzenle").unwrap());
            let filled = frame(vec![Event::Text(" güncel".into())]);
            let edited = click(&mut frame, label_position(&filled, "Kaydet").unwrap());
            assert!(label_position(&edited, "1").is_some());
            let comment = &comments[0];
            assert!(comment.body.contains("güncel"));
            assert!(label_position(&edited, &timestamp(comment.created_at)).is_some());
            assert!(
                label_position(
                    &edited,
                    &format!("Düzenlendi · {}", timestamp(comment.edited_at.unwrap()))
                )
                .is_some()
            );
        }
    }
}
