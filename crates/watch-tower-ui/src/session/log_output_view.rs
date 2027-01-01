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
    CopySelection, ExtendSelectionDown, ExtendSelectionPageDown, ExtendSelectionPageUp, ExtendSelectionUp,
    JumpToBottom, JumpToTop, OpenInTextEditor, ScrollLeft, ScrollRight, SelectAllRows, SelectFirstRow, SelectLastRow,
    SelectNextPage, SelectNextRow, SelectPreviousPage, SelectPreviousRow, ShowRowMenu, ToggleTailFollow,
};
use crate::commands::registry::LOG_VIEW_CONTEXT;
use crate::controls::{announcement, display_file_name, focus_outline};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast, match_ranges};
use crate::log_read::read_in_slot;
use crate::search::bar::SearchScope;
use crate::session::clipboard::finish_copy;
use crate::session::file_buffer::FileBufferModel;
use crate::session::line_gutter::gutter_width;
use crate::session::line_render::shown_text;
use crate::session::log_row::{
    HorizontalScroll, RestrictScrollAxis as _, RowAccess, RowContext, RowSpec, TEXT_PADDING, WrappedRows,
    is_measure_pass, list_option, render_row,
};
use crate::session::row_menu::{RowMenu, RowPlaces, keyboard_menu_position, menu_command, open_menu_at, uniform_rows};
use crate::session::row_selection::{Movement, RowSelection};
use crate::session::text_editor;
use crate::session::windowed_scroll::WindowedScroll;
use crate::session::wrapped_scroll::{WrappedFrame, WrappedScroll};
use crate::state::AppState;
use crate::style::{ContentMetrics, whole_rows};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, ShowContextMenu};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    MouseDownEvent, Pixels, Point, Role, ScrollEvent, ScrollStrategy, Size, Task, TestSupportExt as _, UniformList,
    Window, canvas, div, point, px, size, text, uniform_list,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, trace};
use watch_tower_config::{Toggle, error_field};
use watch_tower_localization::{format_line_number, isolate, translate};
use watch_tower_search::RegexMatcher;
use watch_tower_tail::{DisplayLine, MAX_COPY_BYTES, ReadKind, ReadProblem};

const ESTIMATED_LINE_BYTES: u64 = 80;
const FLASH_DURATION: Duration = Duration::from_millis(900);
const FLASH_OPACITY: f32 = 0.35;
/// Any lower and the rows behind compete with the label in dark themes.
const RESUME_BUTTON_OPACITY: f32 = 0.75;
/// Keeps wrapped text clear of the scroll bar.
const WRAPPED_END_PADDING: f32 = 16.0;

pub const fn follow_target(follow: bool, line_count: usize) -> Option<usize> {
    if follow {
        line_count.checked_sub(1)
    } else {
        None
    }
}

const fn unseen_lines(paused_at: Option<usize>, line_count: usize) -> usize {
    match paused_at {
        Some(paused_at) => line_count.saturating_sub(paused_at),
        None => 0,
    }
}

const fn paused_baseline(paused_at: usize, line_count: usize, first_index_done: bool) -> usize {
    if !first_index_done {
        line_count
    } else if paused_at < line_count {
        paused_at
    } else {
        line_count
    }
}

fn gutter_line_estimate(line_count: usize, indexing: bool, file_len: Option<u64>) -> usize {
    let estimate = if indexing {
        file_len.map_or(0, |len| {
            usize::try_from(len / ESTIMATED_LINE_BYTES).unwrap_or(usize::MAX)
        })
    } else {
        0
    };

    line_count.max(estimate)
}

