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

use crate::commands::actions::{
    CopyAllResults, FocusSearch, JumpToBottom, JumpToTop, NextMatch, PreviousMatch, ToggleCaseSensitive,
    ToggleLiveSearch, ToggleRegex, ToggleSearchPane, ToggleTailFollow,
};
use crate::controls::{display_file_name, display_path, highlighted_button, short_path, toggle_button, toolbar_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::bar::SearchScope;
use crate::search::pane::{AllFilesToggled, SavedSearch, SearchPane};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::{LogOutputView, SearchMatcher};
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
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, App, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Role, SharedString,
    Window, div, px, relative,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{debug, trace};
use watch_tower_config::{MatchOptions, Toggle};
use watch_tower_ipc::{from_text, to_text};
use watch_tower_localization::translate;
use watch_tower_tail::{EncodingChoice, TextEncoding};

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
    pub search_set_aside: bool,
    pub follow_tail: bool,
    pub search: SavedSearch,
    /// The name of the encoding chosen for the file, if one was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
}

impl SavedTab {
    fn encoding_choice(&self) -> EncodingChoice {
        self.encoding
            .as_deref()
            .and_then(TextEncoding::from_name)
            .map_or(EncodingChoice::Detect, EncodingChoice::Use)
    }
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

        let path = from_text(path);
        let height = search_pane_height(SessionStore::global(cx).read(cx).state().search_pane_height);
        let encoding = saved
            .as_ref()
            .map_or(EncodingChoice::Detect, SavedTab::encoding_choice);

        let panel = cx.new(|cx| FileSessionPanel::new_in(path, encoding, height, window, cx));
        if let Some(saved) = saved.filter(|_| AppState::config(cx).startup.restore_search.is_on()) {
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
    /// The search across files hid the search pane, which comes back with the
    /// end of that search.
    search_set_aside: bool,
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
        Self::new_in(path, EncodingChoice::Detect, search_pane_height, window, cx)
    }

    fn new_in(
        path: PathBuf,
        encoding: EncodingChoice,
        search_pane_height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        debug!(path = %path.display(), "Creating a tab");
        let buffer = cx.new(|cx| FileBufferModel::open_in(path.clone(), encoding, cx));
        let log_view = cx.new(|cx| LogOutputView::new(buffer.clone(), cx));
        Self::with_log(path, buffer, log_view, search_pane_height, window, cx)
    }

    pub fn moved_from(
        old: &Entity<Self>,
        search_pane_height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (path, buffer, log_view, seen_lines, saved) = {
            let old = old.read(cx);
            debug!(path = %old.path.display(), "Moving a tab");
            (
                old.path.clone(),
                old.buffer.clone(),
                old.log_view.clone(),
                old.seen_lines,
                old.saved(cx),
            )
        };

        let mut this = Self::with_log(path, buffer, log_view, search_pane_height, window, cx);
        this.seen_lines = seen_lines;
        this.search_visible = saved.search_visible;
        this.search_set_aside = saved.search_set_aside;
        this.search_pane
            .update(cx, |pane, cx| pane.restore(saved.search, window, cx));

        this.set_all_files_matcher(None, cx);
        this.set_all_files_toggle(Toggle::Off, cx);
        this.log_view
            .update(cx, |view, cx| view.moved_to_window(cx));

        this
    }

    fn with_log(
        path: PathBuf,
        buffer: Entity<FileBufferModel>,
        log_view: Entity<LogOutputView>,
        search_pane_height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title: SharedString = display_file_name(&path).into();
        let split_state = cx.new(|_| ResizableState::default());
        cx.subscribe(&split_state, |_, state, _: &ResizablePanelEvent, cx| {
            if let Some(&height) = state.read(cx).sizes().get(1) {
                cx.emit(SearchPaneResized(height));
            }
        })
        .detach();

        let search_pane = cx.new(|cx| SearchPane::new(&buffer, log_view.downgrade(), window, cx));
        cx.subscribe(&search_pane, |_, _, event: &AllFilesToggled, cx| {
            cx.emit(*event);
        })
        .detach();

        cx.observe(&log_view, |_, _, cx| cx.notify()).detach();
        cx.observe(&buffer, |_, _, cx| cx.notify()).detach();
        // Showing a tab focuses the panel, but the keys that move through the
        // file are the log view's.
        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, |this, window, cx| {
            this.log_view.focus_handle(cx).focus(window, cx);
        })
        .detach();

        log_view.update(cx, |view, _| view.set_tab_focus(focus_handle.clone()));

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
            search_set_aside: false,
            seen_lines: None,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub const fn buffer(&self) -> &Entity<FileBufferModel> {
        &self.buffer
    }

    pub fn jump_to_line(&self, line_index: usize, cx: &mut Context<Self>) {
        self.log_view
            .update(cx, |view, cx| view.jump_to_line(line_index, cx));
    }

    pub fn jump_to_top(&self, cx: &mut Context<Self>) {
        self.log_view.update(cx, LogOutputView::jump_to_top);
    }

