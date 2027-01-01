/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */

//! GPUI hides an element's tooltip when the pointer moves off the element
//! within the window. A pointer that leaves the window straight from the
//! element, such as a tab at the window's edge, makes no such move, and the
//! tooltip would stay.

use gpui_kit::prelude::*;
use gpui_kit::{
    App, DispatchPhase, Modifiers, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, Window, canvas, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

const FAR_OUTSIDE: Pixels = px(-10_000.0);

pub fn hide_tooltips_on_exit() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, (), window, _| {
            window.on_mouse_event(|event: &MouseExitEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    hide_tooltips(event, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

pub fn hide_tooltips(event: &MouseExitEvent, window: &Window, cx: &mut App) {
    if event.pressed_button.is_some() || cx.has_active_drag() {
        return;
    }

    move_outside(event.modifiers, window, cx);
}

fn move_outside(modifiers: Modifiers, window: &Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let event = MouseMoveEvent {
            position: point(FAR_OUTSIDE, FAR_OUTSIDE),
            pressed_button: None,
            modifiers,
        };

        window.dispatch_event(PlatformInput::MouseMove(event), cx);
    });
}

/// A pointer that stays where it closed a dialog. Nothing under it looks
/// hovered until it moves, as it points at whatever the dialog covered.
#[derive(Debug, Clone, Default)]
pub struct RestingPointer {
    pressed_at: Rc<Cell<Option<Point<Pixels>>>>,
}

impl RestingPointer {
    pub fn rest(&self, window: &Window, cx: &mut App) {
        // Hover is hidden already, and a move would end keyboard focus styles.
        if window.last_input_was_keyboard() {
            return;
        }

        self.pressed_at.set(Some(window.mouse_position()));
        move_outside(window.modifiers(), window, cx);
    }

    /// A press outside a dialog closes it before the button is released, and
    /// the release puts the pointer back.
    pub fn watch(&self) -> impl IntoElement {
        let pressed_at = Rc::clone(&self.pressed_at);
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let pressed = Rc::clone(&pressed_at);
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        pressed.set(None);
                    }
                });

                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && pressed_at.take() == Some(event.position) {
                        move_outside(event.modifiers, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::tooltip::Tooltip;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, TestSupportExt as _, VisualTestContext, div};
    use std::time::Duration;

    struct TestView;

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(hide_tooltips_on_exit())
                .child(div().id("trigger").size(px(50.0)).tooltip(|window, cx| {
                    Tooltip::element(|_, _| div().id("tip").size(px(10.0)).test_support()).build(window, cx)
                }))
        }
    }

    fn hover(cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(10.0), px(10.0)), None, Modifiers::none());
    }

    fn wait_for_tooltip(cx: &VisualTestContext) {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    fn is_shown(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find("tip").is_some()
        })
    }

    #[gpui_kit::test]
    fn a_tooltip_goes_when_the_pointer_leaves_the_window(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| TestView);
        cx.simulate_accessibility_activation();
        hover(cx);
        wait_for_tooltip(cx);
        assert!(is_shown(cx));

        cx.simulate_event(MouseExitEvent::default());
        assert!(!is_shown(cx));

        hover(cx);
        wait_for_tooltip(cx);
        assert!(is_shown(cx), "it comes back with the pointer");
    }

    #[gpui_kit::test]
    fn no_tooltip_appears_after_the_pointer_left(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| TestView);
        cx.simulate_accessibility_activation();
        hover(cx);
        cx.simulate_event(MouseExitEvent::default());
        wait_for_tooltip(cx);
        assert!(!is_shown(cx));
    }

    #[gpui_kit::test]
    fn the_pointer_is_followed_while_a_button_is_held(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| TestView);
        cx.simulate_accessibility_activation();
        hover(cx);
        cx.simulate_event(MouseExitEvent {
            pressed_button: Some(MouseButton::Left),
            ..MouseExitEvent::default()
        });

        let position = cx.update(|window, _| window.mouse_position());
        assert_eq!(position, point(px(10.0), px(10.0)));
    }
}
