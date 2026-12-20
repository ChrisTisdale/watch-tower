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

//! The parts of the window that stand in for a system title bar: where the
//! window can be moved from, and its minimize, maximize and close buttons.
//!
//! macOS hides its title bar and draws only its window buttons, over the tab
//! strip. Some Linux desktops, GNOME among them, draw no title bar
//! at all and leave it to the application; there the window's menu bar draws
//! the buttons, in the order the desktop sets, and moves the window. Everywhere
//! else the system draws the title bar and none of this applies.

use crate::app::main_windows;
use crate::style::{TAB_STRIP_IS_TITLE_BAR, WINDOW_HAS_MENU_BAR};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, InteractiveElementExt as _, Sizable as _, h_flex, window_paddings,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Decorations, Div, MAX_BUTTONS_PER_SIDE, MouseButton, MouseMoveEvent, Pixels, Role,
    Stateful, TestSupportExt as _, Window, WindowButton, WindowButtonLayout, div, px,
};
use std::cell::Cell;
use watch_tower_localization::translate;

/// How far a bar may sit from the window's edge and still count as touching it.
const EDGE_TOLERANCE: Pixels = px(2.0);
const BUTTON_SLOT_WIDTH: Pixels = px(32.0);
const BUTTON_SIZE: Pixels = px(24.0);
const BUTTON_GROUP_PADDING: Pixels = px(4.0);

/// The buttons a desktop that doesn't say gets, as most Linux desktops set them.
const DEFAULT_LAYOUT: WindowButtonLayout = WindowButtonLayout {
    left: [None; MAX_BUTTONS_PER_SIDE],
    right: [
        Some(WindowButton::Minimize),
        Some(WindowButton::Maximize),
        Some(WindowButton::Close),
    ],
};

