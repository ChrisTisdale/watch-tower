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

use crate::commands::actions::{
    CopyAllResults, FocusSearch, JumpToBottom, JumpToTop, NextMatch, PreviousMatch, ToggleCaseSensitive,
    ToggleLiveSearch, ToggleRegex, ToggleSearchPane, ToggleTailFollow,
};
use crate::controls::{display_file_name, display_path, short_path, toggle_button, toolbar_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::pane::{SavedSearch, SearchPane};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::LogOutputView;
use crate::session_state::SessionStore;
use crate::state::AppState;
use crate::style::{
    LOG_PANE_MIN_HEIGHT, NARROW_WINDOW_WIDTH, SEARCH_PANE_HEIGHT, SEARCH_PANE_MAX_HEIGHT, SEARCH_PANE_MIN_HEIGHT,
    TOOLBAR_HEIGHT,
};
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState, panel_handle};
use gpui_kit::component::resizable::{ResizablePanelEvent, ResizableState, resizable_panel, v_resizable};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, div,
    prelude::*, px, relative,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{debug, info, trace};
use watch_tower_config::MatchOptions;
use watch_tower_localization::translate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchPaneResized(pub Pixels);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

#[must_use]
pub fn search_pane_height(saved: Option<f32>) -> Pixels {
    saved
        .filter(|height| height.is_finite())
        .map_or(SEARCH_PANE_HEIGHT, |height| {
            px(height).clamp(SEARCH_PANE_MIN_HEIGHT, SEARCH_PANE_MAX_HEIGHT)
        })
}

/// The name of a file's tab in a saved layout, which must stay the same.
const PANEL_NAME: &str = "FileSessionPanel";

/// What a tab saves besides its file, so a restored tab looks the same.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub search_visible: bool,
    pub follow_tail: bool,
    pub search: SavedSearch,
}

pub fn register_panel(cx: &mut App) {
    gpui_kit::component::dock::register_panel(cx, PANEL_NAME, |context, window, cx| {
        let (path, saved) = match context.info() {
            PanelInfo::Panel(info) => (
                info["path"].as_str().unwrap_or_default(),
                // Tabs saved before their search was have none.
                info.get("tab")
                    .and_then(|tab| serde_json::from_value::<SavedTab>(tab.clone()).ok()),
            ),
            _ => ("", None),
        };
        let path = PathBuf::from(path);
        let height = search_pane_height(SessionStore::global(cx).read(cx).state().search_pane_height);
        let panel = cx.new(|cx| FileSessionPanel::new(path, height, window, cx));
        if let Some(saved) = saved.filter(|_| AppState::config(cx).startup.restore_search) {
            panel.update(cx, |panel, cx| panel.restore(saved, window, cx));
        }
        panel_handle(panel)
    });
}

#[derive(Debug)]
pub struct FileSessionPanel {
    path: PathBuf,
    title: SharedString,
    focus_handle: FocusHandle,
    buffer: Entity<FileBufferModel>,
    log_view: Entity<LogOutputView>,
    split_state: Entity<ResizableState>,
    search_pane: Entity<SearchPane>,
    search_pane_height: Pixels,
    search_visible: bool,
    seen_lines: Option<usize>,
}

fn has_unseen_lines(seen: &mut Option<usize>, lines: usize, displayed: bool) -> bool {
    let last_seen = *seen.get_or_insert(lines);
    if displayed || lines < last_seen {
        *seen = Some(lines);
        return false;
    }
    lines > last_seen
}

