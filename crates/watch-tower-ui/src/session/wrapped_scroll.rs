/*
 * watch-tower
 * Copyright (C) 2027 Chris Tisdale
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

use crate::session::line_render::shown_text;
use crate::style::{ContentMetrics, whole_rows};
use gpui_kit::component::scroll::ScrollbarHandle;
use gpui_kit::{
    Bounds, IndentAdjustment, LineFragment, LineWrapper, Pixels, Point, ScrollStrategy, SharedString, Size, TextSystem,
    font, point, px, size,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use tracing::trace;
use watch_tower_tail::DisplayLine;
use watch_tower_text::{LineOptions, RowPosition, WrappedLog, prepare_line};

const MAX_WRAPPED_LINES: usize = 4_096;
const KEPT_AROUND_VIEW: usize = 1_024;
const MIN_COLUMNS: f32 = 8.0;

/// Where each row of a line starts in its display text. The first is 0.
pub type RowStarts = Rc<[usize]>;

/// What the view stays at while lines around it are read or wrapped again.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    Line {
        line: usize,
        strategy: ScrollStrategy,
    },
    /// The row with the text at `byte` is `top` below the top of the view.
    Text {
        line: usize,
        byte: usize,
        top: Pixels,
    },
}

/// What the rows of every line depend on.
#[derive(Debug, Clone, PartialEq)]
struct Wrapping {
    width: Pixels,
    font_family: SharedString,
    font_size: Pixels,
    options: LineOptions,
}

/// A line that is at least partly in view.
#[derive(Debug, Clone)]
pub struct ShownLine {
    pub line: usize,
    /// `None` while it is read. It takes one row then, unless it was wrapped
    /// before.
    pub text: Option<DisplayLine>,
    pub starts: RowStarts,
    /// The rows in view.
    pub rows: Range<usize>,
    /// The top of its first row, which may be above the view.
    pub top: Pixels,
    pub height: Pixels,
}

/// The size and content of the view for a frame.
#[derive(Debug)]
pub struct WrappedFrame<'a> {
    pub bounds: Bounds<Pixels>,
    pub text_width: Pixels,
    pub line_count: usize,
    pub metrics: &'a ContentMetrics,
}

/// The scroll bar of a wrapped log. Its thumb follows the line numbers, as the
/// height of lines that weren't read isn't known.
#[derive(Debug, Clone, Default)]
pub struct WrappedScrollbar {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    content_height: Rc<Cell<Pixels>>,
    progress: Rc<Cell<f32>>,
    dragged: Rc<Cell<Option<f32>>>,
}

impl WrappedScrollbar {
    fn range(&self) -> Pixels {
        (self.content_height.get() - self.bounds.get().size.height).max(px(1.0))
    }
}

impl ScrollbarHandle for WrappedScrollbar {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.0), -(self.range() * self.progress.get()))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let progress = (-offset.y / self.range()).clamp(0.0, 1.0);
        self.progress.set(progress);
        self.dragged.set(Some(progress));
    }

    fn content_size(&self) -> Size<Pixels> {
        let view = self.bounds.get().size;
        size(view.width, self.content_height.get().max(view.height))
    }
}

/// Counts the rows of lines, wrapping those that are in the page cache.
struct RowCounter<'a> {
    starts: &'a mut HashMap<usize, RowStarts>,
    wrapping: &'a Wrapping,
    wrapper: &'a mut LineWrapper,
    read: &'a mut dyn FnMut(usize) -> Option<DisplayLine>,
}

impl RowCounter<'_> {
    fn starts(&mut self, line: usize) -> Option<RowStarts> {
        if let Some(starts) = self.starts.get(&line) {
            return Some(Rc::clone(starts));
        }

        let raw = (self.read)(line)?;
        let shown = shown_text(&raw.text, raw.truncated);
        let text = prepare_line(&shown, &self.wrapping.options).text;
        let fragments = [LineFragment::text(&text)];
        let breaks = self
            .wrapper
            .wrap_line(&fragments, self.wrapping.width, IndentAdjustment::NoIndent)
            .map(|boundary| boundary.ix);

        let starts: RowStarts = std::iter::once(0).chain(breaks).collect();
        self.starts.insert(line, Rc::clone(&starts));
        Some(starts)
    }

    fn count(&mut self, line: usize) -> usize {
        self.starts(line).map_or(1, |starts| starts.len())
    }
}

fn row_of(starts: &[usize], byte: usize) -> usize {
    starts
        .partition_point(|&start| start <= byte)
        .saturating_sub(1)
}

/// The scroll position of a log with wrapped lines, as a line and one of its
/// rows. Only the lines in view and those scrolled past are ever wrapped.
#[derive(Debug)]
pub struct WrappedScroll {
    hold: Hold,
    reveal: Option<usize>,
    scrolled: Pixels,
    starts: HashMap<usize, RowStarts>,
    wrapping: Option<Wrapping>,
    lines_seen: usize,
    shown: Vec<ShownLine>,
    bar: WrappedScrollbar,
}

impl Default for WrappedScroll {
    fn default() -> Self {
        Self {
            hold: Hold::Line {
                line: 0,
                strategy: ScrollStrategy::Top,
            },
            reveal: None,
            scrolled: px(0.0),
            starts: HashMap::new(),
            wrapping: None,
            lines_seen: 0,
            shown: Vec::new(),
            bar: WrappedScrollbar::default(),
        }
    }
}

impl WrappedScroll {
    #[must_use]
    pub const fn bar(&self) -> &WrappedScrollbar {
        &self.bar
    }

    /// The lines drawn last.
    #[must_use]
    pub fn shown(&self) -> &[ShownLine] {
        &self.shown
    }

    #[must_use]
    pub fn view(&self) -> Bounds<Pixels> {
        self.bar.viewport_bounds()
    }

    #[must_use]
    pub fn top_line(&self) -> usize {
        self.shown.first().map_or(0, |shown| shown.line)
    }

    /// Scrolls so that `line` is in view when the log is drawn next.
    pub const fn scroll_to_line(&mut self, line: usize, strategy: ScrollStrategy) {
        if matches!(strategy, ScrollStrategy::Nearest) {
            self.reveal = Some(line);
        } else {
            self.reveal = None;
            self.hold = Hold::Line { line, strategy };
        }
    }

    /// Scrolls down by `distance` as the user does, which can stop or resume
    /// following.
    pub fn scroll_by(&mut self, distance: Pixels) {
        self.scrolled += distance;
    }

    /// Puts the top of `line` `scrolled_out` above the top of the view.
    pub fn start_at(&mut self, line: usize, scrolled_out: Pixels) {
        self.reveal = None;
        self.hold = Hold::Text {
            line,
            byte: 0,
            top: -scrolled_out,
        };
    }

    /// The line to scroll a list without wrapped lines to, for the same view.
    #[must_use]
    pub fn target(&self) -> (usize, ScrollStrategy) {
        match self.hold {
            Hold::Line { line, strategy } => (line, strategy),
            Hold::Text { .. } => (self.top_line(), ScrollStrategy::Top),
        }
    }

    /// Forgets the rows of every line, as the file has other content.
    pub fn clear(&mut self) {
        self.starts.clear();
        self.lines_seen = 0;
    }

    /// The last line seen before may have been written only in part.
    pub fn lines_added(&mut self, line_count: usize) {
        if let Some(last) = self.lines_seen.checked_sub(1) {
            self.starts.remove(&last);
        }

        self.lines_seen = line_count;
    }

    /// Applies the scrolls made since the last frame, and finds the lines in
    /// view. Returns whether the end is in view if the user scrolled.
    pub fn prepare(
        &mut self,
        frame: &WrappedFrame<'_>,
        read: &mut dyn FnMut(usize) -> Option<DisplayLine>,
        text_system: &Arc<TextSystem>,
    ) -> Option<bool> {
        let metrics = frame.metrics;
        let wrapping = Wrapping {
            width: frame.text_width.max(metrics.char_advance * MIN_COLUMNS),
            font_family: metrics.font_family.clone(),
            font_size: metrics.font_size,
            options: metrics.line_options.clone(),
        };

        if self.wrapping.as_ref() != Some(&wrapping) {
            trace!(width = ?wrapping.width, "Wrapping the lines again");
            self.starts.clear();
        }

        let wrapping = self.wrapping.insert(wrapping);
        let mut wrapper = text_system.line_wrapper(font(metrics.font_family.clone()), metrics.font_size);

        let mut counter = RowCounter {
            starts: &mut self.starts,
            wrapping,
            wrapper: &mut wrapper,
            read,
        };

        let row_height = metrics.row_height;
        let height = frame.bounds.size.height;
        let log = WrappedLog {
            line_count: frame.line_count,
            row_height: f32::from(row_height),
        };

        let mut at = hold_position(log, self.hold, height, &mut counter);
        let end = log.end(f32::from(height), &mut |line| counter.count(line));
        let end_progress = progress(end, row_height, &mut counter);
        let dragged = self.bar.dragged.take();
        let scrolled = std::mem::replace(&mut self.scrolled, px(0.0));
        let by_user = dragged.is_some() || scrolled != px(0.0);
        if let Some(dragged) = dragged {
            at = position_at(log, end_progress * dragged, &mut counter);
        }

        at = log.moved(at, f32::from(scrolled), &mut |line| counter.count(line));
        if let Some(line) = self.reveal.take()
            && let Some(strategy) = reveal_strategy(log, at, line, height, &mut counter)
        {
            self.hold = Hold::Line { line, strategy };
            at = hold_position(log, self.hold, height, &mut counter);
        }

        // A line too close to the end to be placed as asked stays where it is
        // when the log grows.
        let past_end = at > end;
        let keeps_place = past_end
            && !matches!(
                self.hold,
                Hold::Line {
                    strategy: ScrollStrategy::Bottom,
                    ..
                }
            );
        if past_end {
            at = end;
        }

        let top_progress = progress(at, row_height, &mut counter);
        let half_row = f32::from(row_height) / 2.0;
        let at_end = log.moved(at, half_row, &mut |line| counter.count(line)) >= end;
        self.shown = shown_lines(log, at, height, row_height, &mut counter);
        let all_read = self.shown.iter().all(|shown| shown.text.is_some());
        if by_user || (keeps_place && all_read) {
            self.hold = Hold::Text {
                line: at.line,
                byte: counter
                    .starts(at.line)
                    .map_or(0, |starts| starts[at.row.min(starts.len() - 1)]),
                top: px(-at.offset),
            };
        }

        self.hold_text_in_view(row_height);
        self.bar.bounds.set(frame.bounds);
        self.bar.content_height.set(row_height * frame.line_count);
        self.bar.progress.set(if end_progress > px(0.0) {
            (top_progress / end_progress).min(1.0)
        } else {
            0.0
        });

        self.forget_distant(at.line, frame.line_count);
        by_user.then_some(at_end)
    }

    /// Holds on to the first line in view that was read, so that lines above
    /// it can turn out taller without moving it.
    fn hold_text_in_view(&mut self, row_height: Pixels) {
        let Hold::Text { line, byte, .. } = self.hold else {
            return;
        };

        let Some(shown) = self.shown.iter().find(|shown| shown.text.is_some()) else {
            return;
        };

        let row = shown.rows.start;
        // Kept if it is in this row, or wrapping again and again would drift.
        let keeps = shown.line == line && row_of(&shown.starts, byte) == row;
        self.hold = Hold::Text {
            line: shown.line,
            byte: if keeps { byte } else { shown.starts[row] },
            top: shown.top + row_height * row,
        };
    }

    fn forget_distant(&mut self, top: usize, line_count: usize) {
        if self.starts.len() > MAX_WRAPPED_LINES {
            self.starts
                .retain(|&line, _| line.abs_diff(top) < KEPT_AROUND_VIEW || line + KEPT_AROUND_VIEW > line_count);
        }
    }
}

fn hold_position(log: WrappedLog, hold: Hold, height: Pixels, counter: &mut RowCounter<'_>) -> RowPosition {
    let row_height = px(log.row_height);
    let (line, row, top) = match hold {
        Hold::Line { line, strategy } => {
            let line = line.min(log.line_count.saturating_sub(1));
            let room = height - row_height * counter.count(line);
            let top = match strategy {
                ScrollStrategy::Top | ScrollStrategy::Nearest => px(0.0),
                ScrollStrategy::Center => (room / 2.0).max(px(0.0)),
                ScrollStrategy::Bottom => room,
            };

            (line, 0, top)
        }
        Hold::Text { line, byte, top } => {
            let row = counter
                .starts(line)
                .map_or(0, |starts| row_of(&starts, byte));

            (line, row, top)
        }
    };

    let from = RowPosition {
        line,
        row,
        offset: 0.0,
    };

    log.moved(from, f32::from(-top), &mut |line| counter.count(line))
}

/// How to bring `line` into view, or `None` if all of it is.
fn reveal_strategy(
    log: WrappedLog,
    at: RowPosition,
    line: usize,
    height: Pixels,
    counter: &mut RowCounter<'_>,
) -> Option<ScrollStrategy> {
    let first_row = RowPosition {
        line,
        ..RowPosition::default()
    };

    if first_row < at {
        return Some(ScrollStrategy::Top);
    }

    let room = height - px(log.row_height) * counter.count(line);
    let lowest = log.moved(first_row, f32::from(-room), &mut |line| counter.count(line));
    if lowest <= at {
        None
    } else if room < px(0.0) {
        Some(ScrollStrategy::Top)
    } else {
        Some(ScrollStrategy::Bottom)
    }
}

/// How far down the log a position is if every line had the same height.
fn progress(at: RowPosition, row_height: Pixels, counter: &mut RowCounter<'_>) -> Pixels {
    let passed = row_height * at.row + px(at.offset);
    let line_height = row_height * counter.count(at.line);
    row_height * at.line + row_height * (passed / line_height)
}

fn position_at(log: WrappedLog, progress: Pixels, counter: &mut RowCounter<'_>) -> RowPosition {
    let row_height = px(log.row_height);
    let line = whole_rows(progress, row_height).min(log.line_count.saturating_sub(1));
    let passed = (progress - row_height * line) * counter.count(line);
    let from = RowPosition {
        line,
        ..RowPosition::default()
    };

    log.moved(from, f32::from(passed), &mut |line| counter.count(line))
}

fn shown_lines(
    log: WrappedLog,
    at: RowPosition,
    height: Pixels,
    row_height: Pixels,
    counter: &mut RowCounter<'_>,
) -> Vec<ShownLine> {
    let mut shown = Vec::new();
    let mut first_row = at.row;
    let mut top = -(row_height * at.row + px(at.offset));
    for line in at.line..log.line_count {
        if top >= height {
            break;
        }

        let text = (counter.read)(line);
        let starts = counter.starts(line).unwrap_or_else(|| Rc::from([0]));
        let count = starts.len();
        let in_view = whole_rows(height - top, row_height) + 1;
        shown.push(ShownLine {
            line,
            text,
            starts,
            rows: first_row..in_view.min(count),
            top,
            height: row_height * count,
        });

        top += row_height * count;
        first_row = 0;
    }

    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_read::held;
    use crate::session::file_buffer::FileBufferModel;
    use crate::session::log_output_view::LogOutputView;
    use crate::state::{AppState, Changed};
    use crate::test_support::{app_state, settle};
    use gpui_kit::prelude::*;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Entity, Focusable as _, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
    use std::fmt::Write as _;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use watch_tower_config::Toggle;

    struct OpenLog {
        _folder: tempfile::TempDir,
        path: PathBuf,
        view: Entity<LogOutputView>,
    }

    fn set_wrapping(cx: &mut VisualTestContext, wrap: Toggle) {
        cx.update(|_, cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.log_view.wrap_lines = wrap;
            });
        });

        draw(cx);
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(TestWindowExt::render_frame);
        }
    }

    fn open_log<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
        read: impl FnOnce(&Path),
    ) -> (OpenLog, &'a mut VisualTestContext) {
        let folder = tempfile::tempdir().expect("create temporary folder");
        let path = folder.path().join("app.log");
        std::fs::write(&path, text).expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(app_state(folder.path()));
            AppState::update(cx, Changed::empty(), |config| {
                config.log_view.wrap_lines = Toggle::On;
            });
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        cx.run_until_parked();
        read(&path);
        let (view, cx) = cx.add_window_view(|_, cx| LogOutputView::new(buffer, cx));
        cx.simulate_accessibility_activation();
        draw(cx);
        let log = OpenLog {
            _folder: folder,
            path,
            view,
        };

        (log, cx)
    }

    /// Every third line is long.
    fn mixed_lines(count: usize) -> String {
        (0..count).fold(String::new(), |mut text, line| {
            let words = if line % 3 == 0 { 120 } else { 2 };
            writeln!(text, "{line} {}", "word ".repeat(words)).expect("write to a string");
            text
        })
    }

    fn bounds_of(line: usize, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(("log-row", line)).map(|row| row.bounds())
        })
    }

    fn place_of(line: usize, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        bounds_of(line, cx).unwrap_or_else(|| panic!("line {line} is in view"))
    }

    fn row_height(cx: &mut VisualTestContext) -> Pixels {
        cx.update(|window, cx| ContentMetrics::current(window, cx).row_height)
    }

    fn view_of(log: &OpenLog, cx: &VisualTestContext) -> Bounds<Pixels> {
        log.view.read_with(cx, |view, _| view.wrapped().view())
    }

    fn top_line(log: &OpenLog, cx: &VisualTestContext) -> usize {
        log.view.read_with(cx, |view, _| view.wrapped().top_line())
    }

    fn wheel(cx: &mut VisualTestContext, pixels: f32) {
        let size = cx.update(|window, _| window.viewport_size());
        cx.simulate_event(ScrollEvent {
            position: point(size.width / 2.0, size.height / 2.0),
            delta: ScrollDelta::Pixels(point(px(0.0), px(pixels))),
            ..Default::default()
        });

        draw(cx);
    }

    fn jump(log: &OpenLog, line: usize, cx: &mut VisualTestContext) {
        log.view.update(cx, |view, cx| view.jump_to_line(line, cx));
        draw(cx);
    }

    fn is_centered(log: &OpenLog, line: usize, cx: &mut VisualTestContext) -> bool {
        let view = view_of(log, cx);
        let place = place_of(line, cx);
        (place.center().y - view.center().y).abs() <= px(1.0)
    }

    #[gpui_kit::test]
    fn long_lines_take_as_many_rows_as_they_need(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(4), |_| {});
        let row_height = row_height(cx);
        let wrapped = place_of(0, cx);
        assert!(wrapped.size.height >= row_height * 2.0);
        assert_eq!(place_of(1, cx).size.height, row_height);
        assert_eq!(place_of(1, cx).top(), wrapped.bottom());

        log.view.read_with(cx, |view, _| {
            let shown = &view.wrapped().shown()[0];
            let text = shown.text.as_ref().expect("read").text.as_str();
            assert!(shown.starts.len() > 1);
            for &start in &shown.starts[1..] {
                assert!(text[..start].ends_with(' '), "split between words");
            }
        });

        cx.update(|_, cx| crate::commands::actions::register_global_actions(cx));
        cx.dispatch_action(crate::commands::actions::ToggleWrapLines);
        draw(cx);
        assert_eq!(place_of(0, cx).size.height, row_height);
    }

    #[gpui_kit::test]
    fn the_last_row_is_shown_while_following(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(200), |_| {});
        let bottom = view_of(&log, cx).bottom();
        assert_eq!(place_of(199, cx).bottom(), bottom);

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&log.path)
            .expect("open the log");
        file.write_all(mixed_lines(1).as_bytes()).expect("append");
        settle(cx);
        settle(cx);
        draw(cx);
        assert_eq!(place_of(200, cx).bottom(), bottom);
    }

    #[gpui_kit::test]
    fn a_line_written_in_parts_is_wrapped_again(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, "start ", |_| {});
        let before = place_of(0, cx).size.height;
        std::fs::write(&log.path, format!("start {}", "word ".repeat(200))).expect("write the log");
        settle(cx);
        settle(cx);
        draw(cx);
        assert!(place_of(0, cx).size.height > before);
    }

    #[gpui_kit::test]
    fn scrolling_stops_and_resumes_following(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(200), |_| {});
        let following = |cx: &VisualTestContext| log.view.read_with(cx, |view, _| view.is_following());
        let before = place_of(199, cx).top();
        assert!(following(cx));
        wheel(cx, 30.0);
        assert!(!following(cx));
        assert_eq!(place_of(198, cx).bottom(), before + px(30.0));
        wheel(cx, -500.0);
        assert!(following(cx));
        assert_eq!(place_of(199, cx).top(), before);
    }

    #[gpui_kit::test]
    fn small_scrolls_move_by_their_distance(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(3_000), |_| {});
        jump(&log, 1_500, cx);
        let before = place_of(1_500, cx).top();
        for _ in 0..25 {
            wheel(cx, 1.0);
        }

        assert_eq!(place_of(1_500, cx).top(), before + px(25.0));
    }

    #[gpui_kit::test]
    fn a_jump_centers_a_line_that_was_not_read_yet(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(20_000), |_| {});
        for line in [5_000, 12_000, 701] {
            jump(&log, line, cx);
            assert!(is_centered(&log, line, cx), "{line}");
        }
    }

    #[gpui_kit::test]
    fn lines_read_late_do_not_move_the_ones_in_view(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(20_000), |_| {});
        jump(&log, 10_000, cx);
        held::stop_responding(&log.path);
        let mut known = top_line(&log, cx);
        while log
            .view
            .read_with(cx, |view, _| view.wrapped().shown()[0].text.is_some())
        {
            known = top_line(&log, cx);
            wheel(cx, 200.0);
        }

        let before = place_of(known, cx).top();
        held::respond(&log.path);
        settle(cx);
        draw(cx);
        assert!(
            log.view
                .read_with(cx, |view, _| view.wrapped().shown()[0].text.is_some()),
            "read now"
        );
        assert_eq!(place_of(known, cx).top(), before);
    }

    #[gpui_kit::test]
    fn the_same_line_stays_at_the_top(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(3_000), |_| {});
        jump(&log, 1_500, cx);
        wheel(cx, 7.0);
        let top = top_line(&log, cx);
        let full = cx.update(|window, _| window.viewport_size());
        for width in [0.5, 0.8, 0.6, 1.0] {
            cx.simulate_resize(size(full.width * width, full.height));
            draw(cx);
            assert_eq!(top_line(&log, cx), top, "{width}");
        }

        for font_size in [20, 9, 13] {
            cx.update(|_, cx| {
                AppState::update(cx, Changed::empty(), |config| {
                    config.log_view.font_size = font_size;
                });
            });
            draw(cx);
            assert_eq!(top_line(&log, cx), top, "{font_size}");
        }

        set_wrapping(cx, Toggle::Off);
        let listed = log.view.read_with(cx, |view, _| view.scroll().top_row());
        assert_eq!(listed, top);
        set_wrapping(cx, Toggle::On);
        assert_eq!(top_line(&log, cx), top);
    }

    #[gpui_kit::test]
    fn the_scroll_bar_reaches_both_ends(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(3_000), |_| {});
        let bar = log
            .view
            .read_with(cx, |view, _| view.wrapped().bar().clone());
        let range = bar.content_size().height - bar.viewport_bounds().size.height;
        let drag = |part: f32, cx: &mut VisualTestContext| {
            bar.set_offset(point(px(0.0), -(range * part)));
            log.view.update(cx, |_, cx| cx.notify());
            draw(cx);
            assert!((-bar.offset().y / range - part).abs() < 0.001, "{part}");
        };

        drag(0.0, cx);
        assert_eq!(top_line(&log, cx), 0);
        drag(0.5, cx);
        assert!(top_line(&log, cx).abs_diff(1_500) < 30);
        drag(1.0, cx);
        assert_eq!(place_of(2_999, cx).bottom(), view_of(&log, cx).bottom());
    }

    #[gpui_kit::test]
    fn the_keyboard_reaches_every_row_of_a_line_taller_than_the_view(cx: &mut TestAppContext) {
        let text = format!("first\n{}\nlast\n", "word ".repeat(3_000));
        let (log, cx) = open_log(cx, &text, |_| {});
        cx.simulate_resize(size(px(600.0), px(300.0)));
        cx.update(|window, cx| {
            crate::commands::shortcuts::apply(cx);
            window.focus(&log.view.read(cx).focus_handle(cx), cx);
        });

        let press = |keys: &str, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes(keys);
            draw(cx);
        };

        press("home", cx);
        press("down", cx);
        let view = view_of(&log, cx);
        let tall = place_of(1, cx);
        assert!(tall.size.height > view.size.height);
        assert_eq!(tall.top(), view.top());

        let row_height = row_height(cx);
        press("pagedown", cx);
        let paged = place_of(1, cx).top();
        assert_eq!(paged, view.top() - (view.size.height - row_height));
        press("pageup", cx);
        assert_eq!(place_of(1, cx).top(), view.top());

        for _ in 0..50 {
            press("pagedown", cx);
        }

        let selected = log.view.read_with(cx, |view, _| view.position().1);
        assert_eq!(selected, [2], "then it goes on to the next line");
        assert_eq!(place_of(2, cx).bottom(), view.bottom());
    }

    #[gpui_kit::test]
    fn page_keys_never_scroll_the_other_way(cx: &mut TestAppContext) {
        let text = format!(
            "{}{}\n{}",
            mixed_lines(60),
            "word ".repeat(3_000),
            mixed_lines(60)
        );
        let (log, cx) = open_log(cx, &text, |_| {});
        cx.simulate_resize(size(px(600.0), px(300.0)));
        jump(&log, 60, cx);
        log.view.update(cx, |view, _| view.select_line(60));
        wheel(cx, 50.0);
        let before = place_of(60, cx).top();
        assert!(before > view_of(&log, cx).top());
        cx.update(|window, cx| {
            crate::commands::shortcuts::apply(cx);
            window.focus(&log.view.read(cx).focus_handle(cx), cx);
        });

        cx.simulate_keystrokes("pageup");
        draw(cx);
        assert!(bounds_of(60, cx).is_none_or(|place| place.top() > before));
    }

    #[gpui_kit::test]
    fn a_line_near_the_end_stays_in_place_when_the_log_grows(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(200), |_| {});
        jump(&log, 198, cx);
        let before = place_of(198, cx).top();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&log.path)
            .expect("open the log");
        file.write_all(mixed_lines(50).as_bytes()).expect("append");
        settle(cx);
        settle(cx);
        draw(cx);
        assert_eq!(place_of(198, cx).top(), before);
    }

    #[gpui_kit::test]
    fn the_keyboard_menu_goes_under_the_last_row_of_a_line(cx: &mut TestAppContext) {
        let (log, cx) = open_log(cx, &mixed_lines(200), |_| {});
        jump(&log, 99, cx);
        let place = place_of(99, cx);
        assert!(place.size.height > row_height(cx));
        let bottom = |line| {
            log.view
                .read_with(cx, |view, _| (view.wrapped_places().bottom)(line))
        };
        assert_eq!(bottom(99), Some(place.bottom()));
        assert_eq!(bottom(5), None);
    }
}
