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

mod appearance;
mod choice;
mod diagnostics;
mod general;
mod highlighting;
mod language;
mod menu_button;
mod shortcuts;
mod tailing;
mod widgets;

use crate::app::{main_windows, single_window};
use crate::commands::actions::{CloseActiveTab, CloseSettings};
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::registry::SETTINGS_WINDOW_CONTEXT;
use crate::window_frame::draws_window_buttons;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{Settings, SettingsState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Context, DisplayId, Entity, IntoElement, Pixels, Render, Size, TitlebarOptions,
    Window, WindowBounds, WindowKind, WindowOptions, div, point, px, size,
};
use shortcuts::ShortcutsEditor;
use tracing::{debug, info, warn};
use watch_tower_localization::translate;

fn fuzzy_matches(query: &str, terms: &[String]) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    terms.iter().any(|term| {
        let term = term.to_lowercase();
        let mut chars = term.chars();
        query.chars().all(|needle| chars.any(|c| c == needle))
    })
}

struct SettingsWindowHandle {
    window: AnyWindowHandle,
    parent: Option<AnyWindowHandle>,
}

impl gpui_kit::Global for SettingsWindowHandle {}

struct SettingsWindowOpening;

impl gpui_kit::Global for SettingsWindowOpening {}

struct SettingsWindow {
    view: Entity<SettingsView>,
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title_bar = draws_window_buttons(window).then(|| {
            TitleBar::new().child(
                div()
                    .flex_1()
                    .text_center()
                    .text_sm()
                    .font_semibold()
                    .child(translate!("settings-title")),
            )
        });
        let theme = cx.theme();
        v_flex()
            .id("settings-window")
            .key_context(SETTINGS_WINDOW_CONTEXT)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .on_action(|_: &CloseActiveTab, window, _| window.remove_window())
            .children(title_bar)
            .child(div().flex_1().min_h_0().p_4().child(self.view.clone()))
            .child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .justify_between()
                    .items_center()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(translate!("settings-auto-save")),
                    )
                    .child(
                        Button::new("settings-done")
                            .primary()
                            .label(translate!("done"))
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
    }
}

pub fn open_window(cx: &mut App) {
    SettingsView::open_window(cx);
}

#[must_use]
pub fn is_opening(cx: &App) -> bool {
    cx.has_global::<SettingsWindowOpening>()
}

/// Closes the window if it belongs to another main window than the active one.
/// On Linux it is a child of the window it was opened over, so the desktop
/// would bring that one to the front with it.
fn close_if_over_another_window(cx: &mut App) {
    let Some(&SettingsWindowHandle { window, parent }) = cx.try_global::<SettingsWindowHandle>() else {
        return;
    };
    let active = cx.active_window();
    if active.is_none() || active == parent || active != main_windows::most_recent(cx) {
        return;
    }
    if cx.windows().contains(&window)
        && let Err(err) = window.update(cx, |_, window, _| window.remove_window())
    {
        warn!(error = %err, "Failed to close the Settings window");
    }
}

const SETTINGS_WINDOW_SIZE: Size<Pixels> = size(px(850.0), px(580.0));

/// macOS keeps centering the window on the screen.
fn settings_window_bounds(
    parent: Option<(Bounds<Pixels>, Option<DisplayId>)>,
    cx: &App,
) -> (Bounds<Pixels>, Option<DisplayId>) {
    match parent {
        Some((parent, display_id)) if !cfg!(target_os = "macos") => {
            let visible = display_id
                .and_then(|id| cx.find_display(id))
                .map(|display| display.visible_bounds());
            (
                centered_over(parent, SETTINGS_WINDOW_SIZE, visible),
                display_id,
            )
        }
        _ => (Bounds::centered(None, SETTINGS_WINDOW_SIZE, cx), None),
    }
}