impl FileSessionPanel {
    pub fn new(path: PathBuf, search_pane_height: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Self {
        info!(path = %path.display(), "Creating FileSessionPanel");
        let title: SharedString = display_file_name(&path).into();
        let split_state = cx.new(|_| ResizableState::default());
        cx.subscribe(&split_state, |_, state, _: &ResizablePanelEvent, cx| {
            if let Some(&height) = state.read(cx).sizes().get(1) {
                cx.emit(SearchPaneResized(height));
            }
        })
        .detach();
        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let log_view = cx.new(|cx| LogOutputView::new(buffer.clone(), cx));
        let search_pane = cx.new(|cx| SearchPane::new(&buffer, log_view.downgrade(), window, cx));
        cx.observe(&log_view, |_, _, cx| cx.notify()).detach();
        cx.observe(&buffer, |_, _, cx| cx.notify()).detach();
        // Showing a tab focuses the panel, but the keys that move through the
        // file are the log view's.
        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, |this, window, cx| {
            this.log_view.focus_handle(cx).focus(window, cx);
        })
        .detach();
        Self {
            path,
            title,
            focus_handle,
            buffer,
            log_view,
            split_state,
            search_pane,
            search_pane_height,
            search_visible: true,
            seen_lines: None,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn line_count(&self, cx: &App) -> usize {
        self.buffer.read(cx).len()
    }

    #[must_use]
    pub fn is_indexing(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_indexing()
    }

    #[must_use]
    pub fn file_facts(&self, cx: &App) -> FileFacts {
        let buffer = self.buffer.read(cx);
        FileFacts {
            size: buffer.file_len(),
            modified: buffer.modified(),
        }
    }

    pub fn track_unseen_lines(&mut self, displayed: bool, cx: &App) -> bool {
        if self.is_indexing(cx) {
            return false;
        }
        let lines = self.line_count(cx);
        has_unseen_lines(&mut self.seen_lines, lines, displayed)
    }

    #[must_use]
    pub fn search_mode<'a>(&self, cx: &'a App) -> Option<&'a MatchOptions> {
        let pane = self.search_pane.read(cx);
        pane.has_query(cx).then(|| pane.options())
    }

    /// What the tab saves besides its file.
    #[must_use]
    pub fn saved(&self, cx: &App) -> SavedTab {
        SavedTab {
            search_visible: self.search_visible,
            follow_tail: self.log_view.read(cx).is_following(),
            search: self.search_pane.read(cx).saved(cx),
        }
    }

    /// Shows the tab as it was saved, and runs its search again.
    pub fn restore(&mut self, saved: SavedTab, window: &mut Window, cx: &mut Context<Self>) {
        self.search_visible = saved.search_visible;
        self.log_view
            .update(cx, |view, cx| view.set_follow_tail(saved.follow_tail, cx));
        self.search_pane
            .update(cx, |pane, cx| pane.restore(saved.search, window, cx));
        cx.notify();
    }

    fn toggle_search(&mut self, cx: &mut Context<Self>) {
        self.search_visible = !self.search_visible;
        debug!(path = %self.path.display(), visible = self.search_visible, "Toggled search pane");
        cx.notify();
    }

