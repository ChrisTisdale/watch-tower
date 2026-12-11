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

//! The menu bar along the top of the window, on Windows and Linux, where no
//! system menu bar shows the application's menus. Where the desktop leaves
//! the title bar to the application, it is the title bar too: it carries the
//! window buttons and moves the window from its empty space.

use crate::commands::menus::MenuRevision;
use crate::style::MENU_BAR_HEIGHT;
use crate::window_frame::{TitleBarSide, menu_bar_is_title_bar, window_buttons, window_drag_region};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{ActiveTheme as _, h_flex, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    Subscription, Window, div, px,
};

/// A window's menu bar, kept in step with the application's menus.
pub struct MenuBar {
    menus: Entity<AppMenuBar>,
    _revision_subscription: Subscription,
}

impl MenuBar {
    pub fn new<V: 'static>(cx: &mut Context<V>) -> Self {
        let menus = AppMenuBar::new(cx);
        let reload = menus.clone();
        let revision_subscription = cx.observe_global::<MenuRevision>(move |_, cx| {
            reload.update(cx, AppMenuBar::reload);
        });
        Self {
            menus,
            _revision_subscription: revision_subscription,
        }
    }

    pub fn render(&self, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let is_title_bar = menu_bar_is_title_bar(window);
        let radii = window_corner_radii(window, cx);
        h_flex()
            .id("menu-bar")
            .w_full()
            .h(MENU_BAR_HEIGHT)
            .flex_shrink_0()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .when(is_title_bar, |bar| {
                bar.rounded_tl(radii.top_left).rounded_tr(radii.top_right)
            })
            .children(window_buttons(TitleBarSide::Left, window, cx))
            .child(
                div()
                    .h_full()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .py(px(2.0))
                    .child(self.menus.clone()),
            )
            .child(window_drag_region(
                div().id("menu-bar-drag").h_full().flex_1(),
            ))
            .children(window_buttons(TitleBarSide::Right, window, cx))
            .into_any_element()
    }
}
