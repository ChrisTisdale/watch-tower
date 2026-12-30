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

use crate::press_focus::{button_focus, focus_on_press};
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, FocusHandle, SharedString, Window};

type MenuBuilder = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

#[must_use]
pub fn choice_item(label: impl Into<SharedString>, current: bool) -> PopupMenuItem {
    // Not `checked`: on macOS that gives the item a yes or no value, and
    // `VoiceOver` stops at it.
    let item = PopupMenuItem::new(label);
    if current {
        item.icon(IconName::Check)
    } else {
        item
    }
}

#[derive(IntoElement)]
pub struct MenuButton {
    button: Button,
    anchor: Anchor,
    menu: MenuBuilder,
    focus: Option<FocusHandle>,
}

impl MenuButton {
    pub fn new(
        button: Button,
        anchor: Anchor,
        menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        Self {
            button,
            anchor,
            menu: Box::new(menu),
            focus: None,
        }
    }

    /// Uses `focus` for the button, so that it can be focused from elsewhere.
    #[must_use]
    pub fn with_focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }
}

impl RenderOnce for MenuButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus_handle = self
            .focus
            .unwrap_or_else(|| button_focus(&mut self.button, window, cx));

        let button = self.button.track_focus(&focus_handle);
        focus_on_press(focus_handle).child(button.dropdown_menu_with_anchor(self.anchor, self.menu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, TestAppContext, div, point, px};
    use std::cell::Cell;
    use std::rc::Rc;

    struct TestView {
        section: FocusHandle,
        chosen: Rc<Cell<bool>>,
    }

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let chosen = Rc::clone(&self.chosen);
            div()
                .size_full()
                .child(
                    div()
                        .id("section")
                        .track_focus(&self.section)
                        .w(px(100.0))
                        .h(px(30.0)),
                )
                .child(MenuButton::new(
                    Button::new("menu").label("Menu").w(px(100.0)).h(px(30.0)),
                    Anchor::TopLeft,
                    move |menu, _, _| {
                        let chosen = Rc::clone(&chosen);
                        menu.item(PopupMenuItem::new("Item").on_click(move |_, _, _| chosen.set(true)))
                    },
                ))
        }
    }

    #[gpui_kit::test]
    fn choosing_with_the_keyboard_focuses_the_button(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let chosen = Rc::new(Cell::new(false));
        let (view, cx) = cx.add_window_view(|_, cx| TestView {
            section: cx.focus_handle(),
            chosen: Rc::clone(&chosen),
        });

        cx.simulate_accessibility_activation();
        let section = cx.update(|_, cx| view.read(cx).section.clone());
        cx.simulate_click(point(px(10.0), px(10.0)), Modifiers::default());
        assert!(cx.update(|window, _| section.is_focused(window)));

        cx.simulate_click(point(px(10.0), px(40.0)), Modifiers::default());
        cx.simulate_keystrokes("down enter");

        assert!(chosen.get(), "the item was chosen");
        assert!(
            cx.update(|window, cx| window.focused(cx).is_some() && !section.is_focused(window)),
            "the focus is on the button, not back on the section"
        );

        chosen.set(false);
        cx.simulate_keystrokes("enter down enter");
        assert!(chosen.get(), "the focused button opens the menu again");
    }
}