    /// Shows the search pane first if it is hidden.
    fn update_search(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut SearchPane, &mut Context<SearchPane>)) {
        if !self.search_visible {
            self.search_visible = true;
            cx.notify();
        }
        self.search_pane.update(cx, f);
    }

    #[must_use]
    fn is_following(&self, cx: &App) -> bool {
        self.log_view.read(cx).is_following()
    }

    fn toggle_follow(&self, cx: &mut Context<Self>) {
        self.log_view.update(cx, |view, cx| {
            view.set_follow_tail(!view.is_following(), cx);
        });
    }

    #[must_use]
    fn is_monitoring(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_tailing()
    }

    fn toggle_pause(&self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |buffer, cx| {
            let monitoring = buffer.is_tailing();
            buffer.set_tailing(!monitoring, cx);
        });
    }

    fn jump_to_bottom(&self, cx: &mut Context<Self>) {
        self.log_view.update(cx, LogOutputView::jump_to_bottom);
    }

    fn render_toolbar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let following = self.is_following(cx);
        let paused = !self.is_monitoring(cx);
        let (pause_icon, pause_label, pause_tooltip) = if paused {
            (
                IconName::Play,
                translate!("monitoring-resume"),
                translate!("monitoring-resume-tooltip"),
            )
        } else {
            (
                IconName::Pause,
                translate!("monitoring-pause"),
                translate!("monitoring-pause-tooltip"),
            )
        };
        let muted = ensure_contrast(theme.muted_foreground, theme.tab_bar, MIN_TEXT_CONTRAST);
        let narrow = window.viewport_size().width < NARROW_WINDOW_WIDTH;
        let full_path = display_path(&self.path);
        let shown_path = if narrow {
            self.title.to_string()
        } else {
            short_path(&self.path)
        };

        h_flex()
            .w_full()
            .h(TOOLBAR_HEIGHT)
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::FileText).small().text_color(muted))
            .child(
                div()
                    .id("session-path")
                    .flex_1()
                    .min_w_0()
                    .ml_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .text_color(muted)
                    .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx))
                    .child(shown_path),
            )
            .child(
                toggle_button(Button::new("session-follow-tail"), following, cx)
                    .icon(IconName::Eye)
                    .when(!narrow, |b| b.label(translate!("follow-tail")))
                    .accessibility_label(translate!("follow-tail"))
                    .tooltip_with_action(translate!("follow-tail-tooltip"), &ToggleTailFollow, None)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_follow(cx))),
            )
            .child(
                toggle_button(Button::new("session-pause"), paused, cx)
                    .icon(pause_icon)
                    .when(!narrow, |b| b.label(pause_label.clone()))
                    .accessibility_label(pause_label)
                    .tooltip(pause_tooltip)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
            )
            .child(
                toolbar_button(Button::new("session-jump-bottom"))
                    .icon(IconName::ArrowDown)
                    .when(!narrow, |b| b.label(translate!("jump-bottom")))
                    .accessibility_label(translate!("jump-bottom"))
                    .tooltip_with_action(translate!("jump-bottom-tooltip"), &JumpToBottom, None)
                    .on_click(cx.listener(|this, _, _, cx| this.jump_to_bottom(cx))),
            )
            .child(
                toggle_button(
                    Button::new("session-toggle-search"),
                    self.search_visible,
                    cx,
                )
                .icon(IconName::PanelBottom)
                .accessibility_label(translate!("menu-toggle-search"))
                .tooltip_with_action(translate!("menu-toggle-search"), &ToggleSearchPane, None)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search(cx))),
            )
    }

    fn render_progress(cx: &Context<Self>) -> impl IntoElement {
        let primary = cx.theme().primary;
        div()
            .w_full()
            .h(px(2.0))
            .flex_shrink_0()
            .relative()
            .overflow_hidden()
            .bg(primary.opacity(0.15))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(0.3))
                    .bg(primary)
                    .with_animation(
                        "indexing-progress",
                        Animation::new(Duration::from_millis(1200)).repeat(),
                        |bar, delta| bar.left(relative(delta.mul_add(1.3, -0.3))),
                    ),
            )
    }
}

impl EventEmitter<PanelEvent> for FileSessionPanel {}

impl EventEmitter<SearchPaneResized> for FileSessionPanel {}

impl Focusable for FileSessionPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for FileSessionPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        trace!(path = %self.path.display(), active, "FileSessionPanel set_active");
        cx.notify();
    }

    fn dump(&self, cx: &App) -> PanelState {
        let tab = serde_json::to_value(self.saved(cx)).unwrap_or_default();
        PanelState {
            info: PanelInfo::panel(serde_json::json!({ "path": self.path.to_string_lossy(), "tab": tab })),
            ..PanelState::new(PANEL_NAME)
        }
    }
}

