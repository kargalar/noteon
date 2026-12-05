use eframe::egui::{Context, Event, Id, PointerButton, RawInput, TouchPhase};

pub(crate) fn preserve_release_velocity(context: &Context, input: &mut RawInput) {
    let pending = Id::new(("touch-pointer-gone", input.viewport_id));
    if context.data_mut(|data| data.remove_temp::<bool>(pending)) == Some(true) {
        input.events.insert(0, Event::PointerGone);
    }

    let Some(last_pointer_event) = input.events.iter().rposition(|event| {
        matches!(
            event,
            Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone
        )
    }) else {
        return;
    };
    let Some(start) = last_pointer_event.checked_sub(2) else {
        return;
    };
    // egui 0.31 clears pointer history on PointerGone before ScrollArea reads the release velocity.
    if matches!(
        &input.events[start..=last_pointer_event],
        [
            Event::Touch {
                phase: TouchPhase::End,
                ..
            },
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed: false,
                ..
            },
            Event::PointerGone,
        ]
    ) {
        input.events.remove(last_pointer_event);
        context.data_mut(|data| data.insert_temp(pending, true));
        context.request_repaint_of(input.viewport_id);
    }
}

#[cfg(test)]
mod tests {
    use super::preserve_release_velocity;
    use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, TouchPhase, vec2};

    #[test]
    fn touch_scroll_keeps_its_release_speed_on_both_axes_and_slows_to_a_stop() {
        for axis in 0..2 {
            let context = egui::Context::default();
            let frame = |step, events| {
                let mut input = RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(390.0, 800.0))),
                    time: Some(f64::from(step) / 60.0),
                    events,
                    ..Default::default()
                };
                preserve_release_velocity(&context, &mut input);
                let mut offset = egui::Vec2::ZERO;
                let _ = context.run(input, |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        let mut content = vec2(100.0, 100.0);
                        content[axis] = 4000.0;
                        let scroll = if axis == 0 {
                            egui::ScrollArea::horizontal()
                        } else {
                            egui::ScrollArea::vertical()
                        };
                        offset = scroll
                            .drag_to_scroll(true)
                            .show(ui, |ui| ui.set_min_size(content))
                            .state
                            .offset;
                    });
                });
                assert_eq!(offset[1 - axis], 0.0);
                offset[axis]
            };
            let touch = |phase, pos| Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(0),
                phase,
                pos,
                force: None,
            };
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(0, Vec::new());
            frame(1, Vec::new());
            let mut pointer = egui::pos2(90.0, 90.0);
            frame(
                2,
                vec![
                    touch(TouchPhase::Start, pointer),
                    Event::PointerMoved(pointer),
                    button(pointer, true),
                ],
            );
            let mut dragging = 0.0;
            for step in 3..=6 {
                pointer[axis] -= 14.0;
                dragging = frame(
                    step,
                    vec![
                        touch(TouchPhase::Move, pointer),
                        Event::PointerMoved(pointer),
                    ],
                );
            }
            let released = frame(
                7,
                vec![
                    touch(TouchPhase::End, pointer),
                    button(pointer, false),
                    Event::PointerGone,
                ],
            );
            let first = frame(8, Vec::new());
            assert!(
                first > released && released > dragging,
                "axis={axis}, dragging={dragging}, released={released}, first={first}"
            );
            assert!(context.input(|input| input.pointer.latest_pos().is_none()));

            let mut previous = first;
            for step in 9..=180 {
                let next = frame(step, Vec::new());
                assert!(next >= previous);
                assert!(next - previous < first - released);
                previous = next;
            }
            assert_eq!(frame(181, Vec::new()), previous);
        }
    }
}
