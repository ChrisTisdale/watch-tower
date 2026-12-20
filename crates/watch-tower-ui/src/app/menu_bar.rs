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
//!
//! macOS asks which items have a handler as a menu opens and grays out the
//! rest. Here the window asks after each frame it draws, because the handlers
//! depend on what has the focus and on what the frame rendered.

use crate::commands::actions::ActivateWindow;
use crate::commands::menus::MenuRevision;
use crate::style::MENU_BAR_HEIGHT;
use crate::window_frame::{TitleBarSide, menu_bar_is_title_bar, window_buttons, window_drag_region};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{ActiveTheme as _, GlobalState, h_flex, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, OwnedMenuItem,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};
use std::collections::HashSet;

/// The key context of an open menu, which has the focus while it is open.
const OPEN_MENU_CONTEXT: &str = "PopupMenu";

pub struct MenuBar {
    window: AnyWindowHandle,
    menus: Entity<AppMenuBar>,
    /// The names of the actions nothing would handle, shown grayed out.
    unavailable: HashSet<&'static str>,
    _revision_subscription: Subscription,
}

impl MenuBar {
    pub fn new(window: AnyWindowHandle, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            window,
            menus: AppMenuBar::new(cx),
            unavailable: HashSet::new(),
            _revision_subscription: cx.observe_global::<MenuRevision>(|this: &mut Self, cx| this.reload(cx)),
        })
    }

    /// Grays out the items that would do nothing with the current focus.
    fn refresh_availability(&mut self, window: &Window, cx: &mut Context<Self>) {
        // An open menu has the focus itself, but its items act on what had it
        // before. Reloading would also close it.
        if window
            .context_stack()
            .iter()
            .any(|context| context.contains(OPEN_MENU_CONTEXT))
        {
            return;
        }
        let unavailable = GlobalState::global(cx)
            .app_menus()
            .iter()
            .flat_map(|menu| &menu.items)
            .filter_map(|item| match item {
                OwnedMenuItem::Action { action, .. } => Some(action),
                _ => None,
            })
            .filter(|action| !window.is_action_available(action.as_ref(), cx))
            .map(|action| action.name())
            .collect();
        if self.unavailable != unavailable {
            self.unavailable = unavailable;
            self.reload(cx);
        }
    }

    fn reload(&self, cx: &mut Context<Self>) {
        let mut menus = GlobalState::global(cx).app_menus().to_vec();
        for item in menus.iter_mut().flat_map(|menu| &mut menu.items) {
            if let OwnedMenuItem::Action {
                action,
                disabled,
                checked,
                ..
            } = item
            {
                *disabled = self.unavailable.contains(action.name());
                *checked = action
                    .as_any()
                    .downcast_ref::<ActivateWindow>()
                    .is_some_and(|action| action.window == self.window);
            }
        }
        GlobalState::global_mut(cx).set_app_menus(menus);
        self.menus.update(cx, AppMenuBar::reload);
    }
}

