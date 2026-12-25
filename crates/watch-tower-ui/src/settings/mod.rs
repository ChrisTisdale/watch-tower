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
mod number_stepper;
mod searchable_dropdown;
mod shortcuts;
mod tailing;
mod widgets;

use crate::app::{main_windows, single_window};
use crate::commands::actions::{CloseActiveTab, CloseSettings};
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::registry::SETTINGS_WINDOW_CONTEXT;
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::pointer_exit;
use crate::window_frame::draws_window_buttons;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{Settings, SettingsState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, DisplayId, Entity, Pixels, Size, TitlebarOptions, Window, WindowBounds, WindowKind,
    WindowOptions, div, point, px, size,
};
use shortcuts::ShortcutsEditor;
use tracing::{debug, warn};
use watch_tower_config::error_field;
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
                            .text_color(ensure_contrast(
                                theme.muted_foreground,
                                theme.background,
                                MIN_TEXT_CONTRAST,
                            ))
                            .child(translate!("settings-auto-save")),
                    )
                    .child(
                        Button::new("settings-done")
                            .primary()
                            .text_color(ensure_contrast(
                                theme.button_primary_foreground,
                                theme.button_primary,
                                MIN_TEXT_CONTRAST,
                            ))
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
        debug!(
            error = error_field(&*err),
            "Couldn't close the Settings window"
        );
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
        debug!("Opening the Settings window");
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
            crate::window_frame::close_when_asked(window, cx, |_, _| true);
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
                    Err(err) => warn!(
                        error = error_field(&*err),
                        "Couldn't open the Settings window"
                    ),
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
            .child(pointer_exit::hide_tooltips_on_exit())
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
                    .page(Self::diagnostics_page(&keywords, cx)),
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

#[cfg(test)]
mod window_tests {
    use super::*;
    use crate::commands::accelerator::ShortcutOs;
    use crate::commands::conflicts::{BlockReason, Warning};
    use crate::commands::recorder::Feedback;
    use crate::session_state::SessionStore;
    use crate::state::AppState;
    use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{ElementId, Modifiers, Role, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};

    const MENU_BUTTON: &str = "watch_tower_ui::settings::menu_button::MenuButton";

    fn open_settings<'a>(cx: &'a mut TestAppContext, state_dir: &std::path::Path) -> &'a mut VisualTestContext {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(state_dir));
            AppState::update(cx, crate::state::Changed::THEME, |config| {
                config.appearance.theme.mode = watch_tower_config::ThemeSource::System;
            });
            SessionStore::init_in(state_dir.to_path_buf(), cx);
            crate::theme::load_bundled_themes(cx);
            ShortcutRecorder::init(cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = SettingsView::build(window, cx);
            let settings = cx.new(|_| SettingsWindow { view });
            gpui_kit::component::Root::new(settings, window, cx)
        });
        cx.run_until_parked();
        cx
    }

    fn snapshot(cx: &mut VisualTestContext) -> Vec<ElementSnapshot> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.elements()
        })
    }

    /// The settings as written out, to compare.
    fn config(cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| format!("{:?}", AppState::config(cx)))
    }

    fn click_at(cx: &mut VisualTestContext, element: &ElementSnapshot) {
        cx.simulate_click(element.bounds().center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn by_label(cx: &mut VisualTestContext, role: Role, label: &str) -> ElementSnapshot {
        snapshot(cx)
            .into_iter()
            .find(|element| element.role() == Some(role) && element.label() == Some(label))
            .unwrap_or_else(|| panic!("no {role:?} labelled {label:?}"))
    }

    fn page_names(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::TreeItem)
                .iter()
                .filter(|item| item.path().last() == Some(&ElementId::from("sidebar-item")))
                .filter_map(|item| item.label().map(str::to_owned))
                .collect()
        })
    }

    fn controls(cx: &mut VisualTestContext, keep: impl Fn(&ElementSnapshot) -> bool) -> Vec<ElementId> {
        snapshot(cx)
            .iter()
            .filter(|element| element.disabled() != Some(true) && keep(element))
            .filter_map(|element| element.path().last().cloned())
            .collect()
    }

    /// Returns how many it tried.
    fn switches_change_their_setting_and_back(cx: &mut VisualTestContext, page: &str) -> usize {
        let switches = controls(cx, |element| element.role() == Some(Role::Switch));
        for id in &switches {
            let before = config(cx);
            cx.update(|window, cx| window.click(id.clone(), cx));
            cx.run_until_parked();
            assert_ne!(config(cx), before, "{page}: {id:?} changes a setting");
            cx.update(|window, cx| window.click(id.clone(), cx));
            cx.run_until_parked();
            assert_eq!(config(cx), before, "{page}: {id:?} changes it back");
        }
        switches.len()
    }

    fn open_menu(cx: &mut VisualTestContext, id: &ElementId) -> Vec<String> {
        cx.update(|window, cx| window.click(id.clone(), cx));
        cx.run_until_parked();
        snapshot(cx)
            .iter()
            .filter(|element| element.role() == Some(Role::MenuItem))
            .filter_map(|element| element.label().map(str::to_owned))
            .collect()
    }

    /// Where the open dropdown and its item `label` are.
    fn menu_and_item(cx: &mut VisualTestContext, label: &str) -> (Bounds<Pixels>, Bounds<Pixels>) {
        let elements = snapshot(cx);
        let menu = elements
            .iter()
            .find(|element| element.role() == Some(Role::Menu))
            .expect("the dropdown is open");
        let item = elements
            .iter()
            .find(|element| element.role() == Some(Role::MenuItem) && element.label() == Some(label))
            .unwrap_or_else(|| panic!("the dropdown offers {label:?}"));
        (menu.bounds(), item.bounds())
    }

    /// Picks `label` from the open dropdown, scrolling it into view first.
    fn pick(cx: &mut VisualTestContext, label: &str) {
        let (menu, mut item) = menu_and_item(cx, label);
        let distance = if item.top() < menu.top() {
            menu.top() - item.top()
        } else {
            (menu.bottom() - item.bottom()).min(px(0.0))
        };
        if distance != px(0.0) {
            cx.simulate_event(ScrollEvent {
                position: menu.center(),
                delta: ScrollDelta::Pixels(point(px(0.0), distance)),
                ..Default::default()
            });
            cx.run_until_parked();
            item = menu_and_item(cx, label).1;
        }
        assert!(
            item.top() >= menu.top() && item.bottom() <= menu.bottom(),
            "{label:?} scrolls into view"
        );
        cx.simulate_click(item.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn shown(cx: &mut VisualTestContext, id: &ElementId) -> String {
        snapshot(cx)
            .into_iter()
            .find(|element| element.path().last() == Some(id))
            .and_then(|element| element.label().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Picks every choice from each dropdown, then the one it had. Returns
    /// how many dropdowns it tried.
    fn choices_change_their_setting_and_back(cx: &mut VisualTestContext, page: &str) -> usize {
        // Choices are named "Setting: choice"; action menus aren't choices.
        // The logging choices reconfigure the process's own logging, which
        // tests leave alone.
        let menus = controls(cx, |element| {
            element.role() == Some(Role::Button)
                && element.path().contains(&ElementId::from(MENU_BUTTON))
                && element.label().is_some_and(|label| label.contains(": "))
                && element
                    .path()
                    .last()
                    .is_none_or(|id| !format!("{id:?}").contains("logging-"))
        });
        for id in &menus {
            let before = config(cx);
            let label = shown(cx, id);
            let current = label
                .rsplit_once(": ")
                .map_or(label.as_str(), |(_, choice)| choice)
                .to_owned();
            let offered = open_menu(cx, id);
            cx.update(|window, cx| window.press("escape", cx));
            cx.run_until_parked();
            assert!(offered.len() >= 2, "{page}: {id:?} offers a choice");
            assert!(
                offered.contains(&current),
                "{page}: {id:?} offers {current}"
            );
            for choice in &offered {
                open_menu(cx, id);
                pick(cx, choice);
                if *choice != current {
                    assert_ne!(config(cx), before, "{page}: {id:?} writes {choice}");
                    assert!(
                        shown(cx, id).ends_with(choice.as_str()),
                        "{page}: {id:?} shows {choice}"
                    );
                }
            }
            open_menu(cx, id);
            pick(cx, &current);
            // A stored setting can show as another choice, as the desktop's
            // theme where there is none shows as the system's, so this
            // compares what is shown.
            assert_eq!(shown(cx, id), label, "{page}: {id:?} changes back");
        }
        menus.len()
    }

    fn chosen(cx: &mut VisualTestContext, id: &ElementId) -> String {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find(id.clone())
                .value()
                .expect("the dropdown shows a choice")
                .to_owned()
        })
    }

    fn search_and_pick(cx: &mut VisualTestContext, id: &ElementId, choice: &str) {
        cx.update(|window, cx| window.click(id.clone(), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.input(choice, cx));
        cx.run_until_parked();
        let row = by_label(cx, Role::ListItem, choice);
        click_at(cx, &row);
    }

    /// Searches for and picks the choices each searchable dropdown shows when
    /// it opens, then the one it had. Returns how many dropdowns it tried.
    fn searches_change_their_setting_and_back(cx: &mut VisualTestContext, page: &str) -> usize {
        let dropdowns = controls(cx, |element| element.role() == Some(Role::ComboBox));
        for id in &dropdowns {
            let before = config(cx);
            let current = chosen(cx, id);
            cx.update(|window, cx| window.click(id.clone(), cx));
            cx.run_until_parked();
            let offered: Vec<_> = snapshot(cx)
                .iter()
                .filter(|element| element.role() == Some(Role::ListItem))
                .filter_map(|element| element.label().map(str::to_owned))
                .collect();
            press(cx, "escape");
            assert!(
                offered.contains(&current),
                "{page}: {id:?} offers {current}"
            );
            for choice in offered.iter().filter(|choice| **choice != current) {
                search_and_pick(cx, id, choice);
                assert_ne!(config(cx), before, "{page}: {id:?} writes {choice}");
                assert_eq!(chosen(cx, id), *choice, "{page}: {id:?} shows {choice}");
            }
            search_and_pick(cx, id, &current);
            assert_eq!(config(cx), before, "{page}: {id:?} changes back");
        }
        dropdowns.len()
    }

    #[gpui_kit::test]
    fn every_settings_page_names_its_controls_and_its_controls_change_settings(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_settings(cx, tmp.path());
        let pages = page_names(cx);
        assert!(pages.len() >= 7, "{pages:?}");
        let (mut switches, mut menus, mut searches) = (0, 0, 0);
        for page in &pages {
            let item = by_label(cx, Role::TreeItem, page);
            click_at(cx, &item);
            assert_eq!(
                by_label(cx, Role::TreeItem, page).selected(),
                Some(true),
                "{page} opens"
            );
            cx.update(crate::test_support::assert_controls_are_named);
            switches += switches_change_their_setting_and_back(cx, page);
            menus += choices_change_their_setting_and_back(cx, page);
            searches += searches_change_their_setting_and_back(cx, page);
        }
        let min_switches = if cfg!(target_os = "macos") { 10 } else { 9 };
        assert!(
            switches >= min_switches && menus >= 9 && searches >= 5,
            "tried {switches} switches, {menus} menus and {searches} searchable dropdowns"
        );
    }

    #[gpui_kit::test]
    fn the_text_size_is_stepped_typed_and_kept_in_range(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_settings(cx, tmp.path());
        let set_size = |cx: &mut VisualTestContext, size: u8| {
            cx.update(|_, cx| {
                AppState::update(cx, crate::state::Changed::empty(), |config| {
                    config.log_view.font_size = size;
                });
            });
            cx.run_until_parked();
        };
        let size = |cx: &mut VisualTestContext| cx.update(|_, cx| AppState::log_view(cx).font_size);
        let shown = |cx: &mut VisualTestContext| {
            by_label(
                cx,
                Role::SpinButton,
                &translate!("settings-content-font-size"),
            )
            .numeric_value()
        };
        let retype = |cx: &mut VisualTestContext, text: &str| {
            press(cx, "backspace");
            press(cx, "backspace");
            cx.update(|window, cx| window.input(text, cx));
            cx.run_until_parked();
        };
        let page = by_label(cx, Role::TreeItem, &translate!("settings-appearance"));
        click_at(cx, &page);
        set_size(cx, 14);
        assert_eq!(shown(cx), Some(14.0), "a size set elsewhere shows");

        click_id(cx, "increment");
        assert_eq!(size(cx), 15);
        click_id(cx, "decrement");
        click_id(cx, "decrement");
        assert_eq!(size(cx), 13);
        press(cx, "up");
        assert_eq!((size(cx), shown(cx)), (14, Some(14.0)));

        press(cx, "end");
        retype(cx, "1");
        assert_eq!(size(cx), 14, "a size half typed is not stored");
        cx.update(|window, cx| window.input("8", cx));
        cx.run_until_parked();
        assert_eq!(size(cx), 18);

        retype(cx, "");
        press(cx, "enter");
        assert_eq!(
            (size(cx), shown(cx)),
            (18, Some(18.0)),
            "an empty field goes back"
        );

        set_size(cx, 72);
        press(cx, "up");
        assert_eq!((size(cx), shown(cx)), (72, Some(72.0)));
    }

    fn font_family(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|_, cx| AppState::log_view(cx).font_family.clone())
    }

    fn shown_font(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.find("content-font").value().map(str::to_owned)
        })
    }

    #[gpui_kit::test]
    fn the_font_dropdown_shows_a_missing_font_and_searches_for_another(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_settings(cx, tmp.path());
        let set_font = |cx: &mut VisualTestContext, font: &str| {
            let font = font.to_owned();
            cx.update(|_, cx| {
                AppState::update(cx, crate::state::Changed::empty(), |config| {
                    config.log_view.font_family = Some(font);
                });
            });
            cx.run_until_parked();
        };
        set_font(cx, "Not A Font");
        let page = by_label(cx, Role::TreeItem, &translate!("settings-appearance"));
        click_at(cx, &page);
        assert_eq!(shown_font(cx).as_deref(), Some("Not A Font"));

        cx.simulate_resize(size(px(600.0), px(400.0)));
        click_id(cx, "content-font");
        let row = by_label(cx, Role::ListItem, "Not A Font").bounds();
        assert!(
            row.size.width > px(300.0),
            "the list is wider than its control: {row:?}"
        );
        assert!(
            row.left() >= px(0.0) && row.right() <= px(600.0),
            "the list stays in the window: {row:?}"
        );
        cx.update(|window, cx| window.input("not a", cx));
        cx.run_until_parked();
        press(cx, "escape");
        assert_eq!(font_family(cx).as_deref(), Some("Not A Font"));

        click_id(cx, "content-font");
        cx.update(|window, cx| window.input("default", cx));
        cx.run_until_parked();
        press(cx, "enter");
        assert_eq!(font_family(cx), None);
        let default_font = cx.update(|_, cx| cx.theme().mono_font_family.to_string());
        assert_eq!(shown_font(cx), Some(format!("{default_font} (default)")));

        set_font(cx, "Another Font");
        assert_eq!(shown_font(cx).as_deref(), Some("Another Font"));
    }

    fn keys(cx: &mut VisualTestContext, id: &str) -> Option<Vec<String>> {
        cx.update(|_, cx| {
            AppState::config(cx)
                .shortcuts
                .get(id)
                .map(<[String]>::to_vec)
        })
    }

    fn recording(cx: &mut VisualTestContext, id: &str) -> bool {
        cx.update(|_, cx| ShortcutRecorder::is_recording_any(id, cx))
    }

    fn open_shortcuts<'a>(cx: &'a mut TestAppContext, state_dir: &std::path::Path) -> &'a mut VisualTestContext {
        let cx = open_settings(cx, state_dir);
        let page = by_label(cx, Role::TreeItem, &translate!("settings-shortcuts"));
        click_at(cx, &page);
        cx
    }

    fn press(cx: &mut VisualTestContext, key: &str) {
        cx.update(|window, cx| window.press(key, cx));
        cx.run_until_parked();
    }

    fn click_id(cx: &mut VisualTestContext, id: &str) {
        let id = ElementId::from(gpui_kit::SharedString::from(id.to_owned()));
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
    }

    fn exists(cx: &mut VisualTestContext, id: &str) -> bool {
        let id = ElementId::from(gpui_kit::SharedString::from(id.to_owned()));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
    }

    fn open_highlighting<'a>(cx: &'a mut TestAppContext, state_dir: &std::path::Path) -> &'a mut VisualTestContext {
        let cx = open_settings(cx, state_dir);
        let page = by_label(cx, Role::TreeItem, &translate!("settings-highlighting"));
        click_at(cx, &page);
        cx
    }

    fn highlight_rules(cx: &mut VisualTestContext) -> Vec<watch_tower_config::HighlightRuleConfig> {
        cx.update(|_, cx| AppState::config(cx).highlight_rules.clone())
    }

    fn click_rule(cx: &mut VisualTestContext, control: &'static str, ix: usize) {
        cx.update(|window, cx| window.click((control, ix), cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn typing_in_the_search_field_keeps_only_the_pages_that_match(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_settings(cx, tmp.path());
        let all = page_names(cx);
        let field = snapshot(cx)
            .into_iter()
            .find(|element| element.role() == Some(Role::TextInput))
            .expect("the search field");
        click_at(cx, &field);
        let search = |cx: &mut VisualTestContext, text: &str| {
            cx.update(|window, cx| window.input(text, cx));
            cx.run_until_parked();
            page_names(cx)
        };
        let found = search(cx, "follow");
        assert!(
            !found.is_empty() && found.len() < all.len(),
            "{found:?} of {all:?}"
        );
        assert!(found.iter().all(|page| all.contains(page)));
        assert!(search(cx, "zqxj").is_empty(), "nothing matches");
        for _ in 0.."followzqxj".len() {
            press(cx, "backspace");
        }
        assert_eq!(page_names(cx), all, "an empty search shows every page");
    }

    #[gpui_kit::test]
    fn a_new_rule_is_added_and_each_of_its_controls_changes_it(cx: &mut TestAppContext) {
        use watch_tower_config::HighlightScope;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_highlighting(cx, tmp.path());
        let before = highlight_rules(cx);
        click_id(cx, "add-highlight-rule");
        let rules = highlight_rules(cx);
        assert_eq!(rules.len(), before.len() + 1);
        let ix = before.len();
        let added = rules[ix].clone();
        assert!(added.enabled && added.match_options.is_regex.is_off() && added.match_options.case_sensitive.is_off());
        cx.update(crate::test_support::assert_controls_are_named);
        let rule = |cx: &mut VisualTestContext| highlight_rules(cx)[ix].clone();

        click_rule(cx, "rule-enabled", ix);
        assert!(!rule(cx).enabled);
        click_rule(cx, "rule-enabled", ix);
        assert!(rule(cx).enabled);
        click_rule(cx, "rule-regex", ix);
        assert!(rule(cx).match_options.is_regex.is_on());
        click_rule(cx, "rule-case", ix);
        assert!(rule(cx).match_options.case_sensitive.is_on());

        assert!(!cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(("rule-bold", ix)).is_some()
        }));
        click_rule(cx, "rule-disclosure", ix);
        cx.update(crate::test_support::assert_controls_are_named);
        click_rule(cx, "rule-bold", ix);
        assert!(rule(cx).bold);
        click_rule(cx, "rule-scope-match", ix);
        assert_eq!(rule(cx).scope, HighlightScope::Match);
        click_rule(cx, "rule-scope-row", ix);
        assert_eq!(rule(cx).scope, HighlightScope::Row);
        assert_eq!(
            highlight_rules(cx)[..ix],
            before[..],
            "the other rules are untouched"
        );
    }

    #[gpui_kit::test]
    fn a_tint_takes_any_opacity_and_keeps_it_with_another_color(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_highlighting(cx, tmp.path());
        let background = |cx: &mut VisualTestContext| highlight_rules(cx)[0].background.clone();
        let retype = |cx: &mut VisualTestContext, text: &str| {
            for _ in 0..3 {
                press(cx, "backspace");
            }
            cx.update(|window, cx| window.input(text, cx));
            cx.run_until_parked();
        };
        click_rule(cx, "rule-disclosure", 0);
        cx.update(crate::test_support::assert_controls_are_named);
        assert_eq!(background(cx).as_deref(), Some("theme:danger/10"));

        click_id(cx, "increment");
        assert_eq!(background(cx).as_deref(), Some("theme:danger/11"));
        press(cx, "end");
        retype(cx, "42");
        assert_eq!(background(cx).as_deref(), Some("theme:danger/42"));

        click_id(cx, "rule-bg-info-0");
        assert_eq!(background(cx).as_deref(), Some("theme:info/42"));
        click_id(cx, "increment");
        assert_eq!(background(cx).as_deref(), Some("theme:info/43"));

        press(cx, "end");
        retype(cx, "250");
        press(cx, "enter");
        assert_eq!(background(cx).as_deref(), Some("theme:info"));
        click_id(cx, "rule-bg-danger-0");
        assert_eq!(background(cx).as_deref(), Some("theme:danger"));

        click_id(cx, "rule-bg-opacity-20-0");
        let shown = by_label(cx, Role::SpinButton, &translate!("settings-rule-opacity")).numeric_value();
        assert_eq!(shown, Some(20.0));
    }

    #[gpui_kit::test]
    fn a_rule_menu_moves_and_deletes_its_rule_and_undo_restores_it(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_highlighting(cx, tmp.path());
        let ids = |cx: &mut VisualTestContext| {
            highlight_rules(cx)
                .into_iter()
                .map(|rule| rule.id)
                .collect::<Vec<_>>()
        };
        let start = ids(cx);
        assert!(start.len() >= 2, "{start:?}");

        let menu = ElementId::from(("rule-menu", 0_usize));
        open_menu(cx, &menu);
        let up = by_label(cx, Role::MenuItem, &translate!("settings-move-up"));
        assert_eq!(up.disabled(), Some(true), "the first rule can't move up");
        cx.update(crate::test_support::assert_controls_are_named);
        pick(cx, &translate!("settings-move-down"));
        let moved = ids(cx);
        assert_eq!((&moved[0], &moved[1]), (&start[1], &start[0]));

        open_menu(cx, &ElementId::from(("rule-menu", 1_usize)));
        pick(cx, &translate!("settings-move-up"));
        assert_eq!(ids(cx), start, "moved back");

        open_menu(cx, &menu);
        pick(cx, &translate!("delete"));
        assert_eq!(ids(cx), start[1..], "deleted");
        assert!(exists(cx, "undo-delete-rule"), "deleting offers to undo");
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        cx.update(crate::test_support::assert_controls_are_named);
        click_id(cx, "undo-delete-rule");
        assert_eq!(ids(cx), start, "restored in its place");
    }

    #[gpui_kit::test]
    fn a_recorded_key_is_added_and_removing_or_resetting_takes_it_away(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        assert_eq!(keys(cx, "file.open"), None, "the default");

        click_id(cx, "shortcut-file.open-add");
        assert!(recording(cx, "file.open"));
        press(cx, "secondary-alt-shift-k");
        assert!(!recording(cx, "file.open"), "one key is recorded");
        assert_eq!(keys(cx, "file.open").map(|keys| keys.len()), Some(2));
        assert!(exists(cx, "shortcut-file.open-1"), "the new key shows");

        click_id(cx, "shortcut-file.open-1-remove");
        assert_eq!(keys(cx, "file.open"), None, "back to the default");
        assert!(!exists(cx, "shortcut-file.open-1"));

        click_id(cx, "shortcut-file.open-add");
        press(cx, "secondary-alt-shift-k");
        assert!(keys(cx, "file.open").is_some());
        click_id(cx, "shortcut-file.open-reset");
        assert_eq!(keys(cx, "file.open"), None, "reset");
    }

    #[gpui_kit::test]
    fn escape_stops_recording_without_a_change(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        click_id(cx, "shortcut-file.open-add");
        assert!(
            exists(cx, "shortcut-file.open-adding"),
            "shows it is recording"
        );
        press(cx, "escape");
        assert!(!recording(cx, "file.open"));
        assert!(!exists(cx, "shortcut-file.open-adding"));
        assert_eq!(keys(cx, "file.open"), None);
    }

    fn feedback(cx: &mut VisualTestContext, id: &str) -> Option<Feedback> {
        cx.update(|_, cx| ShortcutRecorder::feedback(id, cx))
    }

    /// Starts recording another key for `id`, in a window tall enough to show
    /// every row.
    fn record(cx: &mut VisualTestContext, id: &str) {
        cx.simulate_resize(size(px(1000.0), px(5000.0)));
        cx.run_until_parked();
        click_id(cx, &format!("shortcut-{id}-add"));
        assert!(recording(cx, id), "{id} records");
    }

    #[gpui_kit::test]
    fn a_key_that_types_is_refused_where_text_is_typed_and_recording_goes_on(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        record(cx, "file.open");
        for key in ["k", "shift-k", "space", "backspace"] {
            press(cx, key);
            assert!(
                matches!(
                    feedback(cx, "file.open"),
                    Some(Feedback::Blocked(BlockReason::NeedsModifier, _))
                ),
                "{key} needs a modifier"
            );
            assert!(recording(cx, "file.open"), "{key}: still recording");
            assert_eq!(keys(cx, "file.open"), None, "{key} changes nothing");
        }

        press(cx, "secondary-alt-shift-k");
        assert!(!recording(cx, "file.open"));
        assert_eq!(feedback(cx, "file.open"), None, "the refusal is gone");
        assert_eq!(keys(cx, "file.open").map(|keys| keys.len()), Some(2));
    }

    #[gpui_kit::test]
    fn a_function_key_alone_is_taken_where_text_is_typed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        record(cx, "file.open");
        press(cx, "f6");
        assert!(!recording(cx, "file.open"));
        assert_eq!(feedback(cx, "file.open"), None);
        assert_eq!(
            keys(cx, "file.open").and_then(|keys| keys.last().cloned()),
            Some("F6".to_owned())
        );
    }

    #[gpui_kit::test]
    fn a_plain_letter_is_taken_where_nothing_is_typed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        record(cx, "follow.toggle_in_log");
        press(cx, "j");
        assert!(!recording(cx, "follow.toggle_in_log"));
        assert_eq!(feedback(cx, "follow.toggle_in_log"), None);
        assert_eq!(
            keys(cx, "follow.toggle_in_log"),
            Some(vec!["F".to_owned(), "J".to_owned()])
        );
    }

    #[gpui_kit::test]
    fn option_and_a_letter_is_taken_with_a_warning_on_a_mac(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        record(cx, "file.open");
        press(cx, "alt-k");
        assert!(!recording(cx, "file.open"));
        assert_eq!(keys(cx, "file.open").map(|keys| keys.len()), Some(2));
        let warned = matches!(
            feedback(cx, "file.open"),
            Some(Feedback::Warn(Warning::TypesCharacter, _))
        );
        // Only macOS types a character for Option and a letter.
        assert_eq!(warned, ShortcutOs::current() == ShortcutOs::Mac);
    }

    #[gpui_kit::test]
    fn a_key_another_shortcut_has_can_be_moved_here(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_shortcuts(cx, tmp.path());
        click_id(cx, "shortcut-file.open-add");
        press(cx, "secondary-n");
        assert_eq!(
            keys(cx, "file.open"),
            None,
            "a conflict changes nothing yet"
        );
        assert!(exists(cx, "shortcut-file.open-use-here"));

        click_id(cx, "shortcut-file.open-use-here");
        assert_eq!(keys(cx, "file.open").map(|keys| keys.len()), Some(2));
        assert_eq!(
            keys(cx, "window.new"),
            Some(Vec::new()),
            "taken from New Window"
        );
        assert!(!exists(cx, "shortcut-file.open-use-here"));
    }
}
