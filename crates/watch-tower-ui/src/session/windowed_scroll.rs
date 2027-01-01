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

//! Scrolling a list with more rows than pixel offsets can place.

use crate::style::whole_rows;
use gpui_kit::component::scroll::ScrollbarHandle;
use gpui_kit::{Bounds, Pixels, Point, ScrollStrategy, Size, UniformListScrollHandle, point, px, size};
use std::cell::Cell;
use std::rc::Rc;

/// The most rows given to the list at once. Its offset is an `f32`, which
/// stops taking small scrolls after some hundred thousand rows.
const WINDOW_ROWS: usize = 50_000;

/// How near to an end of the window the view may come before the window moves.
/// It has to be more than one event scrolls.
const WINDOW_MARGIN: usize = WINDOW_ROWS / 4;

/// The scroll position of a list of any length, drawn by a `uniform_list` that
/// only knows a window of its rows, from [`Self::first`].
#[derive(Debug, Clone, Default)]
pub struct WindowedScroll {
    list: UniformListScrollHandle,
    first: Rc<Cell<usize>>,
    total: Rc<Cell<usize>>,
    row_height: Rc<Cell<Pixels>>,
}

impl WindowedScroll {
    /// The handle for the `uniform_list`.
    #[must_use]
    pub const fn list(&self) -> &UniformListScrollHandle {
        &self.list
    }

    /// The row the list's first one is.
    #[must_use]
    pub fn first(&self) -> usize {
        self.first.get()
    }

    /// Prepares drawing `total` rows, and returns how many of them to give the
    /// list. Moves the window if the view came near an end of it.
    pub fn prepare(&self, total: usize, row_height: Pixels) -> usize {
        self.total.set(total);
        self.row_height.set(row_height);
        let last_first = total.saturating_sub(WINDOW_ROWS);
        let first = self.first();
        if first > last_first {
            self.move_window(last_first);
        } else if self.list.0.borrow().deferred_scroll_to_item.is_none() {
            let top = self.top_row();
            let near_start = first > 0 && top < first + WINDOW_MARGIN;
            let near_end = first < last_first && top >= first + WINDOW_ROWS - WINDOW_MARGIN;
            if near_start || near_end {
                self.move_window(top.saturating_sub(WINDOW_ROWS / 2).min(last_first));
            }
        }

        WINDOW_ROWS.min(total)
    }

    /// Scrolls so that `row` is in view when the list is drawn next.
    pub fn scroll_to_row(&self, row: usize, strategy: ScrollStrategy) {
        self.move_window_to(row);
        self.list.scroll_to_item(row - self.first(), strategy);
    }

    /// The row [`Self::scroll_to_row`] asked for, until the list is drawn.
    #[cfg(test)]
    pub(crate) fn target(&self) -> Option<usize> {
        self.list
            .0
            .borrow()
            .deferred_scroll_to_item
            .as_ref()
            .map(|scroll| self.first() + scroll.item_index)
    }

    /// Whether a scroll to a row waits for the list to be drawn.
    #[must_use]
    pub fn is_scrolling_to_row(&self) -> bool {
        self.list.0.borrow().deferred_scroll_to_item.is_some()
    }

    pub fn cancel_scroll_to_row(&self) {
        self.list.0.borrow_mut().deferred_scroll_to_item = None;
    }

    /// The first row in view.
    #[must_use]
    pub fn top_row(&self) -> usize {
        self.first() + whole_rows(self.scrolled(), self.row_height.get())
    }

    /// The first row in view, and how much of it is scrolled out.
    #[must_use]
    pub fn top(&self) -> (usize, Pixels) {
        let row = self.top_row();
        let above = self.row_height.get() * (row - self.first());
        (row, (self.scrolled() - above).max(px(0.0)))
    }

    /// How far the list is scrolled from the start of the window.
    #[must_use]
    pub fn scrolled(&self) -> Pixels {
        -self.list.0.borrow().base_handle.offset().y
    }

    /// How far it can be scrolled from there with all the rows that follow.
    #[must_use]
    pub fn max_scroll(&self) -> Pixels {
        let rows = self.total.get().saturating_sub(self.first());
        self.row_height.get() * rows - self.viewport_bounds().size.height
    }

    fn move_window_to(&self, row: usize) {
        let first = self.first();
        let far_from_start = first == 0 || row >= first + WINDOW_MARGIN;
        if !far_from_start || row >= first + WINDOW_ROWS - WINDOW_MARGIN {
            self.move_window(row.saturating_sub(WINDOW_ROWS / 2));
        }
    }

    /// Moves the window without moving what is in view.
    fn move_window(&self, first: usize) {
        let before = self.first.replace(first);
        let row_height = self.row_height.get();
        let shift = if first >= before {
            row_height * (first - before)
        } else {
            -(row_height * (before - first))
        };

        let mut state = self.list.0.borrow_mut();
        if let Some(scroll) = &mut state.deferred_scroll_to_item {
            scroll.item_index = (before + scroll.item_index).saturating_sub(first);
        }

        let offset = state.base_handle.offset();
        state
            .base_handle
            .set_offset(point(offset.x, offset.y + shift));
    }
}