thread_local! {
    /// Whether the left button went down on a drag region and the window
    /// hasn't started moving yet. It lives outside the element because a
    /// press re-renders the window, and the rebuilt element must still see it.
    static DRAG_PRESSED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleBarSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopCorners {
    pub left: bool,
    pub right: bool,
}

impl TopCorners {
    /// The corners a bar laid out at `bounds` reaches. A bar that hasn't been
    /// laid out yet is taken to reach both, so the buttons don't appear a
    /// frame late.
    #[must_use]
    pub fn of(bounds: Option<Bounds<Pixels>>, window: &Window) -> Self {
        let Some(bounds) = bounds else {
            return Self {
                left: true,
                right: true,
            };
        };
        let frame = window_paddings(window);
        let at_top = bounds.origin.y <= frame.top + EDGE_TOLERANCE;
        let width = window.viewport_size().width;
        Self {
            left: at_top && bounds.origin.x <= frame.left + EDGE_TOLERANCE,
            right: at_top && bounds.right() >= width - frame.right - EDGE_TOLERANCE,
        }
    }
}

pub struct CornerButtons {
    /// The corners the bar reaches, which it rounds to match the window.
    pub corners: TopCorners,
    pub left: Option<AnyElement>,
    pub right: Option<AnyElement>,
}

impl CornerButtons {
    /// The buttons for a bar laid out at `bounds`: those of each top corner
    /// it reaches, where the application draws them.
    #[must_use]
    pub fn of(bounds: Option<Bounds<Pixels>>, window: &Window, cx: &App) -> Self {
        let corners = TopCorners::of(bounds, window);
        Self {
            corners,
            left: corners
                .left
                .then(|| window_buttons(TitleBarSide::Left, window, cx))
                .flatten(),
            right: corners
                .right
                .then(|| window_buttons(TitleBarSide::Right, window, cx))
                .flatten(),
        }
    }
}

/// Closes `window` when the system asks to, such as from its close button, if
/// `may_close` agrees.
pub fn close_when_asked(window: &Window, cx: &App, may_close: impl Fn(&mut Window, &mut App) -> bool + 'static) {
    window.on_window_should_close(cx, move |window, cx| {
        if may_close(window, cx) {
            window.remove_window();
        }
        // The window is removed here instead of letting the system close it:
        // a window the system closes reports losing focus once GPUI has
        // already removed it, and GPUI logs that as an error.
        false
    });
}

/// Whether the application draws the title bar of `window`, because the
/// desktop left it to the application.
#[must_use]
pub fn draws_window_buttons(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

#[must_use]
pub fn menu_bar_is_title_bar(window: &Window) -> bool {
    WINDOW_HAS_MENU_BAR && draws_window_buttons(window)
}

#[must_use]
pub fn tab_strip_is_title_bar(window: &Window) -> bool {
    TAB_STRIP_IS_TITLE_BAR || (draws_window_buttons(window) && !WINDOW_HAS_MENU_BAR)
}

/// Makes `element` act as the title bar where the tab strip stands in for it:
/// dragging moves the window, and a double click maximizes it. Where the
/// application draws the title bar, a right click opens the window menu.
#[must_use]
pub fn window_drag_region(element: Stateful<Div>) -> Stateful<Div> {
    element
        .on_double_click(|_, window, _| {
            if TAB_STRIP_IS_TITLE_BAR {
                window.titlebar_double_click();
            } else if draws_window_buttons(window) {
                window.zoom_window();
            }
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            let is_title_bar = tab_strip_is_title_bar(window) || menu_bar_is_title_bar(window);
            DRAG_PRESSED.set(is_title_bar && !window.default_prevented());
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            if draws_window_buttons(window) && window.window_controls().window_menu {
                window.show_window_menu(event.position);
            }
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| DRAG_PRESSED.set(false))
        .on_mouse_move(|event: &MouseMoveEvent, window, _| {
            if event.pressed_button != Some(MouseButton::Left) {
                DRAG_PRESSED.set(false);
            } else if DRAG_PRESSED.replace(false) {
                window.start_window_move();
            }
        })
}

/// The window buttons the desktop puts on `side` of the title bar, or `None`
/// where the application doesn't draw them or the desktop puts none there.
#[must_use]
pub fn window_buttons(side: TitleBarSide, window: &Window, cx: &App) -> Option<AnyElement> {
    if !draws_window_buttons(window) {
        return None;
    }
    let layout = cx.button_layout().unwrap_or(DEFAULT_LAYOUT);
    let buttons = match side {
        TitleBarSide::Left => layout.left,
        TitleBarSide::Right => layout.right,
    };
    let supported = window.window_controls();
    let buttons: Vec<WindowButton> = buttons
        .into_iter()
        .flatten()
        .filter(|button| match button {
            WindowButton::Minimize => supported.minimize,
            WindowButton::Maximize => supported.maximize,
            WindowButton::Close => true,
        })
        .collect();
    if buttons.is_empty() {
        return None;
    }
    let maximized = window.is_maximized();
    Some(
        h_flex()
            .h_full()
            .flex_shrink_0()
            .px(BUTTON_GROUP_PADDING)
            .children(
                buttons
                    .into_iter()
                    .map(|button| window_button(button, maximized, cx)),
            )
            .into_any_element(),
    )
}

/// One round window button, drawn the way GNOME draws its own.
fn window_button(button: WindowButton, maximized: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (id, icon) = match button {
        WindowButton::Minimize => ("window-minimize", IconName::WindowMinimize),
        WindowButton::Maximize if maximized => ("window-restore", IconName::WindowRestore),
        WindowButton::Maximize => ("window-maximize", IconName::WindowMaximize),
        WindowButton::Close => ("window-close", IconName::WindowClose),
    };
    // The names the window menu gives the same commands.
    let name = match button {
        WindowButton::Minimize => translate!("menu-minimize-window"),
        WindowButton::Maximize => translate!("menu-maximize-window"),
        WindowButton::Close => translate!("menu-close-window"),
    };
    let hover = theme.secondary_hover;
    let active = theme.secondary_active;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .h_full()
        .w(BUTTON_SLOT_WIDTH)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .group(id)
        // The press is the button's: it must not move the window.
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match button {
                WindowButton::Minimize => window.minimize_window(),
                WindowButton::Maximize => window.zoom_window(),
                WindowButton::Close => {
                    // The window is still handling the click.
                    let handle = window.window_handle();
                    cx.defer(move |cx| main_windows::close(handle, cx));
                }
            }
        })
        .child(
            div()
                .id("circle")
                .size(BUTTON_SIZE)
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .group_hover(id, move |style| style.bg(hover))
                .group_active(id, move |style| style.bg(active))
                .child(Icon::new(icon).xsmall()),
        )
        .test_support()
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{Context, Render, TestAppContext, Tiling, VisualTestContext};

    /// A bar that draws the window buttons of both top corners.
    struct TitleBar;

    impl Render for TitleBar {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .justify_between()
                .children(window_buttons(TitleBarSide::Left, window, cx))
                .children(window_buttons(TitleBarSide::Right, window, cx))
        }
    }

    fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| TitleBar);
        cx.run_until_parked();
        cx
    }

    fn draw_window_buttons(cx: &mut VisualTestContext) {
        let handle = cx.update(|window, _| window.window_handle());
        cx.simulate_window_decorations_change(
            handle,
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        cx.run_until_parked();
    }

    /// The window buttons drawn, left to right, by accessible name.
    fn buttons(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::Button)
                .iter()
                .filter_map(|button| button.label().map(str::to_owned))
                .collect()
        })
    }

    #[gpui_kit::test]
    fn the_system_title_bar_leaves_no_buttons_to_draw(cx: &mut TestAppContext) {
        let cx = open(cx);
        assert!(!cx.update(|window, _| draws_window_buttons(window)));
        assert_eq!(buttons(cx), Vec::<String>::new());
    }

    #[gpui_kit::test]
    fn a_window_without_a_title_bar_draws_named_buttons_on_the_right(cx: &mut TestAppContext) {
        let cx = open(cx);
        draw_window_buttons(cx);
        assert!(cx.update(|window, _| draws_window_buttons(window)));
        assert_eq!(
            buttons(cx),
            [
                translate!("menu-minimize-window"),
                translate!("menu-maximize-window"),
                translate!("menu-close-window"),
            ]
        );
        assert_eq!(cx.update(crate::test_support::assert_controls_are_named), 3);
        let sides = cx.update(|window, cx| {
            (
                window_buttons(TitleBarSide::Left, window, cx).is_some(),
                window_buttons(TitleBarSide::Right, window, cx).is_some(),
            )
        });
        assert_eq!(sides, (false, true), "all on the right");
    }

    #[gpui_kit::test]
    fn the_close_button_closes_the_window(cx: &mut TestAppContext) {
        let cx = open(cx);
        draw_window_buttons(cx);
        let handle = cx.update(|window, _| window.window_handle());
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("window-close", cx);
        });
        cx.run_until_parked();
        // The window is gone, so ask the app rather than the window.
        assert!(!cx.cx.update(|cx| cx.windows().contains(&handle)));
    }

    #[gpui_kit::test]
    fn a_bar_not_yet_laid_out_reaches_both_corners(cx: &mut TestAppContext) {
        let cx = open(cx);
        let corners = cx.update(|window, _| TopCorners::of(None, window));
        assert_eq!(
            corners,
            TopCorners {
                left: true,
                right: true
            }
        );
    }

    #[test]
    fn the_default_layout_puts_every_button_on_the_right() {
        assert_eq!(DEFAULT_LAYOUT.left, [None; MAX_BUTTONS_PER_SIDE]);
        assert_eq!(
            DEFAULT_LAYOUT.right,
            [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close)
            ]
        );
    }
}