impl Panel for FileSessionPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.title.clone()
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn title_bar(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for FileSessionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let indexing = self.is_indexing(cx);
        let content = if self.search_visible {
            v_resizable("file-session-split")
                .with_state(&self.split_state)
                .child(
                    resizable_panel()
                        .size_range(LOG_PANE_MIN_HEIGHT..px(10000.0))
                        .child(self.log_view.clone()),
                )
                .child(
                    resizable_panel()
                        .size(self.search_pane_height)
                        .size_range(SEARCH_PANE_MIN_HEIGHT..SEARCH_PANE_MAX_HEIGHT)
                        .child(self.search_pane.clone()),
                )
                .into_any_element()
        } else {
            self.log_view.clone().into_any_element()
        };
        div()
            .id("file-session-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &ToggleSearchPane, _, cx| this.toggle_search(cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.update_search(cx, |pane, cx| pane.focus_input(window, cx));
            }))
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| {
                this.search_pane.update(cx, |pane, cx| pane.step(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| {
                this.search_pane.update(cx, |pane, cx| pane.step(false, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleRegex, window, cx| {
                this.update_search(cx, |pane, cx| pane.toggle_regex(window, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleCaseSensitive, _, cx| {
                this.update_search(cx, SearchPane::toggle_case_sensitive);
            }))
            .on_action(cx.listener(|this, _: &ToggleLiveSearch, _, cx| {
                this.update_search(cx, SearchPane::toggle_live);
            }))
            .on_action(cx.listener(|this, _: &CopyAllResults, window, cx| {
                this.search_pane
                    .update(cx, |pane, cx| pane.copy_all_results(window, cx));
            }))
            // The log view handles these when it has focus; this covers focus
            // elsewhere in the tab, such as the toolbar and the search pane.
            .on_action(cx.listener(|this, _: &ToggleTailFollow, _, cx| {
                this.toggle_follow(cx);
            }))
            .on_action(cx.listener(|this, _: &JumpToBottom, _, cx| {
                this.jump_to_bottom(cx);
            }))
            .on_action(cx.listener(|this, _: &JumpToTop, _, cx| {
                this.log_view.update(cx, LogOutputView::jump_to_top);
            }))
            .child(self.render_toolbar(window, cx))
            .when(indexing, |panel| panel.child(Self::render_progress(cx)))
            .child(div().flex_1().min_h_0().w_full().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSessionPanel, has_unseen_lines, search_pane_height};
    use crate::state::AppState;
    use crate::style::{SEARCH_PANE_HEIGHT, SEARCH_PANE_MAX_HEIGHT, SEARCH_PANE_MIN_HEIGHT};
    use gpui_kit::{Focusable as _, TestAppContext, px};
    use watch_tower_config::AppConfig;

    #[gpui_kit::test]
    fn focusing_the_tab_focuses_its_log(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AppState::new(AppConfig::default()));
        });
        let (panel, cx) = cx.add_window_view(|window, cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));
        let (tab, log, search) = panel.read_with(cx, |panel, cx| {
            (
                panel.focus_handle(cx),
                panel.log_view.focus_handle(cx),
                panel.search_pane.clone(),
            )
        });

        // Focus events only reach the active window.
        cx.update(|window, _| window.activate_window());
        cx.update(|window, cx| tab.focus(window, cx));
        cx.run_until_parked();
        assert!(cx.update(|window, _| log.is_focused(window)));

        search.update_in(cx, |search, window, cx| search.focus_input(window, cx));
        cx.run_until_parked();
        assert!(
            cx.update(|window, cx| tab.contains_focused(window, cx) && !log.is_focused(window)),
            "the search field keeps the focus"
        );
    }

    #[test]
    fn saved_search_pane_height_is_kept_within_its_range() {
        assert_eq!(search_pane_height(None), SEARCH_PANE_HEIGHT);
        assert_eq!(search_pane_height(Some(310.0)), px(310.0));
        assert_eq!(search_pane_height(Some(10.0)), SEARCH_PANE_MIN_HEIGHT);
        assert_eq!(search_pane_height(Some(5000.0)), SEARCH_PANE_MAX_HEIGHT);
        assert_eq!(search_pane_height(Some(f32::NAN)), SEARCH_PANE_HEIGHT);
    }

    #[test]
    fn background_tabs_mark_lines_that_arrive_until_shown() {
        let mut seen = None;
        assert!(
            !has_unseen_lines(&mut seen, 10, false),
            "first index is seen"
        );
        assert!(has_unseen_lines(&mut seen, 12, false));
        assert!(
            !has_unseen_lines(&mut seen, 12, true),
            "showing the tab sees them"
        );
        assert!(!has_unseen_lines(&mut seen, 12, false));
        assert!(
            !has_unseen_lines(&mut seen, 3, false),
            "a truncated file starts over"
        );
        assert!(has_unseen_lines(&mut seen, 4, false));
    }
}