impl Render for MenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Deferred until this frame is the one on screen.
        cx.defer_in(window, |this, window, cx| {
            this.refresh_availability(window, cx);
        });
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::actions::{About, CopySelection, JumpToTop};
    use crate::commands::menus;
    use gpui_kit::{
        FocusHandle, Menu, MenuItem, Modifiers, TestAppContext, VisualContext as _, VisualTestContext, point,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct TestView {
        bar: Entity<MenuBar>,
        log: FocusHandle,
        other: FocusHandle,
        /// How many times About was chosen.
        abouts: Rc<Cell<usize>>,
    }

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_action({
                    let abouts = Rc::clone(&self.abouts);
                    move |_: &About, _, _| abouts.set(abouts.get() + 1)
                })
                .child(self.bar.clone())
                .child(
                    div()
                        .id("log")
                        .track_focus(&self.log)
                        .on_action(|_: &CopySelection, _, _| {}),
                )
                .child(div().id("other").track_focus(&self.other))
        }
    }

    fn is_disabled(name: &str, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| {
            GlobalState::global(cx)
                .app_menus()
                .iter()
                .flat_map(|menu| &menu.items)
                .find_map(|item| match item {
                    OwnedMenuItem::Action {
                        action, disabled, ..
                    } if action.name() == name => Some(*disabled),
                    _ => None,
                })
                .expect("the action is in a menu")
        })
    }

    fn focus(handle: &FocusHandle, cx: &mut VisualTestContext) {
        cx.update(|window, cx| handle.focus(window, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn items_nothing_handles_are_disabled(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            menus::rebuild(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| TestView {
            bar: MenuBar::new(window.window_handle(), cx),
            log: cx.focus_handle(),
            other: cx.focus_handle(),
            abouts: Rc::default(),
        });
        let (log, other) = view.read_with(cx, |view, _| (view.log.clone(), view.other.clone()));
        let copy = gpui_kit::Action::name(&CopySelection);

        focus(&other, cx);
        assert!(is_disabled(copy, cx), "nothing focused copies");
        assert!(!is_disabled(gpui_kit::Action::name(&About), cx));

        focus(&log, cx);
        assert!(!is_disabled(copy, cx), "the focused log copies");
        assert!(is_disabled(gpui_kit::Action::name(&JumpToTop), cx));

        cx.update(|_, cx| menus::rebuild(cx));
        assert!(
            is_disabled(gpui_kit::Action::name(&JumpToTop), cx),
            "a rebuild keeps the items disabled"
        );

        // Any menu title will do: an open menu takes the focus.
        cx.simulate_click(point(px(16.0), px(16.0)), Modifiers::default());
        cx.run_until_parked();
        assert!(
            !cx.update(|window, _| log.is_focused(window)),
            "a menu is open"
        );
        assert!(!is_disabled(copy, cx), "an open menu acts on the log");

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.update(|window, _| log.is_focused(window)));
        assert!(!is_disabled(copy, cx));
    }

    #[gpui_kit::test]
    fn each_menu_bar_marks_its_own_window(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let windows = [(); 2].map(|()| cx.add_empty_window().window_handle());
        cx.update(|cx| {
            let items = windows.map(|window| MenuItem::action("app.log", ActivateWindow { window }));
            let menu = Menu::new("Window").items(items);
            GlobalState::global_mut(cx).set_app_menus(vec![menu.owned()]);
            for window in windows {
                // A new bar shows the menus as they are, until it reloads.
                MenuBar::new(window, cx).update(cx, |bar, cx| bar.reload(cx));
                let marked: Vec<AnyWindowHandle> = GlobalState::global(cx).app_menus()[0]
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        OwnedMenuItem::Action {
                            action,
                            checked: true,
                            ..
                        } => action.as_any().downcast_ref::<ActivateWindow>(),
                        _ => None,
                    })
                    .map(|action| action.window)
                    .collect();
                assert_eq!(marked, [window]);
            }
        });
    }

    #[gpui_kit::test]
    fn every_menu_names_its_items_and_choosing_one_runs_it(cx: &mut TestAppContext) {
        use gpui_kit::Role;
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        cx.update(|cx| {
            gpui_kit::init(cx);
            menus::rebuild(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| TestView {
            bar: MenuBar::new(window.window_handle(), cx),
            log: cx.focus_handle(),
            other: cx.focus_handle(),
            abouts: Rc::default(),
        });
        let log = view.read_with(cx, |view, _| view.log.clone());
        focus(&log, cx);
        let titles = cx.update(|window, cx| {
            crate::test_support::assert_controls_are_named(window, cx);
            window.find_all("menu")
        });
        assert!(titles.len() >= 5, "the menus: {titles:?}");
        let about = watch_tower_localization::translate!("about-title");
        let open_menu = |cx: &mut VisualTestContext, title: &gpui_kit::test::ElementSnapshot| {
            cx.simulate_click(title.bounds().center(), Modifiers::default());
            cx.run_until_parked();
        };
        let mut about_menu = None;
        for title in &titles {
            open_menu(cx, title);
            let items = cx.update(|window, cx| {
                crate::test_support::assert_controls_are_named(window, cx);
                window.find_all_by_role(Role::MenuItem).len()
            });
            assert!(items > 0, "{:?} opens and lists its items", title.label());
            if cx.update(|window, _| window.try_find_by_label(&about).is_some()) {
                about_menu.get_or_insert(title);
            }
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        }

        open_menu(cx, about_menu.expect("a menu has About"));
        let item = cx.update(|window, _| window.find_by_label(&about));
        cx.simulate_click(item.bounds().center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |view, _| view.abouts.get()), 1);
        assert!(
            cx.update(|window, _| window.try_find_by_label(&about).is_none()),
            "choosing closes the menu"
        );
    }
}