fn centered_over(parent: Bounds<Pixels>, size: Size<Pixels>, visible: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let Some(visible) = visible else {
        return Bounds::centered_at(parent.center(), size);
    };
    let size = size.min(&visible.size);
    let centered = Bounds::centered_at(parent.center(), size);
    let x = centered
        .origin
        .x
        .clamp(visible.origin.x, visible.right() - size.width);
    let y = centered
        .origin
        .y
        .clamp(visible.origin.y, visible.bottom() - size.height);
    Bounds::new(point(x, y), size)
}

#[derive(Debug)]
pub struct SettingsView {
    search: Entity<InputState>,
    settings: Entity<SettingsState>,
    _subscription: gpui_kit::Subscription,
}

impl SettingsView {
    fn open_window(cx: &mut App) {
        Self::open_window_over_active(cx, true);
    }

    /// Opens the window over the active one. That window may be busy
    /// dispatching the action that asked for this, and can't be read until it
    /// is done: `retry` lets the opening wait for it once.
    fn open_window_over_active(cx: &mut App, retry: bool) {
        if cfg!(target_os = "linux") {
            close_if_over_another_window(cx);
        }
        if single_window::bring_to_front(
            cx.try_global::<SettingsWindowHandle>()
                .map(|settings| settings.window),
            cx,
        ) {
            debug!("Settings window already open; activating it");
            return;
        }
        if is_opening(cx) {
            debug!("Settings window is still opening");
            return;
        }
        let parent_window = cx.active_window();
        let parent = match parent_window.map(|handle| {
            handle.update(cx, |_, window, cx| {
                (
                    window.bounds(),
                    window.display(cx).map(|display| display.id()),
                )
            })
        }) {
            Some(Ok(parent)) => Some(parent),
            Some(Err(_)) if retry => {
                cx.defer(|cx| Self::open_window_over_active(cx, false));
                return;
            }
            Some(Err(_)) | None => None,
        };
        info!("Opening the Settings window");
        ShortcutRecorder::stop(cx);
        let (bounds, display_id) = settings_window_bounds(parent, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            // On Linux this makes it a child of the window it was opened from,
            // which tells the desktop to place it over that window: Wayland
            // gives the application no say in where its windows go.
            kind: if cfg!(target_os = "linux") {
                WindowKind::Floating
            } else {
                WindowKind::Normal
            },
            window_min_size: Some(size(px(600.0), px(400.0))),
            titlebar: Some(TitlebarOptions {
                title: Some(translate!("settings-title").into()),
                ..Default::default()
            }),
            app_id: Some(watch_tower_platform::APP_ID.to_owned()),
            icon: watch_tower_platform::window_icon(),
            ..Default::default()
        };
        let opening = gpui_kit::open_window(options, cx, |window, cx| {
            let view = Self::build(window, cx);
            let search_focus = gpui_kit::Focusable::focus_handle(view.read(cx).search.read(cx), cx);
            // Focus the search field, so no other control shows a focus ring on open.
            window.defer(cx, move |window, cx| window.focus(&search_focus, cx));
            cx.new(|_| SettingsWindow { view })
        });
        cx.set_global(SettingsWindowOpening);
        cx.spawn(async move |cx| {
            let result = opening.await;
            cx.update(|cx| {
                cx.remove_global::<SettingsWindowOpening>();
                match result {
                    Ok((window, _)) => cx.set_global(SettingsWindowHandle {
                        window,
                        parent: parent_window,
                    }),
                    Err(err) => warn!(error = %err, "Failed to open the Settings window"),
                }
                // The main window may have closed in the meantime.
                main_windows::quit_if_unused(cx);
            });
        })
        .detach();
    }

