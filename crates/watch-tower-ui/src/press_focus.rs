/*
 * watch-tower
 * Copyright (C) 2026 Chris Tisdale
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

//! Moving the focus to a control when it is pressed.
//!
//! A pressed [`Button`] leaves the focus where it was. That is wrong for a
//! control the keyboard is used with next: the focus, and the keys pressed
//! after it, would go to whatever was clicked before it.

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, FocusHandle, IntoElement, MouseButton, Window, div};

/// A container that focuses `target` when it is pressed, unless the focus is
/// already inside it.
///
/// The focus moves before the press reaches the content, so a popup opened by
/// the press gives the focus back to `target` when it closes.
#[must_use]
pub fn focus_on_press(target: FocusHandle) -> Div {
    div().capture_any_mouse_down(move |event, window, cx| {
        if event.button == MouseButton::Left && !target.contains_focused(window, cx) {
            target.focus(window, cx);
        }
    })
}

/// The focus handle kept for `button` between frames, for use with
/// [`focus_on_press`].
pub fn button_focus(button: &mut Button, window: &mut Window, cx: &mut App) -> FocusHandle {
    let id = button
        .interactivity()
        .element_id
        .clone()
        .unwrap_or_else(|| "button".into());
    window
        .use_keyed_state(
            ElementId::NamedChild(id.into(), "press-focus".into()),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone()
}

/// A [`Button`] that takes the focus when it is pressed.
#[derive(IntoElement)]
pub struct FocusButton(Button);

impl FocusButton {
    #[must_use]
    pub const fn new(button: Button) -> Self {
        Self(button)
    }
}

impl RenderOnce for FocusButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus_handle = button_focus(&mut self.0, window, cx);
        let button = self.0.track_focus(&focus_handle);
        focus_on_press(focus_handle).child(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::color_picker::{ColorPicker, ColorPickerState};
    use gpui_kit::{Context, Entity, Focusable as _, Modifiers, Render, TestAppContext, point, px};

    /// A focusable section above a button and a color picker, as in the
    /// Settings window.
    struct TestView {
        section: FocusHandle,
        picker: Entity<ColorPickerState>,
    }

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let row = || div().w(px(100.0)).h(px(30.0));
            div()
                .size_full()
                .child(row().id("section").track_focus(&self.section))
                .child(row().child(FocusButton::new(
                    Button::new("button").label("Button").size_full(),
                )))
                .child(row().child(focus_on_press(self.picker.focus_handle(cx)).child(ColorPicker::new(&self.picker))))
        }
    }

    #[gpui_kit::test]
    fn a_pressed_button_takes_the_focus(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| TestView {
            section: cx.focus_handle(),
            picker: cx.new(|cx| ColorPickerState::new(window, cx)),
        });
        let section = cx.update(|_, cx| view.read(cx).section.clone());
        cx.simulate_click(point(px(10.0), px(10.0)), Modifiers::default());
        assert!(cx.update(|window, _| section.is_focused(window)));

        cx.simulate_click(point(px(10.0), px(40.0)), Modifiers::default());

        assert!(cx.update(|window, cx| window.focused(cx).is_some() && !section.is_focused(window)));
    }

    #[gpui_kit::test]
    fn closing_a_color_picker_focuses_it(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| TestView {
            section: cx.focus_handle(),
            picker: cx.new(|cx| ColorPickerState::new(window, cx)),
        });
        let picker = cx.update(|_, cx| view.read(cx).picker.clone());
        cx.simulate_click(point(px(10.0), px(10.0)), Modifiers::default());

        cx.simulate_click(point(px(10.0), px(70.0)), Modifiers::default());
        assert!(
            cx.update(|_, cx| picker.read(cx).is_open()),
            "the press opens the picker"
        );
        cx.simulate_keystrokes("escape");

        assert!(cx.update(|_, cx| !picker.read(cx).is_open()));
        assert!(cx.update(|window, cx| picker.focus_handle(cx).is_focused(window)));
    }
}
