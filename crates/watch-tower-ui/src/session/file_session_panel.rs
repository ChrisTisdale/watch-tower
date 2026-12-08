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

use crate::commands::actions::{JumpToBottom, JumpToTop, ToggleTailFollow};
use crate::controls::{display_file_name, display_path, short_path, toggle_button, toolbar_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::LogOutputView;
use crate::style::{NARROW_WINDOW_WIDTH, TOOLBAR_HEIGHT};
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::*, px, relative,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{info, trace};
use watch_tower_localization::translate;

/// One open file, shown in a tab: a toolbar, and the log view that follows
/// the file as it grows.
#[derive(Debug)]
pub struct FileSessionPanel {
    path: PathBuf,
    title: SharedString,
    focus_handle: FocusHandle,
    buffer: Entity<FileBufferModel>,
    log_view: Entity<LogOutputView>,
    /// The line count when the user last saw this tab, so its tab can mark
    /// lines that arrived while it was in the background. Set once the first
    /// index finishes.
    seen_lines: Option<usize>,
}

/// Whether `lines` has lines the user hasn't seen, given the count they last
/// saw in `seen`. A displayed tab, or a file that shrank, is seen in full.
fn has_unseen_lines(seen: &mut Option<usize>, lines: usize, displayed: bool) -> bool {
    let last_seen = *seen.get_or_insert(lines);
    if displayed || lines < last_seen {
        *seen = Some(lines);
        return false;
    }
    lines > last_seen
}

impl FileSessionPanel {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        info!(path = %path.display(), "Creating FileSessionPanel");
        let title: SharedString = display_file_name(&path).into();
        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let log_view = cx.new(|cx| LogOutputView::new(buffer.clone(), cx));
        // Re-render the toolbar when the follow state changes.
        cx.observe(&log_view, |_, _, cx| cx.notify()).detach();
        // Re-render the progress bar when indexing ends.
        cx.observe(&buffer, |_, _, cx| cx.notify()).detach();
        Self {
            path,
            title,
            focus_handle: cx.focus_handle(),
            buffer,
            log_view,
            seen_lines: None,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The number of lines indexed so far.
    #[must_use]
    pub fn line_count(&self, cx: &App) -> usize {
        self.buffer.read(cx).len()
    }

    /// True while the file is first being indexed.
    #[must_use]
    pub fn is_indexing(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_indexing()
    }

    /// The file's size and modification time, as of the last scan.
    #[must_use]
    pub fn file_facts(&self, cx: &App) -> (Option<u64>, Option<SystemTime>) {
        let buffer = self.buffer.read(cx);
        (buffer.file_len(), buffer.modified())
    }

    /// Records what the user has seen, and says whether lines arrived since
    /// they last looked at this tab. `displayed` is whether the tab is shown.
    pub fn track_unseen_lines(&mut self, displayed: bool, cx: &App) -> bool {
        if self.is_indexing(cx) {
            return false;
        }
        let lines = self.line_count(cx);
        has_unseen_lines(&mut self.seen_lines, lines, displayed)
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

    /// Whether the file is being read for new lines (not paused).
    #[must_use]
    fn is_monitoring(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_tailing()
    }

    /// Pauses reading new lines from the file, or resumes it. While paused,
    /// the line count and the log stay as they are.
    fn toggle_pause(&self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |buffer, cx| {
            let monitoring = buffer.is_tailing();
            buffer.set_tailing(!monitoring, cx);
        });
    }

    fn jump_to_bottom(&self, cx: &mut Context<Self>) {
        self.log_view.update(cx, LogOutputView::jump_to_bottom);
    }

    /// The toolbar above the log: a short form of the file's path, and the
    /// follow, pause and jump controls. Below [`NARROW_WINDOW_WIDTH`] the
    /// buttons drop their labels and the path shows only the file name.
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
    }

    /// A 2 px bar that slides under the toolbar while the file is indexed.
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

impl Focusable for FileSessionPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for FileSessionPanel {
    fn panel_name(&self) -> &'static str {
        "FileSessionPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        trace!(path = %self.path.display(), active, "FileSessionPanel set_active");
        cx.notify();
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
        div()
            .id("file-session-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            // The log view handles these when it has focus; this covers focus
            // elsewhere in the tab, such as the toolbar.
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.log_view.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::has_unseen_lines;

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