impl ScrollbarHandle for WindowedScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        point(
            px(0.0),
            -(self.row_height.get() * self.first() + self.scrolled()),
        )
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let scrolled = -offset.y;
        let row_height = self.row_height.get();
        let end = self.content_size().height - self.viewport_bounds().size.height;
        let local = if scrolled >= end {
            self.move_window_to(self.total.get().saturating_sub(1));
            self.max_scroll()
        } else {
            let row = whole_rows(scrolled, row_height);
            self.move_window_to(row);
            row_height * (row - self.first()) + (scrolled - row_height * row)
        };

        let list = self.list.0.borrow();
        let x = list.base_handle.offset().x;
        list.base_handle.set_offset(point(x, -local.max(px(0.0))));
    }

    fn content_size(&self) -> Size<Pixels> {
        let viewport = self.viewport_bounds().size;
        size(
            viewport.width,
            (self.row_height.get() * self.total.get()).max(viewport.height),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::file_buffer::FileBufferModel;
    use crate::session::log_output_view::LogOutputView;
    use gpui_kit::prelude::*;
    use gpui_kit::{Entity, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};

    const ROWS: usize = 6_500_000;

    fn open_log(
        cx: &mut TestAppContext,
        rows: usize,
    ) -> (
        tempfile::TempDir,
        Entity<LogOutputView>,
        &mut VisualTestContext,
    ) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "\n".repeat(rows)).expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path, cx));
        cx.run_until_parked();
        let (view, cx) = cx.add_window_view(|_, cx| LogOutputView::new(buffer, cx));
        cx.run_until_parked();
        (tmp, view, cx)
    }

    fn wheel(cx: &mut VisualTestContext, pixels: f32) {
        let bounds = cx.update(|window, _| window.viewport_size());
        cx.simulate_event(ScrollEvent {
            position: point(bounds.width / 2.0, bounds.height / 2.0),
            delta: ScrollDelta::Pixels(point(px(0.0), px(pixels))),
            ..Default::default()
        });
    }

    fn scroll_of(view: &Entity<LogOutputView>, cx: &VisualTestContext) -> WindowedScroll {
        view.read_with(cx, |view, _| view.scroll().clone())
    }

    /// Exact where an offset from the start of the log would be rounded.
    fn from_end(scroll: &WindowedScroll) -> Pixels {
        scroll.max_scroll() - scroll.scrolled()
    }

    #[gpui_kit::test]
    fn small_scrolls_move_a_log_with_millions_of_lines(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = open_log(cx, ROWS);
        let scroll = scroll_of(&view, cx);
        assert_eq!(from_end(&scroll), px(0.0), "the last row is shown whole");
        for _ in 0..50 {
            wheel(cx, 1.0);
        }

        cx.run_until_parked();
        assert_eq!(from_end(&scroll), px(50.0));
    }

    #[gpui_kit::test]
    fn scrolling_reaches_every_row_across_windows(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = open_log(cx, WINDOW_ROWS * 3);
        let scroll = scroll_of(&view, cx);
        let row_height = scroll.row_height.get();
        let step = f32::from(row_height) * 5_000.0;
        let bottom = scroll.top_row();
        for steps in 1..=29 {
            wheel(cx, step);
            cx.run_until_parked();
            assert_eq!(scroll.top_row(), bottom - steps * 5_000);
        }

        wheel(cx, step);
        cx.run_until_parked();
        assert_eq!((scroll.first(), scroll.top_row()), (0, 0));
        for _ in 0..30 {
            wheel(cx, -step);
            cx.run_until_parked();
        }

        assert_eq!(scroll.top_row(), bottom);
        assert_eq!(from_end(&scroll), px(0.0));
    }

    #[gpui_kit::test]
    fn jumps_reach_rows_outside_the_window(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = open_log(cx, WINDOW_ROWS * 3);
        let scroll = scroll_of(&view, cx);
        let rows = whole_rows(
            scroll.viewport_bounds().size.height,
            scroll.row_height.get(),
        );
        for line in [10, 60_000, 149_000, 30_000] {
            view.update(cx, |view, cx| view.jump_to_line(line, cx));
            cx.run_until_parked();
            let top = scroll.top_row();
            assert!((top..top + rows).contains(&line), "{line} from {top}");
        }

        view.update(cx, LogOutputView::jump_to_top);
        cx.run_until_parked();
        assert_eq!(scroll.top_row(), 0);
        view.update(cx, LogOutputView::jump_to_bottom);
        cx.run_until_parked();
        assert_eq!(from_end(&scroll), px(0.0));
    }

    #[gpui_kit::test]
    fn the_scroll_bar_covers_the_whole_log(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = open_log(cx, ROWS);
        let scroll = scroll_of(&view, cx);
        view.update(cx, |view, cx| view.set_follow_tail(false, cx));
        let end = scroll.content_size().height - scroll.viewport_bounds().size.height;
        let mut drag = |offset: Pixels| {
            scroll.set_offset(point(px(0.0), -offset));
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            scroll.top_row()
        };

        assert_eq!(drag(px(0.0)), 0);
        let middle = drag(end / 2.0);
        assert!(middle.abs_diff(ROWS / 2) < 100, "{middle}");
        drag(end);
        assert_eq!(from_end(&scroll), px(0.0));
    }

    #[test]
    fn a_shorter_list_keeps_the_window_inside_it() {
        let scroll = WindowedScroll::default();
        assert_eq!(scroll.prepare(ROWS, px(20.0)), WINDOW_ROWS);
        scroll.scroll_to_row(ROWS - 1, ScrollStrategy::Bottom);
        assert_eq!(scroll.prepare(ROWS, px(20.0)), WINDOW_ROWS);
        assert_eq!(scroll.target(), Some(ROWS - 1));
        scroll.cancel_scroll_to_row();
        assert_eq!(scroll.prepare(10, px(20.0)), 10);
        assert_eq!(scroll.first(), 0);
    }
}
