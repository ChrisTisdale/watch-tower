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

//! The Settings window: a sidebar of pages, a fuzzy search over every
//! setting, and a footer with Done. Each page lives in its own module.

mod appearance;
mod choice;
mod diagnostics;
mod highlighting;
mod language;
mod shortcuts;
mod tailing;
mod widgets;

use crate::commands::actions::{CloseActiveTab, CloseSettings};
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::registry::SETTINGS_WINDOW_CONTEXT;
use crate::state::AppState;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{Settings, SettingsState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Context, Entity, IntoElement, Render, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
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

/// The open Settings window, so a second request brings it forward.
struct SettingsWindowHandle(AnyWindowHandle);

impl gpui_kit::Global for SettingsWindowHandle {}

/// Set while the Settings window is opening, which happens asynchronously,
/// so a second request meanwhile doesn't open another window.
struct SettingsWindowOpening;

impl gpui_kit::Global for SettingsWindowOpening {}

/// The Settings window's root: the settings, and a footer with Done.
struct SettingsWindow {
    view: Entity<SettingsView>,
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id("settings-window")
            .key_context(SETTINGS_WINDOW_CONTEXT)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            // Esc, Cmd/Ctrl+W and Done close the window.
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .on_action(|_: &CloseActiveTab, window, _| window.remove_window())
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

/// Opens Settings in its own window, or brings it to the front if it is
/// already open.
pub fn open_window(cx: &mut App) {
    SettingsView::open_window(cx);
}

#[derive(Debug)]
pub struct SettingsView {
    search: Entity<InputState>,
    settings: Entity<SettingsState>,
    _subscription: gpui_kit::Subscription,
}

impl SettingsView {
    /// Opens Settings in its own window, or brings it to the front if it is
    /// already open. Changes apply to the main window as they are made.
    fn open_window(cx: &mut App) {
        if crate::app::single_window::bring_to_front(cx.try_global::<SettingsWindowHandle>().map(|h| h.0), cx) {
            debug!("Settings window already open; activating it");
            return;
        }
        if cx.has_global::<SettingsWindowOpening>() {
            debug!("Settings window is still opening");
            return;
        }
        info!("Opening the Settings window");
        ShortcutRecorder::stop(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(850.0), px(580.0)),
                cx,
            ))),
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
                    Ok((handle, _)) => cx.set_global(SettingsWindowHandle(handle)),
                    Err(err) => warn!(error = %err, "Failed to open the Settings window"),
                }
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

        let theme_override = AppState::config(cx).appearance.theme.theme_override;
        div()
            .relative()
            .size_full()
            .child(
                Settings::new("watch-tower-settings")
                    .state(&self.settings)
                    .header_style(&div().invisible().style().clone())
                    .sidebar_width(SIDEBAR_WIDTH)
                    .sidebar_size_range(SIDEBAR_WIDTH..SIDEBAR_WIDTH)
                    .page(Self::tailing_page(&keywords))
                    .page(Self::appearance_page(&keywords, theme_override))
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

/// Width of the settings sidebar.
const SIDEBAR_WIDTH: gpui_kit::Pixels = px(200.0);
/// Padding of the settings sidebar's header and navigation list.
const SIDEBAR_INSET: gpui_kit::Pixels = px(12.0);

/// Style of each settings page header: a larger semibold title over a rule.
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