    fn build(window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(translate!("settings-search")));
            let settings = cx.new(|cx| SettingsState::new(window, cx));
            let target = settings.clone();
            let subscription = cx.subscribe_in(
                &search,
                window,
                move |_, input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let query = input.read(cx).value();
                        target.update(cx, |state, cx| {
                            state.set_query(
                                if query.trim().is_empty() {
                                    ""
                                } else {
                                    "__fuzzy_match__"
                                },
                                window,
                                cx,
                            );
                        });
                        cx.notify();
                    }
                },
            );
            Self {
                search,
                settings,
                _subscription: subscription,
            }
        })
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_string();
        let keywords = |terms: Vec<String>| {
            if fuzzy_matches(&query, &terms) {
                vec!["__fuzzy_match__"]
            } else {
                vec![]
            }
        };

        div()
            .relative()
            .size_full()
            .child(
                Settings::new("watch-tower-settings")
                    .state(&self.settings)
                    .header_style(&div().invisible().style().clone())
                    .sidebar_width(SIDEBAR_WIDTH)
                    .sidebar_size_range(SIDEBAR_WIDTH..SIDEBAR_WIDTH)
                    .page(Self::general_page(&keywords))
                    .page(Self::tailing_page(&keywords))
                    .page(Self::appearance_page(&keywords, cx))
                    .page(Self::language_page(&keywords))
                    .page(Self::highlighting_page(&keywords))
                    .page(ShortcutsEditor::page(&keywords, cx))
                    .page(Self::diagnostics_page(&keywords)),
            )
            // The sidebar's own search field can't do fuzzy, localized matching,
            // so this field covers it exactly: same inset as the sidebar header,
            // same width as the navigation items.
            .child(
                div()
                    .absolute()
                    .top(SIDEBAR_INSET)
                    .left(SIDEBAR_INSET)
                    .w(SIDEBAR_WIDTH - SIDEBAR_INSET * 2.0)
                    .child(Input::new(&self.search).prefix(Icon::new(IconName::Search).small())),
            )
    }
}

const SIDEBAR_WIDTH: Pixels = px(200.0);
const SIDEBAR_INSET: Pixels = px(12.0);

pub fn page_header_style() -> gpui_kit::StyleRefinement {
    div()
        .pt_0()
        .pb_3()
        .text_lg()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .style()
        .clone()
}

#[cfg(test)]
mod search_tests {
    use super::fuzzy_matches;

    #[test]
    fn matches_localized_terms_fuzzily_and_case_insensitively() {
        let terms = vec!["Color Theme".to_string(), "Follow tail".to_string()];
        assert!(fuzzy_matches("", &terms));
        assert!(fuzzy_matches("clr theme", &terms));
        assert!(fuzzy_matches("FOLLOW", &terms));
        assert!(!fuzzy_matches("xyz", &terms));
    }
}

#[cfg(test)]
mod placement_tests {
    use super::centered_over;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn opens_centered_over_the_parent_window() {
        let parent = Bounds::new(point(px(1000.0), px(200.0)), size(px(1200.0), px(800.0)));
        let visible = Bounds::new(point(px(0.0), px(0.0)), size(px(3840.0), px(2160.0)));
        let bounds = centered_over(parent, size(px(850.0), px(580.0)), Some(visible));
        assert_eq!(bounds.center(), parent.center());
        assert_eq!(bounds.size, size(px(850.0), px(580.0)));
    }

    #[test]
    fn stays_on_the_display_when_the_parent_hangs_off_it() {
        let parent = Bounds::new(point(px(-300.0), px(-100.0)), size(px(600.0), px(400.0)));
        let visible = Bounds::new(point(px(0.0), px(30.0)), size(px(1920.0), px(1050.0)));
        let bounds = centered_over(parent, size(px(850.0), px(580.0)), Some(visible));
        assert_eq!(bounds.origin, point(px(0.0), px(30.0)));
    }

    #[test]
    fn shrinks_to_fit_a_small_display() {
        let parent = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(500.0)));
        let visible = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(500.0)));
        let bounds = centered_over(parent, size(px(850.0), px(580.0)), Some(visible));
        assert_eq!(bounds, visible);
    }
}
