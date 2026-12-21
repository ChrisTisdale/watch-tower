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
    CopySelection, ExtendSelectionDown, ExtendSelectionPageDown, ExtendSelectionPageUp, ExtendSelectionUp,
    OpenSelectedResult, SelectAllRows, SelectFirstRow, SelectLastRow, SelectNextPage, SelectNextRow,
    SelectPreviousPage, SelectPreviousRow,
};
use crate::commands::registry::SEARCH_RESULTS_CONTEXT;
use crate::controls::focus_outline;
use crate::session::clipboard::finish_copy;
use crate::session::line_gutter::gutter_width;
use crate::session::line_render::shown_text;
use crate::session::log_output_view::{
    FollowChange, LogOutputView, SearchMatcher, UserScrollbar, follow_after_user_scroll, search_ranges, shows_end,
};
use crate::session::log_row::{
    HorizontalScroll, RestrictScrollAxis as _, RowContext, RowSpec, is_measure_pass, render_row,
};
use crate::session::row_selection::{Movement, RowSelection};
use crate::state::AppState;
use crate::style::{ContentMetrics, whole_rows};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::{
    App, Context, Div, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Render, Role, ScrollEvent, ScrollStrategy, Stateful, Styled as _, Task,
    TestSupportExt as _, UniformList, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use tracing::{debug, trace};
use watch_tower_config::error_field;
use watch_tower_localization::translate;
use watch_tower_search::SearchMatch;
use watch_tower_tail::{LineCopy, LineCopyError, MAX_COPY_BYTES};

#[derive(Debug)]
pub struct SearchResultsView {
    log_view: WeakEntity<LogOutputView>,
    matches: Vec<SearchMatch>,
    matcher: Option<SearchMatcher>,
    scroll_handle: UniformListScrollHandle,
    h_scroll: HorizontalScroll,
    focus_handle: FocusHandle,
    selection: RowSelection,
    follow: Follow,
    scrollbar_moved: Rc<Cell<bool>>,
    stale: bool,
    copy_task: Option<Task<()>>,
}

impl SearchResultsView {
    pub fn new(log_view: WeakEntity<LogOutputView>, cx: &Context<Self>) -> Self {
        trace!("Created a search results list");
        Self {
            log_view,
            matches: Vec::new(),
            matcher: None,
            scroll_handle: UniformListScrollHandle::new(),
            h_scroll: HorizontalScroll::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            selection: RowSelection::default(),
            // Tailing the results is its own choice, so it starts off even
            // when live search is on.
            follow: Follow::Off,
            scrollbar_moved: Rc::default(),
            stale: false,
            copy_task: None,
        }
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.matches.len()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    #[must_use]
    pub const fn current(&self) -> Option<usize> {
        self.selection.cursor
    }

    /// Dims the results, as left over from an earlier query.
    pub fn set_stale(&mut self, stale: bool, cx: &mut Context<Self>) {
        if self.stale != stale {
            self.stale = stale;
            cx.notify();
        }
    }

    pub fn set_matches(
        &mut self,
        matches: Vec<SearchMatch>,
        query_matcher: Option<SearchMatcher>,
        cx: &mut Context<Self>,
    ) {
        self.matches = matches;
        self.matcher = query_matcher;
        self.stale = false;
        self.selection.clear();
        if self.follow != Follow::Off {
            self.follow = Follow::On;
        }
        self.h_scroll.reset();
        self.scroll_to_newest();
        cx.notify();
    }

    /// Keeps the newest match in view while following, so reading older
    /// results isn't interrupted. Returns whether it was kept in view.
    pub fn append_matches(&mut self, matches: Vec<SearchMatch>, cx: &mut Context<Self>) -> bool {
        trace!(count = matches.len(), "Adding new search results");
        self.matches.extend(matches);
        let following = self.is_following();
        if following {
            self.scroll_to_newest();
        }
        cx.notify();
        following
    }

    #[must_use]
    pub const fn is_following(&self) -> bool {
        matches!(self.follow, Follow::On)
    }

    pub fn set_following(&mut self, following: bool, cx: &mut Context<Self>) {
        debug!(following, "Setting whether search results are followed");
        if following {
            self.follow = Follow::On;
            self.selection.clear();
            self.scroll_to_newest();
        } else {
            self.follow = Follow::Off;
        }
        cx.notify();
    }

    fn scroll_to_newest(&self) {
        if let Some(last) = self.matches.len().checked_sub(1) {
            self.scroll_handle
                .scroll_to_item(last, ScrollStrategy::Bottom);
        }
    }

    pub fn copy_selection(&mut self, window: &Window, cx: &Context<Self>) {
        if self.selection.is_empty() {
            debug!("No search results selected to copy");
            return;
        }
        let rows: Vec<usize> = self.selection.rows().iter().collect();
        self.copy_rows(rows, window, cx);
    }

    pub fn copy_all(&mut self, window: &Window, cx: &Context<Self>) {
        if self.matches.is_empty() {
            debug!("No search results to copy");
            return;
        }
        self.copy_rows((0..self.matches.len()).collect(), window, cx);
    }

    /// A line shown cut short is read whole from the file, as copying from
    /// the log does.
    fn copy_rows(&mut self, rows: Vec<usize>, window: &Window, cx: &Context<Self>) {
        let pieces: Vec<CopyPiece> = rows
            .into_iter()
            .filter_map(|ix| self.matches.get(ix))
            .map(|m| CopyPiece {
                shown: shown_text(&m.text, m.truncated).into_owned(),
                cut_line: m.truncated.then_some(m.line_index),
            })
            .collect();
        let plan = self.log_view.upgrade().map(|log| {
            log.read(cx).buffer().read(cx).line_copy(
                pieces
                    .iter()
                    .filter_map(|piece| piece.cut_line)
                    .map(|line| line..line + 1),
            )
        });
        let lines = pieces.len();
        let path = plan.as_ref().map(|plan| plan.path().to_owned());
        debug!(lines, "Building search results text to copy");
        self.copy_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { results_text(&pieces, plan.as_ref(), MAX_COPY_BYTES) })
                .await;
            let updated = this.update_in(cx, |this, window, cx| {
                this.copy_task = None;
                finish_copy(result, lines, path.as_deref(), window, cx);
            });
            if let Err(err) = updated {
                debug!(
                    error = error_field(&*err),
                    "Search results closed before the copy finished"
                );
            }
        }));
    }

    fn open_result(&self, row_ix: usize, cx: &mut Context<Self>) {
        let Some(line_index) = self.matches.get(row_ix).map(|m| m.line_index) else {
            return;
        };
        debug!(
            line_number = line_index + 1,
            "Showing search match in the log"
        );
        if let Err(err) = self.log_view.update(cx, |view, cx| {
            view.jump_to_line(line_index, cx);
        }) {
            // The tab closed while the result was clicked.
            debug!(
                line_number = line_index + 1,
                error = error_field(&*err),
                "Log view is no longer available"
            );
        }
    }

    /// Moves to the next or previous result, wrapping around, and shows it in the log.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let next = step_target(self.selection.cursor, forward, count);
        self.selection.select_only(next);
        self.stop_for_selection();
        self.scroll_handle
            .scroll_to_item(next, ScrollStrategy::Nearest);
        self.open_result(next, cx);
        cx.notify();
    }

    const fn stop_for_selection(&mut self) {
        if !matches!(self.follow, Follow::Off) {
            self.follow = Follow::StoppedBySelection;
        }
    }

    /// Stops or resumes following after the user scrolled, by the list's
    /// position now. Returns whether following changed; the caller notifies.
    fn apply_user_scroll(&mut self, row_height: Pixels) -> bool {
        let at_end = {
            let state = self.scroll_handle.0.borrow();
            let base = &state.base_handle;
            shows_end(-base.offset().y, base.max_offset().y, row_height / 2.0)
        };
        let stopped_by_scroll = matches!(self.follow, Follow::StoppedByScroll);
        match follow_after_user_scroll(self.is_following(), stopped_by_scroll, at_end) {
            FollowChange::Keep => false,
            FollowChange::Stop => {
                self.follow = Follow::StoppedByScroll;
                // A scroll to the newest match queued by an append must not
                // undo the user's.
                self.scroll_handle.0.borrow_mut().deferred_scroll_to_item = None;
                true
            }
            FollowChange::Resume => {
                self.follow = Follow::On;
                true
            }
        }
    }

    fn handle_row_click(&mut self, row_ix: usize, shift: bool, cmd_or_ctrl: bool, cx: &mut Context<Self>) {
        trace!(row_ix, shift, cmd_or_ctrl, "Search result row clicked");
        self.selection.click(row_ix, shift, cmd_or_ctrl);
        self.stop_for_selection();
        if !shift && !cmd_or_ctrl {
            self.open_result(row_ix, cx);
        }
        cx.notify();
    }

    fn page_rows(&self, row_height: Pixels) -> usize {
        let height = self
            .scroll_handle
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height;
        whole_rows(height, row_height).saturating_sub(1).max(1)
    }

    fn move_cursor(&mut self, movement: Movement, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let row_height = ContentMetrics::current(window, cx).row_height;
        let page = self.page_rows(row_height);
        if let Some(row) = self
            .selection
            .move_cursor(movement, extend, self.matches.len(), page, 0)
        {
            self.stop_for_selection();
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn on_cursor_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &SelectPreviousRow, window, cx| {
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
    }

    fn render_list(
        &self,
        count: usize,
        metrics: ContentMetrics,
        gutter: Pixels,
        focused: bool,
        cx: &Context<Self>,
    ) -> UniformList {
        let h_scroll = self.h_scroll.clone();
        uniform_list(
            "search-result-rows",
            count,
            cx.processor(move |view, visible_range: Range<usize>, _window, cx| {
                let mut row_cx = RowContext::new(
                    cx.theme(),
                    AppState::highlight_palette(cx),
                    AppState::highlight_rules(cx),
                    metrics.clone(),
                    gutter,
                    &h_scroll,
                    focused,
                );
                row_cx.show_tint = false;

                let mut widest = px(0.0);
                let measured_range = visible_range.clone();
                let rows = visible_range
                    .filter_map(|ix| view.matches.get(ix).map(|m| (ix, m)))
                    .map(|(ix, mat)| {
                        let row = row_cx.prepare(&shown_text(&mat.text, mat.truncated));
                        widest = widest.max(row_cx.text_width(&row.line));
                        let search = search_ranges(view.matcher.as_ref(), &row.line.text);
                        let current = view.selection.cursor == Some(ix);
                        let spec = RowSpec {
                            id: ("search-row", ix).into(),
                            line_number: mat.line_index + 1,
                            line: row.line,
                            style: row.style,
                            selected: view.selection.contains(ix),
                            cursor: current,
                            flash: None,
                            search,
                            current_search: current.then_some(0),
                        };
                        render_row(spec, &row_cx)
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
                            .test_support()
                    })
                    .collect::<Vec<_>>();
                if !is_measure_pass(&measured_range, count) {
                    view.h_scroll.set_content_width(widest);
                }
                rows
            }),
        )
        .track_scroll(&self.scroll_handle)
        .scroll_one_axis()
        .size_full()
    }
}

const fn step_target(cursor: Option<usize>, forward: bool, count: usize) -> usize {
    match (cursor, forward) {
        (None, true) => 0,
        (Some(ix), true) => (ix + 1) % count,
        (None | Some(0), false) => count - 1,
        (Some(ix), false) => ix - 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    On,
    /// Scrolled away from the newest match; scrolling back resumes.
    StoppedByScroll,
    StoppedBySelection,
    /// Turned off by hand, which new results don't change.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyPiece {
    shown: String,
    /// The row's line in the file, when the shown text was cut and the
    /// whole line is to be read in its place.
    cut_line: Option<usize>,
}

/// A cut line is replaced by its whole text from `whole_lines`; a line that
/// couldn't be read (empty) keeps its shown text.
fn results_text(pieces: &[CopyPiece], whole_lines: Option<&LineCopy>, limit: usize) -> Result<String, LineCopyError> {
    let shown: usize = pieces
        .iter()
        .filter(|piece| piece.cut_line.is_none())
        .map(|piece| piece.shown.len() + 1)
        .sum();
    if shown > limit {
        return Err(LineCopyError::TooLarge { limit });
    }
    let whole = match whole_lines {
        // Report the whole copy's limit, not what was left of it.
        Some(plan) if plan.line_count() > 0 => plan.read(limit - shown).map_err(|err| match err {
            LineCopyError::TooLarge { .. } => LineCopyError::TooLarge { limit },
            LineCopyError::Io { source } => LineCopyError::Io { source },
        })?,
        _ => Vec::new(),
    };
    let mut whole = whole.into_iter();
    let mut text = String::new();
    for (ix, piece) in pieces.iter().enumerate() {
        if ix > 0 {
            text.push('\n');
        }
        let read = piece
            .cut_line
            .and_then(|_| whole.next())
            .filter(|line| !line.is_empty());
        text.push_str(read.as_deref().unwrap_or(&piece.shown));
    }
    Ok(text)
}

impl Focusable for SearchResultsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SearchResultsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.matches.len();
        let metrics = ContentMetrics::current(window, cx);
        let row_height = metrics.row_height;
        let gutter = gutter_width(
            self.matches.last().map_or(0, |m| m.line_index + 1),
            metrics.digit_advance,
        );
        if self.scrollbar_moved.replace(false) && self.apply_user_scroll(row_height) {
            // The search bar observes this view; tell it after this frame.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        let focused = self.focus_handle.contains_focused(window, cx);
        let list = self.render_list(count, metrics, gutter, focused, cx);
        let theme = cx.theme();

        let root = div()
            .id("search-results-container")
            .role(Role::ListBox)
            .aria_label(translate!("search-results-label"))
            .key_context(SEARCH_RESULTS_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(theme.background)
            .when(self.stale, |this| this.opacity(0.5))
            .on_action(cx.listener(|this, _: &CopySelection, window, cx| {
                this.copy_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                this.selection.select_all(this.matches.len());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenSelectedResult, _, cx| {
                if let Some(row) = this.selection.cursor {
                    this.open_result(row, cx);
                }
            }));
        Self::on_cursor_actions(root, cx)
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                if this.h_scroll.handle_scroll(event, row_height) {
                    cx.notify();
                }
                let delta = event.delta.pixel_delta(row_height);
                if delta.y.abs() > delta.x.abs() && this.apply_user_scroll(row_height) {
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
            .child(list)
            .child(Scrollbar::vertical(&UserScrollbar {
                list: self.scroll_handle.clone(),
                moved: Rc::clone(&self.scrollbar_moved),
            }))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .left(gutter)
                    .h(px(12.0))
                    .child(Scrollbar::horizontal(&self.h_scroll)),
            )
            .children(focus_outline(focused, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[gpui_kit::test]
    fn appended_matches_are_followed_until_stopped(cx: &mut gpui_kit::TestAppContext) {
        let found = |line_index| SearchMatch {
            line_index,
            text: "match".into(),
            truncated: false,
        };
        let view = cx.new(|cx| SearchResultsView::new(WeakEntity::new_invalid(), cx));
        view.update(cx, |view, cx| {
            assert!(!view.is_following(), "off until asked for");
            assert!(!view.append_matches(vec![found(0)], cx));
            view.set_following(true, cx);
            assert!(view.append_matches(vec![found(0)], cx));
            view.step(true, cx);
            assert!(!view.append_matches(vec![found(1)], cx));
            assert_eq!(view.len(), 3);
            view.set_following(true, cx);
            assert_eq!(view.current(), None);
            assert!(view.append_matches(vec![found(2)], cx));

            view.step(true, cx);
            view.set_matches(vec![found(0)], None, cx);
            assert!(view.is_following(), "new results are followed");
            view.set_following(false, cx);
            view.step(true, cx);
            view.set_matches(vec![found(0)], None, cx);
            assert!(!view.is_following(), "turned off by hand");
        });
    }

    #[rstest]
    #[case::first_forward(None, true, 0)]
    #[case::first_backward(None, false, 4)]
    #[case::next(Some(1), true, 2)]
    #[case::previous(Some(1), false, 0)]
    #[case::wraps_forward(Some(4), true, 0)]
    #[case::wraps_backward(Some(0), false, 4)]
    fn stepping_wraps_around(#[case] cursor: Option<usize>, #[case] forward: bool, #[case] expected: usize) {
        assert_eq!(step_target(cursor, forward, 5), expected);
    }

    #[test]
    fn copied_results_use_whole_lines_for_cut_ones_and_respect_the_limit() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("copy.log");
        std::fs::write(&path, "zero\none whole line\ntwo\n").expect("write file");
        let index = watch_tower_tail::PagedFileIndex::open(path).expect("open index");
        let piece = |shown: &str, cut_line| CopyPiece {
            shown: shown.to_owned(),
            cut_line,
        };
        let pieces = vec![
            piece("zero", None),
            piece("one… [truncated]", Some(1)),
            piece("gone… [truncated]", Some(99)),
        ];
        let plan = index.line_copy([1..2, 99..100]);
        assert_eq!(
            results_text(&pieces, Some(&plan), MAX_COPY_BYTES).expect("copy"),
            "zero\none whole line\ngone… [truncated]"
        );
        assert!(matches!(
            results_text(&pieces, Some(&plan), 3),
            Err(LineCopyError::TooLarge { limit: 3 })
        ));
        assert!(matches!(
            results_text(&pieces, Some(&plan), 8),
            Err(LineCopyError::TooLarge { limit: 8 })
        ));
    }
}