    pub fn focus_log(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.log_view.focus_handle(cx).focus(window, cx);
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
    pub fn is_unresponsive(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_unresponsive()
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

    #[must_use]
    pub fn search_query(&self, cx: &App) -> Option<(SharedString, MatchOptions)> {
        let pane = self.search_pane.read(cx);
        pane.has_query(cx)
            .then(|| (pane.query(cx), pane.options().clone()))
    }

    pub fn set_all_files_matcher(&self, matcher: Option<SearchMatcher>, cx: &mut Context<Self>) {
        self.log_view
            .update(cx, |view, cx| view.set_all_files_matcher(matcher, cx));
    }

    pub fn highlight_all_files_search(&self, cx: &mut Context<Self>) {
        self.log_view.update(cx, |view, cx| {
            view.highlight_search(SearchScope::AllFiles, cx);
        });
    }

    #[cfg(test)]
    pub(crate) const fn log_view(&self) -> &Entity<LogOutputView> {
        &self.log_view
    }

    #[cfg(test)]
    pub(crate) const fn shows_search(&self) -> bool {
        self.search_visible
    }

    #[cfg(test)]
    pub(crate) const fn search_pane(&self) -> &Entity<SearchPane> {
        &self.search_pane
    }

    /// What the tab saves besides its file.
    #[must_use]
    pub fn saved(&self, cx: &App) -> SavedTab {
        SavedTab {
            search_visible: self.search_visible,
            search_set_aside: self.search_set_aside,
            follow_tail: self.log_view.read(cx).is_following(),
            search: self.search_pane.read(cx).saved(cx),
            encoding: match self.buffer.read(cx).encoding_choice() {
                EncodingChoice::Detect => None,
                EncodingChoice::Use(encoding) => Some(encoding.name().to_owned()),
            },
        }
    }

    /// Shows the tab as it was saved, and runs its search again.
    pub fn restore(&mut self, saved: SavedTab, window: &mut Window, cx: &mut Context<Self>) {
        self.search_visible = saved.search_visible;
        self.search_set_aside = saved.search_set_aside;
        self.log_view
            .update(cx, |view, cx| view.set_follow_tail(saved.follow_tail, cx));

        self.search_pane
            .update(cx, |pane, cx| pane.restore(saved.search, window, cx));

        cx.notify();
    }

    fn toggle_search(&mut self, cx: &mut Context<Self>) {
        self.search_visible = !self.search_visible;
        self.search_set_aside = false;
        debug!(path = %self.path.display(), visible = self.search_visible, "Toggled search pane");
        cx.notify();
    }

    /// Hides the search pane, which keeps its search, while all files are
    /// searched.
    pub fn set_search_aside(&mut self, cx: &mut Context<Self>) {
        if self.search_visible {
            debug!(path = %self.path.display(), "Setting the search pane aside");
            self.search_visible = false;
            self.search_set_aside = true;
            cx.notify();
        }
    }

    /// Tells the tab whether the search across files is open. Without it, a
    /// search pane it had set aside is shown again.
    pub fn set_all_files_toggle(&mut self, on: Toggle, cx: &mut Context<Self>) {
        self.search_pane
            .update(cx, |pane, cx| pane.set_all_files_toggle(on, cx));

        if on.is_off() && self.search_set_aside {
            self.search_set_aside = false;
            self.search_visible = true;
            cx.notify();
        }
    }

    /// Goes back from the search across files to this file's own, which takes
    /// over the other's query if it has none.
    pub fn return_to_search(
        &mut self,
        query: String,
        options: MatchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_search(cx, |pane, cx| {
            if !query.is_empty() && !pane.has_query(cx) {
                pane.search_for(query, options, window, cx);
            }

            pane.focus_input(window, cx);
        });
    }

    /// Shows the search pane first if it is hidden.
    fn update_search(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut SearchPane, &mut Context<SearchPane>)) {
        if !self.search_visible {
            self.search_visible = true;
            self.search_set_aside = false;
            cx.notify();
        }

        self.search_pane.update(cx, f);
    }

    #[must_use]
    fn is_following(&self, cx: &App) -> bool {
        self.log_view.read(cx).is_following()
    }

    pub fn toggle_follow(&self, cx: &mut Context<Self>) {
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

    pub fn jump_to_bottom(&self, cx: &mut Context<Self>) {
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
        let tooltip_path = full_path.clone();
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
                    .tooltip(move |window, cx| Tooltip::new(tooltip_path.clone()).build(window, cx))
                    .role(Role::Label)
                    .aria_label(full_path)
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
                highlighted_button(Button::new("session-pause"), paused, cx)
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
            .id("indexing-progress-bar")
            .role(Role::ProgressIndicator)
            .aria_label(translate!("status-indexing"))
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

impl EventEmitter<AllFilesToggled> for FileSessionPanel {}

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
        trace!(path = %self.path.display(), active, "Tab activation changed");
        cx.notify();
    }

    fn dump(&self, cx: &App) -> PanelState {
        let tab = serde_json::to_value(self.saved(cx)).unwrap_or_default();
        PanelState {
            info: PanelInfo::panel(serde_json::json!({ "path": to_text(&self.path), "tab": tab })),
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
        let indexing = self.is_indexing(cx) && !self.is_unresponsive(cx);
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
                this.jump_to_top(cx);
            }))
            .child(self.render_toolbar(window, cx))
            .when(indexing, |panel| panel.child(Self::render_progress(cx)))
            .child(div().flex_1().min_h_0().w_full().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSessionPanel, SearchPaneResized, has_unseen_lines, search_pane_height};
    use crate::app::status_bar::status_items;
    use crate::log_read::held;
    use crate::session::text_editor::stand_in;
    use crate::state::{AppState, Changed};
    use crate::style::{SEARCH_PANE_HEIGHT, SEARCH_PANE_MAX_HEIGHT, SEARCH_PANE_MIN_HEIGHT};
    use crate::test_support::{choose_item, menu_items, outlast_stall, right_click, settle};
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt};
    use gpui_kit::{
        Bounds, Entity, Focusable as _, Modifiers, Pixels, Point, Role, ScrollDelta, TestAppContext, VisualTestContext,
        point, px, size,
    };
    use std::cell::Cell;
    use std::io::Write as _;
    use std::path::Path;
    use std::rc::Rc;
    use std::time::Duration;
    use watch_tower_localization::translate;

