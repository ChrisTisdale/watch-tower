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

/// A place in a log whose lines are wrapped. A distance in pixels from the
/// start of the log would be too large to hold exactly, and isn't known
/// without reading every line.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct RowPosition {
    /// The line, from zero.
    pub line: usize,
    /// The row of the wrapped line, from zero.
    pub row: usize,
    /// The distance from the top of the row, less than its height.
    pub offset: f32,
}

/// Moves through a log of wrapped lines, whose rows all have the same height.
///
/// Its methods take a function that returns how many rows a line has, which
/// is asked only about the lines passed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WrappedLog {
    /// How many lines the log has.
    pub line_count: usize,
    /// The height of one row.
    pub row_height: f32,
}

impl WrappedLog {
    /// The position `distance` below `from`, or above it if negative. It stays
    /// between the first row and the top of the last one.
    #[must_use]
    pub fn moved(self, from: RowPosition, distance: f32, rows_in: &mut dyn FnMut(usize) -> usize) -> RowPosition {
        let Some(last) = self.line_count.checked_sub(1) else {
            return RowPosition::default();
        };

        if self.row_height <= 0.0 {
            return from;
        }

        let mut at = from;
        if at.line > last {
            at = RowPosition {
                line: last,
                row: usize::MAX,
                offset: 0.0,
            };
        }

        let mut last_row = rows_in(at.line).saturating_sub(1);
        at.row = at.row.min(last_row);
        at.offset += distance;
        loop {
            if at.offset >= 0.0 {
                break;
            }

            if at.row > 0 {
                at.row -= 1;
            } else if at.line > 0 {
                at.line -= 1;
                at.row = rows_in(at.line).saturating_sub(1);
            } else {
                return RowPosition::default();
            }

            at.offset += self.row_height;
        }

        loop {
            if at.offset < self.row_height {
                break;
            }

            if at.row < last_row {
                at.row += 1;
            } else if at.line < last {
                at.line += 1;
                at.row = 0;
                last_row = rows_in(at.line).saturating_sub(1);
            } else {
                at.offset = 0.0;
                break;
            }

            at.offset -= self.row_height;
        }

        at
    }

    /// The position at the top of a view of `height` that shows the last row
    /// at its bottom, or the first row if all of them fit.
    #[must_use]
    pub fn end(self, height: f32, rows_in: &mut dyn FnMut(usize) -> usize) -> RowPosition {
        let last = RowPosition {
            line: self.line_count.saturating_sub(1),
            row: usize::MAX,
            offset: 0.0,
        };

        self.moved(last, self.row_height - height, rows_in)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: WrappedLog = WrappedLog {
        line_count: 4,
        row_height: 20.0,
    };

    fn rows_in(line: usize) -> usize {
        [1, 3, 2, 1][line]
    }

    fn at(line: usize, row: usize, offset: f32) -> RowPosition {
        RowPosition { line, row, offset }
    }

    #[test]
    fn moving_goes_through_the_rows_of_each_line() {
        let moved = |from, distance| LOG.moved(from, distance, &mut rows_in);
        assert_eq!(moved(at(0, 0, 0.0), 20.0), at(1, 0, 0.0));
        assert_eq!(moved(at(0, 0, 0.0), 75.0), at(1, 2, 15.0));
        assert_eq!(moved(at(1, 2, 15.0), 10.0), at(2, 0, 5.0));
        assert_eq!(moved(at(2, 0, 5.0), -10.0), at(1, 2, 15.0));
        assert_eq!(moved(at(3, 0, 0.0), -60.0), at(1, 2, 0.0));
    }

    #[test]
    fn moving_stops_at_both_ends() {
        let moved = |from, distance| LOG.moved(from, distance, &mut rows_in);
        assert_eq!(moved(at(1, 1, 5.0), -500.0), at(0, 0, 0.0));
        assert_eq!(moved(at(1, 1, 5.0), 500.0), at(3, 0, 0.0));
    }

    #[test]
    fn positions_past_the_lines_or_rows_are_brought_back() {
        let moved = |from, distance| LOG.moved(from, distance, &mut rows_in);
        assert_eq!(moved(at(1, 9, 0.0), 0.0), at(1, 2, 0.0));
        assert_eq!(moved(at(9, 0, 7.0), 0.0), at(3, 0, 0.0));
        let empty = WrappedLog {
            line_count: 0,
            ..LOG
        };

        assert_eq!(empty.moved(at(1, 1, 1.0), 5.0, &mut rows_in), at(0, 0, 0.0));
    }

    #[test]
    fn the_end_shows_the_last_row_at_the_bottom() {
        assert_eq!(LOG.end(50.0, &mut rows_in), at(2, 0, 10.0));
        assert_eq!(LOG.end(1_000.0, &mut rows_in), at(0, 0, 0.0));
    }

    #[test]
    fn small_moves_add_up_in_a_log_with_millions_of_lines() {
        let log = WrappedLog {
            line_count: 6_500_000,
            row_height: 20.0,
        };

        let start = at(6_000_000, 0, 0.0);
        let mut position = start;
        for _ in 0..50 {
            position = log.moved(position, 1.0, &mut |_| 3);
        }

        assert_eq!(position, at(6_000_000, 2, 10.0));
        for _ in 0..50 {
            position = log.moved(position, -1.0, &mut |_| 3);
        }

        assert_eq!(position, start);
    }
}