#[must_use]
pub fn shows_end(scrolled: Pixels, max_scroll: Pixels, tolerance: Pixels) -> bool {
    max_scroll <= px(0.0) || scrolled >= max_scroll - tolerance
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowChange {
    Keep,
    Stop,
    Resume,
}

#[must_use]
pub const fn follow_after_user_scroll(following: bool, stopped_by_scroll: bool, at_end: bool) -> FollowChange {
    if following && !at_end {
        FollowChange::Stop
    } else if !following && stopped_by_scroll && at_end {
        FollowChange::Resume
    } else {
        FollowChange::Keep
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Jump {
    Top,
    Bottom,
    Line,
}

const fn follows_after_jump(jump: Jump) -> bool {
    matches!(jump, Jump::Bottom)
}

/// A jump made before the file's lines were known, to make once they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingJump {
    Top,
    Line(usize),
}

#[derive(Debug, Clone)]
struct RowFlash {
    row: usize,
    started: Instant,
}

#[derive(Debug, Clone)]
struct FlashFrame {
    row: usize,
    opacity: f32,
}

fn flash_opacity(elapsed: Duration) -> Option<f32> {
    (elapsed < FLASH_DURATION).then(|| FLASH_OPACITY * (1.0 - elapsed.as_secs_f32() / FLASH_DURATION.as_secs_f32()))
}

/// The vertical scroll bar handle of a list that can follow its end. It
/// records when the user drags the thumb or clicks the track, which
/// programmatic scrolls (applied by the list itself) never do.
#[derive(Debug, Clone)]
pub struct UserScrollbar<H> {
    pub list: H,
    pub moved: Rc<Cell<bool>>,
}

impl<H: ScrollbarHandle> ScrollbarHandle for UserScrollbar<H> {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        self.list.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.moved.set(true);
        self.list.set_offset(offset);
    }

    fn content_size(&self) -> Size<Pixels> {
        self.list.content_size()
    }
}

fn friendly_error(problem: Option<ReadProblem>, raw: &str) -> String {
    match problem {
        Some(ReadProblem::PermissionDenied) => translate!("file-error-permission"),
        Some(ReadProblem::NotFound) => translate!("file-error-not-found"),
        Some(ReadProblem::NotRegularFile) => translate!("file-not-regular"),
        Some(ReadProblem::Other) | None => raw.to_string(),
    }
}

pub type SearchMatcher = Arc<RegexMatcher>;

/// The searches whose matches a log can highlight. It shows those of the one
/// used last, or of the other if that one has no query.
#[derive(Debug)]
struct SearchHighlights {
    file: Option<SearchMatcher>,
    all_files: Option<SearchMatcher>,
    last_used: SearchScope,
}

impl Default for SearchHighlights {
    fn default() -> Self {
        Self {
            file: None,
            all_files: None,
            last_used: SearchScope::File,
        }
    }
}

impl SearchHighlights {
    fn shown(&self) -> Option<&SearchMatcher> {
        let (file, all_files) = (self.file.as_ref(), self.all_files.as_ref());
        match self.last_used {
            SearchScope::File => file.or(all_files),
            SearchScope::AllFiles => all_files.or(file),
        }
    }
}

#[must_use]
pub fn search_ranges(matcher: Option<&SearchMatcher>, text: &str) -> Vec<Range<usize>> {
    matcher.map_or_else(Vec::new, |matcher| match_ranges(matcher, text))
}

fn row_label(loaded: bool, text: &str, line_number: usize) -> String {
    let line = format_line_number(line_number);
    if !loaded {
        translate!("log-row-label-loading", { "line" => line })
    } else if text.trim().is_empty() {
        translate!("log-row-label-empty", { "line" => line })
    } else {
        translate!("log-row-label", { "text" => isolate(text), "line" => line })
    }
}

#[derive(Debug)]
pub struct LogOutputView {
    buffer: Entity<FileBufferModel>,
    scroll: WindowedScroll,
    wrapped: WrappedScroll,
    wrap_lines: Toggle,
    h_scroll: HorizontalScroll,
    focus_handle: FocusHandle,
    /// The tab's own focus, which it passes on to the log after a frame.
    tab_focus: Option<FocusHandle>,
    menu: RowMenu,
    selection: RowSelection,
    content_generation: u64,
    flash_row: Option<RowFlash>,
    follow_tail: bool,
    paused_at: Option<usize>,
    first_index_done: bool,
    pending_jump: Option<PendingJump>,
    stopped_by_scroll: bool,
    scrollbar_moved: Rc<Cell<bool>>,
    highlights: SearchHighlights,
    copy_task: Option<Task<()>>,
    follow_change: Option<bool>,
}

impl LogOutputView {
    pub fn new(buffer: Entity<FileBufferModel>, cx: &mut Context<Self>) -> Self {
        let follow_tail = AppState::log_view(cx).follow_tail.is_on();
        trace!(follow_tail, "Created a log view");
        let count = buffer.read(cx).len();

        let first_index_done = !buffer.read(cx).is_indexing();
        let content_generation = buffer.read(cx).content_generation();
        cx.observe(&buffer, |this, buf, cx| {
            let len = buf.read(cx).len();
            // A truncated or replaced file has different lines under the same
            // numbers, so a selection or flash would point at other content.
            let generation = buf.read(cx).content_generation();
            if generation != this.content_generation {
                debug!(generation, "File content replaced; clearing the selection");
                this.content_generation = generation;
                this.selection.clear();
                this.flash_row = None;
                this.wrapped.clear();
            }

            this.wrapped.lines_added(len);
            let first_index_done = this.first_index_done;
            this.paused_at = this
                .paused_at
                .map(|paused_at| paused_baseline(paused_at, len, first_index_done));

            let indexing = buf.read(cx).is_indexing();
            let just_indexed = !first_index_done && !indexing;
            this.first_index_done |= !indexing;
            let pending_jump = this.pending_jump.take_if(|_| !indexing);
            let target = follow_target(
                this.follow_tail || (just_indexed && pending_jump.is_none()),
                len,
            );

            match pending_jump {
                Some(PendingJump::Top) => this.scroll_to_row(0, ScrollStrategy::Top),
                Some(PendingJump::Line(line)) => this.show_line(line, cx),
                None => {}
            }

            if let Some(target) = target {
                trace!(line = target, "Auto-scrolling to bottom on buffer update");
                this.scroll_to_row(target, ScrollStrategy::Bottom);
            }

            cx.notify();
        })
        .detach();

        let mut view = Self {
            buffer,
            scroll: WindowedScroll::default(),
            wrapped: WrappedScroll::default(),
            wrap_lines: AppState::log_view(cx).wrap_lines,
            h_scroll: HorizontalScroll::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            tab_focus: None,
            menu: RowMenu::default(),
            selection: RowSelection::default(),
            content_generation,
            flash_row: None,
            follow_tail,
            paused_at: (!follow_tail).then_some(count),
            first_index_done,
            pending_jump: None,
            stopped_by_scroll: false,
            scrollbar_moved: Rc::default(),
            highlights: SearchHighlights::default(),
            copy_task: None,
            follow_change: None,
        };

        // A log is read from the end: start there whether or not it follows.
        if let Some(target) = count.checked_sub(1) {
            view.scroll_to_row(target, ScrollStrategy::Bottom);
        }

        view
    }

    fn scroll_to_row(&mut self, row: usize, strategy: ScrollStrategy) {
        self.scroll.scroll_to_row(row, strategy);
        self.wrapped.scroll_to_line(row, strategy);
    }

    /// Turns wrapping on or off, with the same line in view.
    fn set_wrap_lines(&mut self, wrap_lines: Toggle, cx: &App) {
        debug!(%wrap_lines, "Wrapping long lines changed");
        self.wrap_lines = wrap_lines;
        if wrap_lines.is_on() {
            self.h_scroll.set_content_width(px(0.0));
        }

        if self.follow_tail {
            if let Some(last) = self.buffer.read(cx).len().checked_sub(1) {
                self.scroll_to_row(last, ScrollStrategy::Bottom);
            }
        } else if wrap_lines.is_off() {
            let (line, strategy) = self.wrapped.target();
            self.scroll.scroll_to_row(line, strategy);
        } else if !self.scroll.is_scrolling_to_row() {
            let (top, scrolled_out) = self.scroll.top();
            self.wrapped.start_at(top, scrolled_out);
        }
    }

    #[must_use]
    pub const fn is_following(&self) -> bool {
        self.follow_tail
    }

    pub fn set_search_matcher(&mut self, matcher: Option<SearchMatcher>, cx: &mut Context<Self>) {
        self.highlights.file = matcher;
        cx.notify();
    }

    pub fn set_all_files_matcher(&mut self, matcher: Option<SearchMatcher>, cx: &mut Context<Self>) {
        self.highlights.all_files = matcher;
        cx.notify();
    }

    pub fn highlight_search(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if self.highlights.last_used != scope {
            debug!(?scope, "Highlighting another search's matches");
            self.highlights.last_used = scope;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.handle_row_click(row, false, false, cx);
    }

    #[cfg(test)]
    pub(crate) const fn scroll(&self) -> &WindowedScroll {
        &self.scroll
    }

    #[cfg(test)]
    pub(crate) fn select_line(&mut self, line: usize) {
        self.selection.select_for_menu(line);
    }

    #[cfg(test)]
    pub(crate) const fn wrapped(&self) -> &WrappedScroll {
        &self.wrapped
    }

    #[cfg(test)]
    pub(crate) fn position(&self) -> (Pixels, Vec<usize>) {
        (
            -self.scroll.offset().y,
            self.selection.rows().iter().collect(),
        )
    }

    #[cfg(test)]
    pub(crate) fn highlighted<'a>(&self, text: &'a str) -> Vec<&'a str> {
        search_ranges(self.highlights.shown(), text)
            .into_iter()
            .filter_map(|range| text.get(range))
            .collect()
    }

    pub fn set_follow_tail(&mut self, follow: bool, cx: &mut Context<Self>) {
        debug!(
            follow_tail = follow,
            "Following the end of the file changed"
        );

        self.stopped_by_scroll = false;
        self.pending_jump = None;
        if follow == self.follow_tail {
            if follow {
                self.scroll_to_end(cx);
            }

            return;
        }

        self.follow_tail = follow;
        self.follow_change = Some(follow);
        if follow {
            self.paused_at = None;
            self.scroll_to_end(cx);
        } else {
            self.paused_at = Some(self.buffer.read(cx).len());
            cx.notify();
        }
    }

    fn list_shows_end(&self, row_height: Pixels) -> bool {
        shows_end(
            self.scroll.scrolled(),
            self.scroll.max_scroll(),
            row_height / 2.0,
        )
    }

    /// Stops or resumes following after the user scrolled, by whether the end
    /// is in view now. Returns whether following changed; the caller notifies.
    /// Programmatic scrolls don't come here, so they never change it.
    fn apply_user_scroll(&mut self, at_end: bool, cx: &App) -> bool {
        // The user has chosen what to look at since the jump.
        self.pending_jump = None;
        match follow_after_user_scroll(self.follow_tail, self.stopped_by_scroll, at_end) {
            FollowChange::Keep => false,
            FollowChange::Stop => {
                debug!("Scrolled away from the end; no longer following");
                self.follow_tail = false;
                self.follow_change = Some(false);
                self.stopped_by_scroll = true;
                self.paused_at = Some(self.buffer.read(cx).len());
                // A scroll to the end queued by a write must not undo the user's.
                self.scroll.cancel_scroll_to_row();
                true
            }
            FollowChange::Resume => {
                debug!("Scrolled back to the end; following again");
                self.follow_tail = true;
                self.follow_change = Some(true);
                self.stopped_by_scroll = false;
                self.paused_at = None;
                true
            }
        }
    }

    pub fn jump_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.set_follow_tail(follows_after_jump(Jump::Bottom), cx);
    }

    pub fn moved_to_window(&mut self, cx: &mut Context<Self>) {
        if self.follow_tail {
            self.scroll_to_end(cx);
        }
    }

    fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        let count = self.buffer.read(cx).len();
        trace!(line_count = count, "Scrolling to the end of the log");
        if count > 0 {
            self.scroll_to_row(count - 1, ScrollStrategy::Bottom);
        }

        cx.notify();
    }

    pub fn jump_to_top(&mut self, cx: &mut Context<Self>) {
        self.set_follow_tail(follows_after_jump(Jump::Top), cx);
        self.pending_jump = (!self.first_index_done).then_some(PendingJump::Top);
        self.scroll_to_row(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn jump_to_line(&mut self, line_index: usize, cx: &mut Context<Self>) {
        debug!(line_index, "Jumping to a line");
        self.set_follow_tail(follows_after_jump(Jump::Line), cx);
        if self.buffer.read(cx).is_indexing() {
            // The line may not be known yet, and the end of indexing scrolls
            // to the end of the file or clears the selection.
            trace!(
                line_index,
                "Still reading the file; jumping once it is read"
            );

            self.pending_jump = Some(PendingJump::Line(line_index));
        } else {
            self.show_line(line_index, cx);
        }

        cx.notify();
    }

    /// Selects, flashes and centers a line, or the last one if the file has
    /// fewer lines.
    fn show_line(&mut self, line_index: usize, cx: &App) {
        let Some(last) = self.buffer.read(cx).len().checked_sub(1) else {
            debug!(line_index, "The file has no lines to jump to");
            return;
        };

        let line_index = line_index.min(last);
        self.selection.select_only(line_index);
        self.flash_row = Some(RowFlash {
            row: line_index,
            started: Instant::now(),
        });

        self.scroll_to_row(line_index, ScrollStrategy::Center);
    }

    pub fn copy_selection(&mut self, window: &Window, cx: &Context<Self>) {
        if self.selection.is_empty() {
            debug!("Nothing selected to copy");
            return;
        }

        let plan = self
            .buffer
            .read(cx)
            .line_copy(self.selection.rows().ranges().iter().cloned());

        let lines = plan.line_count();
        let path = plan.path().to_owned();
        let generation = self.content_generation;
        debug!(lines, "Reading selected log rows to copy");
        self.copy_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read_in_slot(
                std::slice::from_ref(&path),
                ReadKind::Copy,
                cx.background_executor(),
                || {},
                move |control| plan.read(MAX_COPY_BYTES, control),
            )
            .await;

            let result = read.unwrap_or_else(|stalled| Err(stalled.into()));

            let updated = this.update_in(cx, |this, window, cx| {
                this.copy_task = None;
                // The file was replaced while reading: the lines may not be the selected ones.
                if this.content_generation != generation {
                    debug!("File content replaced during copy; dropping it");
                    return;
                }

                finish_copy(
                    result.map(|spans| spans.join("\n")),
                    lines,
                    Some(&path),
                    window,
                    cx,
                );
            });

            if let Err(err) = updated {
                debug!(
                    error = error_field(&*err),
                    "Log view closed before the copy finished"
                );
            }
        }));
    }

    fn handle_row_click(&mut self, row_ix: usize, shift: bool, cmd_or_ctrl: bool, cx: &mut Context<Self>) {
        trace!(row_ix, shift, cmd_or_ctrl, "Log row clicked");
        self.selection.click(row_ix, shift, cmd_or_ctrl);
        self.flash_row = None;
        cx.notify();
    }

    fn show_menu_from_keyboard(&mut self, window: &Window, cx: &mut Context<Self>) {
        let rows = if self.wrap_lines.is_on() {
            self.wrapped_places()
        } else {
            let row_height = ContentMetrics::current(window, cx).row_height;
            uniform_rows(self.scroll.list(), self.scroll.first(), row_height)
        };

        let position = keyboard_menu_position(
            &self.selection,
            &rows,
            &self.h_scroll,
            window.mouse_position(),
        );

        drop(rows);
        self.menu.opening_from_keyboard = true;
        let view = cx.entity();
        window.defer(cx, move |window, cx| {
            open_menu_at(position, window, cx);
            view.update(cx, |this, _| this.menu.opening_from_keyboard = false);
        });
    }

    /// A line that goes on below the view ends at the bottom of the view.
    pub(crate) fn wrapped_places(&self) -> RowPlaces<'_> {
        let view = self.wrapped.view();
        RowPlaces {
            view,
            bottom: Box::new(move |line| {
                let shown = self
                    .wrapped
                    .shown()
                    .iter()
                    .find(|shown| shown.line == line)?;

                Some((view.top() + shown.top + shown.height).min(view.bottom()))
            }),
        }
    }

    fn handle_row_right_click(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        trace!(row_ix, "Log row right-clicked");
        self.selection.select_for_menu(row_ix);
        self.flash_row = None;
        cx.notify();
    }

    pub(crate) fn shows_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
            || self.menu.is_focused(window)
            || self
                .tab_focus
                .as_ref()
                .is_some_and(|tab| tab.is_focused(window))
    }

    pub fn set_tab_focus(&mut self, focus: FocusHandle) {
        self.tab_focus = Some(focus);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let count = self.buffer.read(cx).len();
        self.selection.select_all(count);
        cx.notify();
    }

    fn row_menu(menu: PopupMenu, log: &Entity<Self>, cx: &mut App) -> PopupMenu {
        let menu_focus = menu.focus_handle(cx);
        log.update(cx, |this, _| this.menu.focus = Some(menu_focus));
        let view = log.read(cx);
        menu.item(
            menu_command(
                translate!("menu-copy"),
                CopySelection,
                log,
                |this, window, cx| {
                    this.copy_selection(window, cx);
                },
            )
            .disabled(view.selection.is_empty()),
        )
        .item(
            menu_command(
                translate!("menu-select-all"),
                SelectAllRows,
                log,
                |this, _, cx| {
                    this.select_all(cx);
                },
            )
            .disabled(view.buffer.read(cx).is_empty()),
        )
        .separator()
        .item(menu_command(
            translate!("menu-open-in-text-editor"),
            OpenInTextEditor,
            log,
            |this, window, cx| text_editor::open(this.buffer.read(cx).path().to_path_buf(), window, cx),
        ))
    }

    fn page_rows(&self, row_height: Pixels) -> usize {
        if self.wrap_lines.is_on() {
            return self.wrapped.shown().len().saturating_sub(1).max(1);
        }

        let height = self.scroll.viewport_bounds().size.height;
        whole_rows(height, row_height).saturating_sub(1).max(1)
    }

    fn scroll_columns(&self, left: bool, window: &Window, cx: &mut Context<Self>) {
        let advance = ContentMetrics::current(window, cx).char_advance;
        if self.h_scroll.scroll_by_columns(left, advance) {
            cx.notify();
        }
    }

    /// Scrolls through a wrapped line that is taller than the view, whose other
    /// rows the cursor can't reach. Returns whether there was more of it.
    fn page_in_line(&mut self, movement: Movement, row_height: Pixels) -> bool {
        let height = self.wrapped.view().size.height;
        let Some(shown) = self.wrapped.shown().iter().find(|shown| {
            self.wrap_lines.is_on() && Some(shown.line) == self.selection.cursor && shown.height > height
        }) else {
            return false;
        };

        let page = (height - row_height).max(row_height);
        let distance = match movement {
            Movement::PageDown => page.min(shown.top + shown.height - height).max(px(0.0)),
            Movement::PageUp => -page.min(-shown.top).max(px(0.0)),
            _ => return false,
        };

        let more = distance.abs() >= px(1.0);
        if more {
            self.wrapped.scroll_by(distance);
        }

        more
    }

    fn move_cursor(&mut self, movement: Movement, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let row_height = ContentMetrics::current(window, cx).row_height;
        if !extend && self.page_in_line(movement, row_height) {
            cx.notify();
            return;
        }

        let count = self.buffer.read(cx).len();
        let page = self.page_rows(row_height);
        let fallback = if self.wrap_lines.is_on() {
            self.wrapped.top_line()
        } else {
            self.scroll.top_row()
        };

        if let Some(row) = self
            .selection
            .move_cursor(movement, extend, count, page, fallback)
        {
            // Moving through the log means reading it, so stop following.
            if self.follow_tail && !matches!(movement, Movement::Last) {
                self.set_follow_tail(false, cx);
            }

            self.flash_row = None;
            self.scroll_to_row(row, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn resume_control(&self, line_count: usize, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.follow_tail || !self.first_index_done {
            return None;
        }

        let unseen = unseen_lines(self.paused_at, line_count);
        let theme = cx.theme();
        let fill = theme.button_primary.opacity(RESUME_BUTTON_OPACITY);
        let label = ensure_contrast(
            theme.button_primary_foreground,
            theme.background.blend(fill),
            MIN_TEXT_CONTRAST,
        );

        Some(
            h_flex()
                .absolute()
                .bottom_4()
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    Button::new("resume-follow")
                        .small()
                        .primary()
                        .rounded_full()
                        .px_3()
                        .py_1()
                        // No shadow: it would show through the fill.
                        .bg(fill)
                        .text_color(label)
                        .icon(IconName::ArrowDown)
                        .label(translate!("follow-resume", { "count" => unseen }))
                        .tooltip_with_action(translate!("follow-resume-tooltip"), &ToggleTailFollow, None)
                        .on_click(cx.listener(|this, _, _, cx| this.set_follow_tail(true, cx))),
                ),
        )
    }

    fn follow_status(&self) -> impl IntoElement {
        let status = match self.follow_change {
            None => String::new(),
            Some(true) => translate!("follow-on"),
            Some(false) => translate!("follow-off"),
        };

        announcement("follow-status", status)
    }

    fn unresponsive_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let model = self.buffer.read(cx);
        if !model.is_unresponsive() {
            return None;
        }

        let name = isolate(&display_file_name(model.path()));
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        Some(
            h_flex()
                .id("file-not-responding")
                .m_2()
                .px_3()
                .py_2()
                .gap_3()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(theme.warning.opacity(0.4))
                .bg(theme.background.blend(theme.warning.opacity(0.08)))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .small()
                        .text_color(theme.warning),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            LiveRegion::new(
                                "file-not-responding-text",
                                translate!("file-not-responding", { "name" => name }),
                            )
                            .assertive()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ensure_contrast(
                                theme.warning,
                                theme.background,
                                MIN_TEXT_CONTRAST,
                            )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(text!(translate!("file-not-responding-hint"))),
                        ),
                )
                .test_support(),
        )
    }

    fn error_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let model = self.buffer.read(cx);
        if model.is_unresponsive() {
            return None;
        }

        let error = model.last_error()?;
        let name = isolate(&display_file_name(model.path()));
        let reason = friendly_error(model.last_problem(), error);
        let theme = cx.theme();
        let buffer = self.buffer.clone();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        Some(
            h_flex()
                .id("file-read-error")
                .m_2()
                .px_3()
                .py_2()
                .gap_3()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(theme.danger.opacity(0.4))
                .bg(theme.background.blend(theme.danger.opacity(0.08)))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .small()
                        .text_color(theme.danger),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            LiveRegion::new(
                                "file-read-error-text",
                                translate!("file-read-error", { "name" => name, "error" => reason }),
                            )
                            .assertive()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ensure_contrast(
                                theme.danger,
                                theme.background,
                                MIN_TEXT_CONTRAST,
                            )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(text!(translate!("file-read-error-retry-hint"))),
                        ),
                )
                .child(
                    Button::new("retry-file-read")
                        .small()
                        .outline()
                        .label(translate!("file-read-retry"))
                        .on_click(move |_, _, cx| {
                            buffer.update(cx, FileBufferModel::refresh_from_disk);
                        }),
                ),
        )
    }

    fn empty_message(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let model = self.buffer.read(cx);
        if model.is_indexing() || !model.is_empty() {
            return None;
        }

        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        let name = isolate(&display_file_name(model.path()));
        let (title, detail) = if model.last_error().is_some() {
            (
                translate!("file-unreadable-title", { "name" => name }),
                translate!("file-unreadable-detail"),
            )
        } else {
            (
                translate!("file-empty-title", { "name" => name }),
                translate!("file-empty-detail"),
            )
        };

        Some(
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(32.0))
                        .text_color(muted),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::MEDIUM)
                        .child(text!(title)),
                )
                .child(div().text_sm().text_color(muted).child(text!(detail))),
        )
    }

    fn container(&self, line_count: usize, cx: &Context<Self>) -> impl ParentElement + IntoElement {
        div()
            .id("log-output-container")
            .role(Role::ListBox)
            .aria_label(translate!("log-view-label"))
            .aria_size_of_set(line_count)
            .key_context(LOG_VIEW_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &CopySelection, window, cx| {
                this.copy_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowRowMenu, window, cx| {
                this.show_menu_from_keyboard(window, cx);
            }))
            // Its fixed key would open the menu even after the shortcut was changed.
            .on_action(|_: &ShowContextMenu, _, _| {})
            .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                this.select_all(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTailFollow, _, cx| {
                this.set_follow_tail(!this.follow_tail, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpToBottom, _, cx| {
                this.jump_to_bottom(cx);
            }))
            .on_action(cx.listener(|this, _: &JumpToTop, _, cx| this.jump_to_top(cx)))
            .on_action(cx.listener(|this, _: &SelectPreviousRow, window, cx| {
                this.move_cursor(Movement::Up, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNextRow, window, cx| {
                this.move_cursor(Movement::Down, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPreviousPage, window, cx| {
                this.move_cursor(Movement::PageUp, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNextPage, window, cx| {
                this.move_cursor(Movement::PageDown, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectFirstRow, window, cx| {
                this.move_cursor(Movement::First, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLastRow, window, cx| {
                this.move_cursor(Movement::Last, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExtendSelectionUp, window, cx| {
                this.move_cursor(Movement::Up, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExtendSelectionDown, window, cx| {
                this.move_cursor(Movement::Down, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExtendSelectionPageUp, window, cx| {
                this.move_cursor(Movement::PageUp, true, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ExtendSelectionPageDown, window, cx| {
                    this.move_cursor(Movement::PageDown, true, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ScrollLeft, window, cx| this.scroll_columns(true, window, cx)))
            .on_action(cx.listener(|this, _: &ScrollRight, window, cx| this.scroll_columns(false, window, cx)))
            .children(self.unresponsive_banner(cx))
            .children(self.error_banner(cx))
            .context_menu({
                let log = cx.entity();
                move |menu, _, cx| Self::row_menu(menu, &log, cx)
            })
    }
}

impl Focusable for LogOutputView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl LogOutputView {
    fn current_flash(&mut self, window: &Window, cx: &App) -> Option<FlashFrame> {
        let flash = self.flash_row.as_ref().and_then(|flash| {
            let opacity = flash_opacity(flash.started.elapsed());
            if opacity.is_some() && !cx.reduce_motion() {
                window.request_animation_frame();
            }

            opacity.map(|opacity| FlashFrame {
                row: flash.row,
                opacity,
            })
        });

        if flash.is_none() {
            self.flash_row = None;
        }

        flash
    }

    /// The element of a line, and how wide its text is.
    fn row(
        &self,
        ix: usize,
        raw: Option<&DisplayLine>,
        wrapped: Option<WrappedRows>,
        row_cx: &RowContext,
        flash: Option<&FlashFrame>,
        cx: &Context<Self>,
    ) -> (AnyElement, Pixels) {
        let shown = raw.map(|raw| shown_text(&raw.text, raw.truncated));
        let row = row_cx.prepare(shown.as_deref().unwrap_or_default());
        let width = row_cx.text_width(&row.line);
        let search = search_ranges(self.highlights.shown(), &row.line.text);
        let access = RowAccess {
            label: row_label(raw.is_some(), &row.line.text, ix + 1),
            description: None,
            index: ix,
            selected: self.selection.contains(ix),
            cursor: self.selection.cursor == Some(ix),
        };

        let spec = RowSpec {
            id: ("log-row", ix).into(),
            line_number: ix + 1,
            line: row.line,
            style: row.style,
            selected: access.selected,
            cursor: self.selection.marked_cursor() == Some(ix),
            flash: flash.and_then(|frame| (frame.row == ix).then_some(frame.opacity)),
            search,
            current_search: None,
            wrapped,
        };

        let log = cx.entity();
        let choose = move |window: &mut Window, cx: &mut App| {
            log.update(cx, |this, cx| {
                window.focus(&this.focus_handle, cx);
                this.handle_row_click(ix, false, false, cx);
            });
        };

        let element = list_option(render_row(spec, row_cx), access, choose)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.handle_row_click(
                        ix,
                        ev.modifiers.shift,
                        ev.modifiers.platform || ev.modifiers.control,
                        cx,
                    );
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    if !this.menu.opening_from_keyboard {
                        window.focus(&this.focus_handle, cx);
                        this.handle_row_right_click(ix, cx);
                    }
                }),
            )
            .test_support()
            .into_any_element();

        (element, width)
    }

    /// The elements of the wrapped lines in view, and how far below its top
    /// each one starts.
    fn wrapped_rows(
        &mut self,
        bounds: Bounds<Pixels>,
        metrics: &ContentMetrics,
        gutter: Pixels,
        flash: Option<&FlashFrame>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Pixels, AnyElement)> {
        let buffer = self.buffer.clone();
        let line_count = buffer.read(cx).len();
        let frame = WrappedFrame {
            bounds,
            text_width: bounds.size.width - gutter - px(TEXT_PADDING + WRAPPED_END_PADDING),
            line_count,
            metrics,
        };

        let text_system = Arc::clone(cx.text_system());
        let at_end = self.wrapped.prepare(
            &frame,
            &mut |line| {
                buffer
                    .update(cx, |buffer, cx| buffer.display_lines(line..line + 1, cx))
                    .pop()
                    .flatten()
            },
            &text_system,
        );

        if let Some(at_end) = at_end {
            if self.apply_user_scroll(at_end, cx) {
                // The toolbar observes this view; tell it after this frame.
                cx.defer_in(window, |_, _, cx| cx.notify());
            }

            if self.follow_tail && line_count > 0 {
                self.wrapped
                    .scroll_to_line(line_count - 1, ScrollStrategy::Bottom);
            }
        }

        let row_cx = RowContext::new(
            cx.theme(),
            AppState::highlight_palette(cx),
            AppState::highlight_rules(cx),
            metrics.clone(),
            gutter,
            &self.h_scroll,
            self.shows_focus(window, cx),
        );

        self.wrapped
            .shown()
            .iter()
            .map(|shown| {
                let rows = WrappedRows {
                    starts: Rc::clone(&shown.starts),
                    shown: shown.rows.clone(),
                };

                let (row, _) = self.row(
                    shown.line,
                    shown.text.as_ref(),
                    Some(rows),
                    &row_cx,
                    flash,
                    cx,
                );

                (shown.top, row)
            })
            .collect()
    }

    fn render_wrapped(
        metrics: ContentMetrics,
        gutter: Pixels,
        flash: Option<FlashFrame>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let log = cx.entity();
        canvas(
            move |bounds, window, cx| {
                let rows = log.update(cx, |this, cx| {
                    this.wrapped_rows(bounds, &metrics, gutter, flash.as_ref(), window, cx)
                });

                let space = size(
                    AvailableSpace::Definite(bounds.size.width),
                    AvailableSpace::MinContent,
                );

                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    rows.into_iter()
                        .map(|(top, mut row)| {
                            row.prepaint_as_root(bounds.origin + point(px(0.0), top), space, window, cx);
                            row
                        })
                        .collect::<Vec<_>>()
                })
            },
            |bounds, rows, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for mut row in rows {
                        row.paint(window, cx);
                    }
                });
            },
        )
        .size_full()
    }

    fn render_list(
        &self,
        line_count: usize,
        metrics: ContentMetrics,
        gutter: Pixels,
        focused: bool,
        flash: Option<FlashFrame>,
        cx: &Context<Self>,
    ) -> UniformList {
        let h_scroll = self.h_scroll.clone();
        let listed = self.scroll.prepare(line_count, metrics.row_height);
        let first = self.scroll.first();
        uniform_list(
            "log-rows",
            listed,
            cx.processor(move |view, listed_range: Range<usize>, _window, cx| {
                // Read each frame, so a change to the rules or the theme
                // restyles the rows at the next redraw.
                let row_cx = RowContext::new(
                    cx.theme(),
                    AppState::highlight_palette(cx),
                    AppState::highlight_rules(cx),
                    metrics.clone(),
                    gutter,
                    &h_scroll,
                    focused,
                );

                let visible_range = first + listed_range.start..first + listed_range.end;
                // Rows whose page is still being read draw empty until it arrives.
                let lines = view
                    .buffer
                    .update(cx, |buf, cx| buf.display_lines(visible_range.clone(), cx));

                let all_loaded = lines.iter().all(Option::is_some);
                let mut widest = px(0.0);
                let rows = visible_range
                    .zip(lines)
                    .map(|(ix, raw)| {
                        let (row, width) = view.row(ix, raw.as_ref(), None, &row_cx, flash.as_ref(), cx);
                        widest = widest.max(width);
                        row
                    })
                    .collect::<Vec<_>>();

                if is_measure_pass(&listed_range, listed) {
                    // Only one row: its width says nothing about the others.
                } else if all_loaded {
                    view.h_scroll.set_content_width(widest);
                } else {
                    view.h_scroll.grow_content_width(widest);
                }

                rows
            }),
        )
        .track_scroll(self.scroll.list())
        .scroll_one_axis()
        .size_full()
    }
}

impl Render for LogOutputView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line_count = self.buffer.read(cx).len();
        let metrics = ContentMetrics::current(window, cx);
        let row_height = metrics.row_height;
        let (indexing, file_len) = {
            let model = self.buffer.read(cx);
            (model.is_indexing(), model.file_len())
        };

        let gutter = gutter_width(
            gutter_line_estimate(line_count, indexing, file_len),
            metrics.digit_advance,
        );

        let wrap_lines = AppState::log_view(cx).wrap_lines;
        if wrap_lines != self.wrap_lines {
            self.set_wrap_lines(wrap_lines, cx);
        }

        let wraps = wrap_lines.is_on();
        if self.scrollbar_moved.replace(false) && self.apply_user_scroll(self.list_shows_end(row_height), cx) {
            // The toolbar observes this view; tell it after this frame.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }

        let focused = self.shows_focus(window, cx);
        let flash = self.current_flash(window, cx);
        let (wrapped, list) = if wraps {
            let wrapped = Self::render_wrapped(metrics, gutter, flash, cx);
            (Some(wrapped), None)
        } else {
            let list = self.render_list(line_count, metrics, gutter, focused, flash, cx);
            (None, Some(list))
        };

        self.container(line_count, cx).child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .relative()
                .overflow_hidden()
                .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                    let delta = event.delta.pixel_delta(row_height);
                    let vertical = delta.y.abs() > delta.x.abs();
                    if this.wrap_lines.is_on() {
                        if vertical {
                            this.wrapped.scroll_by(-delta.y);
                            cx.notify();
                        }

                        return;
                    }

                    if this.h_scroll.handle_scroll(event, row_height) {
                        cx.notify();
                    }

                    // The list has already moved by a vertical wheel or
                    // trackpad scroll (it handles the event first).
                    if vertical && this.apply_user_scroll(this.list_shows_end(row_height), cx) {
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .left(gutter)
                        .child(self.h_scroll.measure()),
                )
                .children(wrapped)
                .children(list)
                .child(if wraps {
                    Scrollbar::vertical(self.wrapped.bar())
                } else {
                    Scrollbar::vertical(&UserScrollbar {
                        list: self.scroll.clone(),
                        moved: Rc::clone(&self.scrollbar_moved),
                    })
                })
                .when(!wraps, |area| {
                    area.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .left(gutter)
                            .h(px(12.0))
                            .child(Scrollbar::horizontal(&self.h_scroll)),
                    )
                })
                .children(self.empty_message(cx))
                .child(self.follow_status())
                .children(self.resume_control(line_count, cx))
                .children(focus_outline(focused, window, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn open_unread(cx: &mut TestAppContext, lines: usize) -> (tempfile::TempDir, Entity<LogOutputView>) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "line\n".repeat(lines)).expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path, cx));
        let view = cx.new(|cx| LogOutputView::new(buffer, cx));
        (tmp, view)
    }

    fn scroll_target(view: &LogOutputView) -> Option<usize> {
        view.scroll.target()
    }

    fn check_early_jump(cx: &mut TestAppContext, line: usize, shown: usize) {
        let (_tmp, view) = open_unread(cx, 300);
        view.update(cx, |view, cx| {
            assert!(!view.first_index_done, "not read yet");
            view.jump_to_line(line, cx);
        });

        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.first_index_done);
            assert_eq!(view.selection.cursor, Some(shown));
            assert_eq!(scroll_target(view), Some(shown));
            assert_eq!(view.pending_jump, None);
            assert!(!view.is_following());
        });
    }

    #[gpui_kit::test]
    fn a_jump_while_the_file_loads_is_made_once_it_is_read(cx: &mut TestAppContext) {
        check_early_jump(cx, 120, 120);
    }

    #[gpui_kit::test]
    fn a_jump_past_the_end_shows_the_last_line(cx: &mut TestAppContext) {
        check_early_jump(cx, 900, 299);
    }

    #[gpui_kit::test]
    fn the_last_choice_made_while_the_file_loads_wins(cx: &mut TestAppContext) {
        let (_tmp, view) = open_unread(cx, 300);
        view.update(cx, |view, cx| {
            view.jump_to_line(120, cx);
            view.jump_to_bottom(cx);
        });

        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.selection.cursor, None);
            assert_eq!(scroll_target(view), Some(299));
        });
    }

    #[gpui_kit::test]
    fn a_jump_while_the_file_is_read_in_another_encoding_is_made_after_it(cx: &mut TestAppContext) {
        let (_tmp, view) = open_unread(cx, 300);
        cx.run_until_parked();
        let western = watch_tower_tail::TextEncoding::from_name("windows-1252").expect("known");
        let buffer = view.read_with(cx, |view, _| view.buffer.clone());
        buffer.update(cx, |buffer, cx| {
            buffer.set_encoding(watch_tower_tail::EncodingChoice::Use(western), cx);
        });

        view.update(cx, |view, cx| view.jump_to_line(120, cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.selection.cursor, Some(120));
            assert_eq!(scroll_target(view), Some(120));
            assert_eq!(view.pending_jump, None);
        });
    }

    #[test]
    fn the_navigation_flash_fades_out() {
        assert_eq!(flash_opacity(Duration::ZERO), Some(FLASH_OPACITY));
        let half = flash_opacity(FLASH_DURATION / 2).expect("still flashing");
        assert!((half - FLASH_OPACITY / 2.0).abs() < 0.01);
        assert_eq!(flash_opacity(FLASH_DURATION), None);
    }

    #[test]
    fn search_ranges_mark_every_match() {
        let matcher = Arc::new(
            watch_tower_search::build_matcher(&watch_tower_config::MatchOptions::default(), "error").expect("matcher"),
        );

        assert_eq!(
            search_ranges(Some(&matcher), "ERROR then error"),
            [0..5, 11..16]
        );
        assert_eq!(search_ranges(None, "ERROR"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn following_targets_the_last_line_on_open_and_after_appends() {
        assert_eq!(follow_target(true, 0), None);
        assert_eq!(follow_target(true, 1), Some(0));
        assert_eq!(follow_target(true, 100), Some(99));
        assert_eq!(follow_target(true, 103), Some(102));
        assert_eq!(follow_target(false, 103), None);
    }

    #[rstest::rstest]
    #[case::at_the_end(px(500.0), px(500.0), true)]
    #[case::within_half_a_row(px(493.0), px(500.0), true)]
    #[case::a_row_up(px(484.0), px(500.0), false)]
    #[case::at_the_top(px(0.0), px(500.0), false)]
    #[case::too_short_to_scroll(px(0.0), px(0.0), true)]
    fn the_end_is_shown_within_half_a_row(
        #[case] scrolled: Pixels,
        #[case] max_scroll: Pixels,
        #[case] expected: bool,
    ) {
        assert_eq!(shows_end(scrolled, max_scroll, px(8.0)), expected);
    }

    #[rstest::rstest]
    #[case::scrolling_up_stops_following(true, false, false, FollowChange::Stop)]
    #[case::scrolling_at_the_end_keeps_following(true, false, true, FollowChange::Keep)]
    #[case::back_at_the_end_resumes(false, true, true, FollowChange::Resume)]
    #[case::still_away_stays_stopped(false, true, false, FollowChange::Keep)]
    #[case::turned_off_by_hand_stays_off(false, false, true, FollowChange::Keep)]
    fn user_scrolls_stop_and_resume_following(
        #[case] following: bool,
        #[case] stopped_by_scroll: bool,
        #[case] at_end: bool,
        #[case] expected: FollowChange,
    ) {
        assert_eq!(
            follow_after_user_scroll(following, stopped_by_scroll, at_end),
            expected
        );
    }

    #[rstest::rstest]
    #[case::bottom_follows(Jump::Bottom, true)]
    #[case::top_stops_following(Jump::Top, false)]
    #[case::line_stops_following(Jump::Line, false)]
    fn jumps_set_following(#[case] jump: Jump, #[case] expected: bool) {
        assert_eq!(follows_after_jump(jump), expected);
    }

    #[test]
    fn counts_lines_added_since_following_stopped() {
        assert_eq!(unseen_lines(None, 50), 0);
        assert_eq!(unseen_lines(Some(40), 40), 0);
        assert_eq!(unseen_lines(Some(40), 77), 37);
        assert_eq!(unseen_lines(Some(40), 10), 0);
    }

    #[test]
    fn unseen_lines_start_after_the_first_index() {
        assert_eq!(paused_baseline(0, 1_240, false), 1_240);
        assert_eq!(paused_baseline(1_240, 1_277, true), 1_240);
        assert_eq!(paused_baseline(1_240, 10, true), 10);
    }

    #[test]
    fn the_gutter_is_sized_from_the_file_while_indexing() {
        assert_eq!(gutter_line_estimate(40, true, Some(400_000_000)), 5_000_000);
        assert_eq!(gutter_line_estimate(40, false, Some(400_000_000)), 40);
        assert_eq!(gutter_line_estimate(4_000_000, true, Some(800)), 4_000_000);
        assert_eq!(gutter_line_estimate(0, true, None), 0);
    }
}