    fn open_panel<'a>(
        cx: &'a mut TestAppContext,
        path: &Path,
    ) -> (Entity<FileSessionPanel>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(
                path.parent().expect("the log is in a folder"),
            ));
        });

        let path = path.to_path_buf();
        let (panel, cx) = cx.add_window_view(|window, cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));
        cx.simulate_accessibility_activation();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        (panel, cx)
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
    }

    fn pressed(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id).checked()
        })
    }

    fn lines(panel: &Entity<FileSessionPanel>, cx: &VisualTestContext) -> usize {
        panel.read_with(cx, |panel, cx| panel.buffer.read(cx).len())
    }

    fn append(path: &Path, cx: &VisualTestContext, text: &str) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open the log");

        file.write_all(text.as_bytes()).expect("append to the log");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_log_shows_the_focus_as_soon_as_its_tab_has_it(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        let (panel, cx) = open_panel(cx, &path);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let log = panel.read(cx).log_view.clone();
            assert!(!log.read(cx).shows_focus(window, cx));
            panel.focus_handle(cx).focus(window, cx);
            assert!(
                log.read(cx).shows_focus(window, cx),
                "in the first frame, before the tab passes the focus on"
            );
        });

        cx.run_until_parked();
        cx.update(|window, cx| {
            let log = panel.read(cx).log_view.clone();
            assert!(log.focus_handle(cx).is_focused(window));
            assert!(log.read(cx).shows_focus(window, cx));
        });
    }

    #[gpui_kit::test]
    fn pausing_stops_reading_new_lines_until_resumed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write the log");
        let (panel, cx) = open_panel(cx, &path);
        assert_eq!(lines(&panel, cx), 2);
        let label = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.find("session-pause").label().map(str::to_owned)
            })
        };

        assert_eq!(label(cx), Some(translate!("monitoring-pause")));

        click(cx, "session-pause");
        assert_eq!(label(cx), Some(translate!("monitoring-resume")));
        append(&path, cx, "three\n");
        assert_eq!(lines(&panel, cx), 2, "paused");

        click(cx, "session-pause");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(lines(&panel, cx), 3, "resumed, with what arrived meanwhile");
        append(&path, cx, "four\n");
        assert_eq!(lines(&panel, cx), 4);
    }

    #[gpui_kit::test]
    fn follow_and_jump_to_bottom_control_following_the_tail(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "line\n".repeat(200)).expect("write the log");
        let (panel, cx) = open_panel(cx, &path);
        let following = |cx: &mut VisualTestContext| panel.read_with(cx, FileSessionPanel::is_following);
        let start = following(cx);
        assert_eq!(pressed(cx, "session-follow-tail"), Some(start));

        click(cx, "session-follow-tail");
        assert_eq!(following(cx), !start);
        assert_eq!(pressed(cx, "session-follow-tail"), Some(!start));
        if following(cx) {
            click(cx, "session-follow-tail");
        }

        assert!(!following(cx));
        click(cx, "session-jump-bottom");
        assert!(following(cx), "jumping to the bottom follows the tail");
        assert_eq!(pressed(cx, "session-follow-tail"), Some(true));
    }

    #[gpui_kit::test]
    fn a_log_that_follows_shows_its_end_in_a_smaller_window(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "line\n".repeat(500)).expect("write the log");
        let (old, tall) = open_panel(cx, &path);
        tall.simulate_resize(size(px(1000.0), px(3000.0)));
        let scrolled = |panel: &Entity<FileSessionPanel>, cx: &mut VisualTestContext| {
            for _ in 0..2 {
                cx.update(TestWindowExt::render_frame);
            }

            panel.read_with(cx, |panel, cx| panel.log_view.read(cx).position().0)
        };

        old.update(tall, |panel, cx| panel.jump_to_bottom(cx));
        let before = scrolled(&old, tall);
        tall.update(|window, _| window.remove_window());

        let (new, small) =
            cx.add_window_view(|window, cx| FileSessionPanel::moved_from(&old, SEARCH_PANE_HEIGHT, window, cx));

        let shown = scrolled(&new, small);
        assert!(shown > before, "{shown:?} {before:?}");
        new.update(small, |panel, cx| panel.jump_to_bottom(cx));
        assert_eq!(shown, scrolled(&new, small));
    }

    #[gpui_kit::test]
    fn the_search_toggle_hides_and_shows_the_search_pane(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        let (_panel, cx) = open_panel(cx, &path);
        let search_shown = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.try_find("toggle-regex").is_some()
            })
        };

        assert!(search_shown(cx));
        assert_eq!(pressed(cx, "session-toggle-search"), Some(true));
        click(cx, "session-toggle-search");
        assert!(!search_shown(cx));
        assert_eq!(pressed(cx, "session-toggle-search"), Some(false));
        click(cx, "session-toggle-search");
        assert!(search_shown(cx));
    }

    #[gpui_kit::test]
    fn a_narrow_window_keeps_its_icon_buttons_named(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        let (_panel, cx) = open_panel(cx, &path);
        let wide = cx.update(crate::test_support::assert_controls_are_named);
        cx.simulate_resize(size(px(600.0), px(400.0)));
        cx.run_until_parked();
        let narrow = cx.update(crate::test_support::assert_controls_are_named);
        assert_eq!(narrow, wide, "the same controls, without their text");
    }

    #[gpui_kit::test]
    fn focusing_the_tab_focuses_its_log(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let (panel, cx) = cx.add_window_view(|window, cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));
        cx.simulate_accessibility_activation();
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

    /// Opens a panel over `contents` with the application's shortcuts bound
    /// and its window active, so key presses and focus work as they do in use.
    fn open_with_keys<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        contents: &str,
    ) -> (Entity<FileSessionPanel>, &'a mut VisualTestContext) {
        let path = dir.join("app.log");
        std::fs::write(&path, contents).expect("write the log");
        let (panel, cx) = open_panel(cx, &path);
        cx.update(|window, cx| {
            crate::commands::shortcuts::apply(cx);
            window.activate_window();
        });

        cx.run_until_parked();
        (panel, cx)
    }

    fn press(cx: &mut VisualTestContext, key: &str) {
        cx.update(|window, cx| window.press(key, cx));
        cx.run_until_parked();
    }

    fn click_row(cx: &mut VisualTestContext, list: &'static str, row: usize, modifiers: Modifiers) {
        cx.update(|window, cx| window.click_with_modifiers((list, row), modifiers, cx));
        cx.run_until_parked();
    }

    /// The key that adds a row to a selection: Command on a Mac, Ctrl elsewhere.
    fn platform_key() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        }
    }

    /// Copies with the keyboard, waits for the copy, and returns its lines.
    fn copied(cx: &mut VisualTestContext) -> Vec<String> {
        press(cx, "secondary-c");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        clipboard(cx)
    }

    fn clipboard(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .map_or_else(Vec::new, |text| text.lines().map(str::to_owned).collect())
    }

    fn row_shown(cx: &mut VisualTestContext, list: &'static str, row: usize) -> bool {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find((list, row)).is_some()
        })
    }

    fn following(panel: &Entity<FileSessionPanel>, cx: &VisualTestContext) -> bool {
        panel.read_with(cx, FileSessionPanel::is_following)
    }

    fn search_for(panel: &Entity<FileSessionPanel>, cx: &mut VisualTestContext, query: &str) {
        let search = panel.read_with(cx, |panel, _| panel.search_pane.clone());
        search.update_in(cx, |search, window, cx| search.focus_input(window, cx));
        cx.update(|window, cx| window.input(query, cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    fn focus_log(panel: &Entity<FileSessionPanel>, cx: &mut VisualTestContext) {
        let log = panel.read_with(cx, |panel, cx| panel.log_view.focus_handle(cx));
        cx.update(|window, cx| log.focus(window, cx));
        cx.run_until_parked();
    }

    fn current_result(panel: &Entity<FileSessionPanel>, cx: &VisualTestContext) -> Option<usize> {
        panel.read_with(cx, |panel, cx| {
            panel.search_pane.read(cx).results_view().read(cx).current()
        })
    }

    fn numbered_lines(count: usize) -> String {
        (0..count)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    const FIVE_LINES: &str = "zero\none\ntwo\nthree\nfour\n";

    #[gpui_kit::test]
    fn clicked_log_rows_are_selected_and_copied(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        click_row(cx, "log-row", 1, Modifiers::none());
        assert_eq!(copied(cx), ["one"]);

        click_row(cx, "log-row", 3, Modifiers::shift());
        assert_eq!(copied(cx), ["one", "two", "three"], "shift extends");

        click_row(cx, "log-row", 0, platform_key());
        assert_eq!(
            copied(cx),
            ["zero", "one", "two", "three"],
            "the platform key adds a row"
        );

        click_row(cx, "log-row", 2, platform_key());
        assert_eq!(copied(cx), ["zero", "one", "three"], "and takes one away");
    }

    #[gpui_kit::test]
    fn the_log_menu_copies_the_selection_it_is_opened_on(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        right_click(cx, ("log-row", 1_usize));
        choose_item(cx, "Copy");
        assert_eq!(clipboard(cx), ["one"], "the row under the pointer");

        click_row(cx, "log-row", 3, Modifiers::shift());
        right_click(cx, ("log-row", 2_usize));
        choose_item(cx, "Copy");
        assert_eq!(clipboard(cx), ["one", "two", "three"]);

        right_click(cx, ("log-row", 4_usize));
        choose_item(cx, "Select All");
        assert_eq!(copied(cx).len(), 5, "and the log has the focus again");
    }

    #[gpui_kit::test]
    fn a_list_looks_focused_from_the_first_frame_of_its_menu(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        search_for(&panel, cx, "o");
        for list in ["log-row", "search-row"] {
            click_row(cx, list, 1, Modifiers::none());
            let focused = Rc::new(Cell::new(None));
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.right_click((list, 1_usize), cx);
                let (panel, focused) = (panel.clone(), Rc::clone(&focused));
                // Runs once the menu has the focus, before it is drawn.
                window.defer(cx, move |window, cx| {
                    let panel = panel.read(cx);
                    focused.set(Some(if list == "log-row" {
                        panel.log_view.read(cx).shows_focus(window, cx)
                    } else {
                        let results = panel.search_pane.read(cx).results_view();
                        results.read(cx).shows_focus(window, cx)
                    }));
                });
            });

            assert_eq!(focused.get(), Some(true), "{list}");
            assert_ne!(menu_items(cx).len(), 0);
            press(cx, "escape");
        }
    }

    #[gpui_kit::test]
    fn the_log_menu_opens_from_the_keyboard(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        cx.update(|_, cx| stand_in::install(None, cx));
        focus_log(&panel, cx);
        press(cx, "shift-f10");
        let enabled: Vec<bool> = menu_items(cx)
            .into_iter()
            .map(|(_, enabled)| enabled)
            .collect();

        assert_eq!(enabled, [false, true, true], "nothing is selected to copy");
        choose_item(cx, "Open in Text Editor");
        assert_eq!(
            cx.update(|_, cx| stand_in::opened(cx)),
            [(tmp.path().join("app.log"), String::new())]
        );
    }

    fn row_bounds(cx: &mut VisualTestContext, list: &'static str, row: usize) -> Bounds<Pixels> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.find((list, row)).bounds()
        })
    }

    /// The top left of the open menu's first item and the bottom of its last.
    fn menu_extent(cx: &mut VisualTestContext) -> (Point<Pixels>, Pixels) {
        cx.update(|window, cx| {
            window.render_frame(cx);
            let items = window.find_all_by_role(Role::MenuItem);
            let first = items.first().expect("the menu is open");
            let last = items.last().expect("the menu is open");
            (first.bounds().origin, last.bounds().bottom())
        })
    }

    #[gpui_kit::test]
    fn the_keyboard_opens_the_menu_under_the_selection(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        cx.simulate_resize(size(px(900.0), px(900.0)));
        search_for(&panel, cx, "o");
        for list in ["log-row", "search-row"] {
            click_row(cx, list, 0, Modifiers::none());
            click_row(cx, list, 1, Modifiers::shift());
            let pointer = cx.update(|window, _| window.mouse_position());
            let row = row_bounds(cx, list, 1);
            press(cx, "shift-f10");
            let (start, bottom) = menu_extent(cx);
            let along = start.x - pointer.x;
            assert!(along >= px(0.0) && along < px(20.0), "{list}: {along}");
            let below = start.y - row.bottom();
            let is_under = below >= px(-1.0) && below < row.size.height;
            // The results are at the window's bottom, which the menu stays above.
            let at_window_bottom = list == "search-row" && bottom > px(880.0);
            assert!(is_under || at_window_bottom, "{list}: {below} {bottom}");
            assert_eq!(cx.update(|window, _| window.mouse_position()), pointer);
            choose_item(cx, "Copy");
            assert_eq!(clipboard(cx), ["zero", "one"], "{list}: still selected");
        }
    }

    #[gpui_kit::test]
    fn the_key_for_the_menu_can_be_changed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        search_for(&panel, cx, "o");
        cx.update(|_, cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config
                    .shortcuts
                    .set("rows.show_menu", vec!["Mod+K".to_owned()], false);
            });

            crate::commands::shortcuts::apply(cx);
        });

        for list in ["log-row", "search-row"] {
            click_row(cx, list, 1, Modifiers::none());
            press(cx, "shift-f10");
            assert_eq!(menu_items(cx).len(), 0, "{list}: the default key");
            press(cx, "secondary-k");
            assert_ne!(menu_items(cx).len(), 0, "{list}: the chosen key");
            press(cx, "escape");
        }
    }

    #[gpui_kit::test]
    fn the_keyboard_menu_keeps_a_selection_out_of_view(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        click_row(cx, "log-row", 1, Modifiers::none());
        append(&tmp.path().join("app.log"), cx, &numbered_lines(500));
        assert!(!row_shown(cx, "log-row", 1), "the log followed its end");
        press(cx, "shift-f10");
        choose_item(cx, "Copy");
        assert_eq!(clipboard(cx), ["one"]);
    }

    #[gpui_kit::test]
    fn the_log_menu_stays_open_while_lines_are_added(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        right_click(cx, ("log-row", 1_usize));
        append(&tmp.path().join("app.log"), cx, &numbered_lines(500));
        assert!(!row_shown(cx, "log-row", 1), "the log followed its end");
        choose_item(cx, "Copy");
        assert_eq!(clipboard(cx), ["one"]);
    }

    #[gpui_kit::test]
    fn the_results_menu_shows_a_result_only_when_asked(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        search_for(&panel, cx, "o");
        let log_selection =
            |cx: &VisualTestContext| panel.read_with(cx, |panel, cx| panel.log_view.read(cx).position().1);

        right_click(cx, ("search-row", 2_usize));
        assert_eq!(log_selection(cx).first(), None);
        choose_item(cx, "Show Result in Log");
        assert_eq!(log_selection(cx), [2]);

        right_click(cx, ("search-row", 1_usize));
        choose_item(cx, "Copy All Results");
        assert_eq!(clipboard(cx), ["zero", "one", "two", "four"]);
    }

    #[gpui_kit::test]
    fn the_keyboard_moves_and_extends_the_log_selection(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        click_row(cx, "log-row", 1, Modifiers::none());
        press(cx, "down");
        assert_eq!(copied(cx), ["two"]);
        assert!(!following(&panel, cx), "moving through the log reads it");
        press(cx, "shift-down");
        assert_eq!(copied(cx), ["two", "three"]);
        press(cx, "home");
        assert_eq!(copied(cx), ["zero"]);
        press(cx, "end");
        assert_eq!(copied(cx), ["four"]);
        press(cx, "shift-up");
        press(cx, "shift-up");
        assert_eq!(copied(cx), ["two", "three", "four"]);
        press(cx, "secondary-a");
        assert_eq!(copied(cx), ["zero", "one", "two", "three", "four"]);
    }

    #[gpui_kit::test]
    fn f_toggles_following_and_the_jump_keys_go_to_either_end(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let lines = numbered_lines(300);
        let (panel, cx) = open_with_keys(cx, tmp.path(), &lines);
        focus_log(&panel, cx);
        let start = following(&panel, cx);
        press(cx, "f");
        assert_eq!(following(&panel, cx), !start);
        press(cx, "f");
        assert_eq!(following(&panel, cx), start);

        let (top, bottom) = if cfg!(target_os = "macos") {
            ("cmd-up", "cmd-down")
        } else {
            ("ctrl-home", "ctrl-end")
        };

        assert!(!row_shown(cx, "log-row", 0), "a log opens at its end");
        press(cx, top);
        assert!(row_shown(cx, "log-row", 0));
        assert!(!row_shown(cx, "log-row", 299));
        assert!(!following(&panel, cx), "the top is not the tail");
        press(cx, bottom);
        assert!(row_shown(cx, "log-row", 299));
        assert!(following(&panel, cx), "the bottom follows the tail");
    }

    #[gpui_kit::test]
    fn scrolling_up_stops_following_until_resumed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let lines = numbered_lines(300);
        let (panel, cx) = open_with_keys(cx, tmp.path(), &lines);
        if !following(&panel, cx) {
            click(cx, "session-jump-bottom");
        }

        assert!(following(&panel, cx));
        let resume_shown = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.try_find("resume-follow").is_some()
            })
        };

        assert!(!resume_shown(cx), "nothing to resume while following");

        cx.update(|window, cx| {
            window.scroll(
                ("log-row", 299_usize),
                ScrollDelta::Lines(point(0.0, 40.0)),
                cx,
            );
        });

        cx.run_until_parked();
        assert!(!following(&panel, cx), "scrolled away from the end");
        assert!(!row_shown(cx, "log-row", 299));
        assert!(resume_shown(cx));
        cx.update(crate::test_support::assert_controls_are_named);

        click(cx, "resume-follow");
        assert!(following(&panel, cx));
        assert!(row_shown(cx, "log-row", 299), "back at the end");
        assert!(!resume_shown(cx));
    }

    const RESULTS_LOG: &str = "start\nerror one\nmiddle\nerror two\nend\n";

    #[gpui_kit::test]
    fn clicking_a_result_selects_its_line_in_the_log(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), RESULTS_LOG);
        search_for(&panel, cx, "error");
        assert_eq!(current_result(&panel, cx), None);

        click_row(cx, "search-row", 1, Modifiers::none());
        assert_eq!(current_result(&panel, cx), Some(1));
        assert!(!following(&panel, cx), "showing a result stops following");
        focus_log(&panel, cx);
        assert_eq!(
            copied(cx),
            ["error two"],
            "the log selected the result's line"
        );
    }

    #[gpui_kit::test]
    fn the_keyboard_walks_the_results_and_enter_shows_one_in_the_log(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), RESULTS_LOG);
        search_for(&panel, cx, "error");
        click_row(cx, "search-row", 0, Modifiers::none());
        press(cx, "down");
        assert_eq!(current_result(&panel, cx), Some(1));
        press(cx, "enter");

        press(cx, "shift-up");
        assert_eq!(current_result(&panel, cx), Some(0));
        assert_eq!(copied(cx), ["error one", "error two"], "copies the results");
        press(cx, "end");
        press(cx, "secondary-a");
        assert_eq!(copied(cx), ["error one", "error two"]);

        focus_log(&panel, cx);
        assert_eq!(copied(cx), ["error two"], "Enter showed the second result");
    }

    #[gpui_kit::test]
    fn next_and_previous_match_keys_step_through_the_results(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), RESULTS_LOG);
        search_for(&panel, cx, "error");
        focus_log(&panel, cx);
        press(cx, "secondary-g");
        assert_eq!(current_result(&panel, cx), Some(0));
        press(cx, "secondary-g");
        assert_eq!(current_result(&panel, cx), Some(1));
        press(cx, "secondary-g");
        assert_eq!(current_result(&panel, cx), Some(0), "wraps around");
        press(cx, "secondary-shift-g");
        assert_eq!(current_result(&panel, cx), Some(1), "and back");
        assert_eq!(copied(cx), ["error two"], "the log shows the match");
    }

    #[gpui_kit::test]
    fn find_focuses_the_search_field_and_escape_clears_it_back_to_the_log(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), RESULTS_LOG);
        let (tab, log, search) = panel.read_with(cx, |panel, cx| {
            (
                panel.focus_handle(cx),
                panel.log_view.focus_handle(cx),
                panel.search_pane.clone(),
            )
        });

        focus_log(&panel, cx);
        press(cx, "secondary-f");
        assert!(
            cx.update(|window, cx| tab.contains_focused(window, cx) && !log.is_focused(window)),
            "the search field has the focus"
        );

        cx.update(|window, cx| window.input("error", cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(
            search.read_with(cx, |search, cx| search.results_view().read(cx).len()),
            2
        );

        press(cx, "escape");
        assert!(
            cx.update(|window, _| log.is_focused(window)),
            "back to the log"
        );

        search.read_with(cx, |search, cx| {
            assert!(!search.has_query(cx));
            assert!(search.results_view().read(cx).is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_missing_file_offers_a_retry_that_reads_it_once_it_exists(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("later.log");
        let (panel, cx) = open_panel(cx, &path);
        let retry_shown = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.try_find("retry-file-read").is_some()
            })
        };

        assert!(retry_shown(cx));
        cx.update(crate::test_support::assert_controls_are_named);

        std::fs::write(&path, "one\ntwo\n").expect("write the log");
        click(cx, "retry-file-read");
        assert_eq!(
            lines(&panel, cx),
            2,
            "read without waiting for the next check"
        );
        assert!(!retry_shown(cx));
    }

    fn focused_control(cx: &mut VisualTestContext) -> Option<String> {
        use gpui_kit::test::TestQueryExt as _;
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .elements()
                .into_iter()
                .filter(|element| element.role().is_some() && element.try_focused() == Ok(Some(true)))
                .find_map(|element| element.label().map(str::to_owned))
        })
    }

    fn focused_stop(panel: &Entity<FileSessionPanel>, cx: &mut VisualTestContext) -> Option<String> {
        let (log, results) = panel.read_with(cx, |panel, cx| {
            (
                panel.log_view.focus_handle(cx),
                panel.search_pane.read(cx).results_view().focus_handle(cx),
            )
        });

        let list = cx.update(|window, _| {
            if log.is_focused(window) {
                Some(translate!("log-view-label"))
            } else if results.is_focused(window) {
                Some(translate!("search-results-label"))
            } else {
                None
            }
        });

        list.or_else(|| focused_control(cx))
    }

    #[gpui_kit::test]
    fn tab_reaches_every_enabled_control_once_and_shift_tab_goes_back(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), RESULTS_LOG);
        search_for(&panel, cx, "error");
        let enabled: std::collections::BTreeSet<String> = cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .elements()
                .into_iter()
                .filter(|element| {
                    matches!(element.role(), Some(Role::Button | Role::TextInput))
                        && element.disabled() != Some(true)
                        && element.visible()
                })
                .filter_map(|element| element.label().map(str::to_owned))
                // The field's clear button is left out on purpose: Escape
                // clears the field.
                .filter(|label| *label != translate!("search-clear"))
                .chain([translate!("log-view-label"), translate!("search-results-label")])
                .collect()
        });

        assert!(enabled.len() >= 11, "the tab's stops: {enabled:?}");

        focus_log(&panel, cx);
        let mut order = Vec::new();
        loop {
            cx.update(gpui_kit::Window::focus_next);
            cx.run_until_parked();
            let control = focused_stop(&panel, cx).expect("Tab moves to a named stop");
            if order.first() == Some(&control) {
                break;
            }

            assert!(!order.contains(&control), "{control} twice in {order:?}");
            order.push(control);
        }

        let reached: std::collections::BTreeSet<String> = order.iter().cloned().collect();
        assert_eq!(reached, enabled, "in the order {order:?}");
        // Tab follows the screen from top to bottom: the toolbar, then the
        // log, then the search pane. Starting from the log, the toolbar comes
        // last, just before the log again.
        let at = |name: String| order.iter().position(|stop| *stop == name);
        let log = at(translate!("log-view-label"));
        assert_eq!(log, Some(order.len() - 1), "in the order {order:?}");
        assert_eq!(
            at(translate!("menu-toggle-search")),
            Some(order.len() - 2),
            "in the order {order:?}"
        );
        assert_eq!(
            at(translate!("follow-tail")),
            Some(order.len() - 5),
            "in the order {order:?}"
        );
        assert!(
            at(translate!("search-results-label")) < at(translate!("follow-tail")),
            "the results come before the toolbar wraps around: {order:?}"
        );

        for expected in order.iter().rev() {
            cx.update(gpui_kit::Window::focus_prev);
            cx.run_until_parked();
            assert_eq!(focused_stop(&panel, cx).as_ref(), Some(expected));
        }
    }

    #[gpui_kit::test]
    fn log_rows_are_options_that_say_their_text_and_place(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), "first\n\nthird\n");
        focus_log(&panel, cx);
        press(cx, "home");
        let rows: Vec<(String, Option<bool>)> = cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .map(|row| (row.label().unwrap_or_default().to_owned(), row.selected()))
                .collect()
        });

        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows[0].0.contains("first") && rows[0].0.ends_with("line 1"));
        assert_eq!(
            rows[1].0,
            translate!("log-row-label-empty", { "line" => "2" })
        );
        assert_eq!(rows[0].1, Some(true), "the row at the cursor");
        assert_eq!(rows[2].1, Some(false));
        let sizes = cx.update(crate::test_support::list_sizes);
        assert!(
            sizes.contains(&(translate!("log-view-label"), 3)),
            "{sizes:?}"
        );
    }

    #[gpui_kit::test]
    fn the_zoom_keys_change_the_text_size_and_the_rows_with_it(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        cx.update(|_, cx| crate::commands::actions::register_global_actions(cx));
        focus_log(&panel, cx);
        let state = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let row = window.find(("log-row", 0_usize)).bounds().size.height;
                (AppState::log_view(cx).clamped_font_size(), row)
            })
        };

        let (start, start_row) = state(cx);
        press(cx, "secondary-=");
        let (bigger, bigger_row) = state(cx);
        assert_eq!(bigger, start + 1);
        assert!(bigger_row > start_row, "the rows grow with the text");
        press(cx, "secondary--");
        press(cx, "secondary--");
        assert_eq!(state(cx).0, start - 1);
        press(cx, "secondary-0");
        assert_eq!(
            state(cx),
            (watch_tower_config::DEFAULT_CONTENT_FONT_SIZE, start_row)
        );
    }

    #[gpui_kit::test]
    fn dragging_the_split_resizes_the_search_pane_and_reports_its_height(cx: &mut TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_with_keys(cx, tmp.path(), FIVE_LINES);
        let reported: Rc<RefCell<Vec<Pixels>>> = Rc::default();
        let _subscription = cx.update({
            let reported = Rc::clone(&reported);
            |_, cx| {
                cx.subscribe(&panel, move |_, event: &SearchPaneResized, _| {
                    reported.borrow_mut().push(event.0);
                })
            }
        });

        let handle = ("resizable-handle", 0_usize);
        // The search pane reaches the bottom, so its height is how far its
        // bar is from there.
        let search_height = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.viewport_size().height - window.find("toggle-regex").bounds().top()
            })
        };

        let before = search_height(cx);
        let from = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(handle).bounds().center()
        });

        cx.update(|window, cx| window.drag(from, point(from.x, from.y - px(80.0)), cx));
        cx.run_until_parked();
        let after = search_height(cx);
        assert!(
            after > before + px(60.0),
            "dragging up grows the search pane: {before:?} to {after:?}"
        );

        let saved = *reported
            .borrow()
            .last()
            .expect("the new height is reported");

        assert_eq!(
            saved,
            SEARCH_PANE_HEIGHT + px(80.0),
            "the pane's new height"
        );
    }

    #[gpui_kit::test]
    fn a_notice_shows_while_the_file_does_not_respond(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        held::stop_responding(&path);
        let (panel, cx) = open_panel(cx, &path);
        let notice = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.find_all("file-not-responding").len()
            })
        };

        let status = |cx: &VisualTestContext| panel.read_with(cx, |panel, cx| status_items(Some(panel), cx).left);
        assert_eq!(notice(cx), 0);
        assert_eq!(status(cx), [translate!("status-indexing")]);
        outlast_stall(cx);
        assert_eq!(notice(cx), 1);
        assert_eq!(status(cx), [translate!("status-not-responding")]);
        cx.update(crate::test_support::assert_controls_are_named);

        held::respond(&path);
        settle(cx);
        settle(cx);
        assert_eq!(notice(cx), 0);
        assert_eq!(lines(&panel, cx), 1);
    }
}
