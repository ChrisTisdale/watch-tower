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

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSet {
    ranges: Vec<Range<usize>>,
}

impl RowSet {
    pub fn clear(&mut self) {
        self.ranges.clear();
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranges.iter().map(ExactSizeIterator::len).sum()
    }

    #[must_use]
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.ranges.iter().flat_map(Clone::clone)
    }

    #[must_use]
    pub fn contains(&self, row: usize) -> bool {
        let ix = self.ranges.partition_point(|range| range.end <= row);
        self.ranges
            .get(ix)
            .is_some_and(|range| range.contains(&row))
    }

    pub fn insert(&mut self, row: usize) {
        self.insert_range(row..row.saturating_add(1));
    }

    pub fn insert_range(&mut self, rows: Range<usize>) {
        if rows.is_empty() {
            return;
        }

        let first = self.ranges.partition_point(|range| range.end < rows.start);
        let last = self.ranges.partition_point(|range| range.start <= rows.end);
        let merged = self.ranges[first..last].iter().fold(rows, |acc, range| {
            acc.start.min(range.start)..acc.end.max(range.end)
        });

        self.ranges.splice(first..last, std::iter::once(merged));
    }

    pub fn remove(&mut self, row: usize) -> bool {
        let ix = self.ranges.partition_point(|range| range.end <= row);
        let Some(range) = self
            .ranges
            .get(ix)
            .filter(|range| range.contains(&row))
            .cloned()
        else {
            return false;
        };

        let pieces = [range.start..row, row + 1..range.end];
        self.ranges.splice(
            ix..=ix,
            pieces.into_iter().filter(|piece| !piece.is_empty()),
        );

        true
    }
}

/// Rows that stay in a list while others are added or removed around them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowMove {
    pub from: Range<usize>,
    /// Where the first of them is now.
    pub to: usize,
}

impl RowMove {
    fn moved(&self, row: usize) -> Option<usize> {
        self.from
            .contains(&row)
            .then(|| self.to + (row - self.from.start))
    }
}

/// Where `row` is after `moves`, if it is still in the list.
#[must_use]
pub fn moved_row(moves: &[RowMove], row: usize) -> Option<usize> {
    moves.iter().find_map(|rows| rows.moved(row))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSelection {
    selected: RowSet,
    pub anchor: Option<usize>,
    pub cursor: Option<usize>,
    /// Every row was selected at once, so none of them stands out.
    selected_all: bool,
}

impl RowSelection {
    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.selected_all = false;
    }

    /// The cursor's row, if it is to be marked. After selecting everything, the
    /// keyboard still goes on from the cursor, but it isn't marked.
    #[must_use]
    pub fn marked_cursor(&self) -> Option<usize> {
        self.cursor.filter(|_| !self.selected_all)
    }

    #[must_use]
    pub fn contains(&self, row: usize) -> bool {
        self.selected.contains(row)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    #[must_use]
    pub const fn rows(&self) -> &RowSet {
        &self.selected
    }

    pub fn select_only(&mut self, row: usize) {
        self.selected_all = false;
        self.selected.clear();
        self.selected.insert(row);
        self.anchor = Some(row);
        self.cursor = Some(row);
    }

    /// Keeps a selection that `row` is part of, for a menu about all of it.
    pub fn select_for_menu(&mut self, row: usize) {
        if !self.contains(row) {
            self.select_only(row);
        }
    }

    pub fn select_all(&mut self, count: usize) {
        self.selected.clear();
        self.selected.insert_range(0..count);
        self.selected_all = true;
    }

    /// Keeps the same rows selected after others were added or removed around
    /// them. Rows no longer in the list are no longer selected.
    pub fn rearrange(&mut self, moves: &[RowMove]) {
        let selected = std::mem::take(&mut self.selected);
        for rows in moves {
            for range in selected.ranges() {
                let start = range.start.max(rows.from.start);
                let end = range.end.min(rows.from.end);
                if start < end {
                    let to = rows.to + (start - rows.from.start);
                    self.selected.insert_range(to..to + (end - start));
                }
            }
        }

        self.anchor = self.anchor.and_then(|row| moved_row(moves, row));
        self.cursor = self.cursor.and_then(|row| moved_row(moves, row));
    }

    pub fn click(&mut self, row: usize, shift: bool, toggle: bool) {
        self.selected_all = false;
        if shift {
            let anchor = self.anchor.unwrap_or(row);
            if !toggle {
                self.selected.clear();
            }

            self.selected
                .insert_range(anchor.min(row)..anchor.max(row) + 1);

            self.cursor = Some(row);
        } else if toggle {
            if !self.selected.remove(row) {
                self.selected.insert(row);
            }

            self.anchor = Some(row);
            self.cursor = Some(row);
        } else {
            self.select_only(row);
        }
    }

    pub fn move_cursor(
        &mut self,
        movement: Movement,
        extend: bool,
        count: usize,
        page: usize,
        fallback: usize,
    ) -> Option<usize> {
        let last = count.checked_sub(1)?;
        let page = page.max(1);
        let from = self.cursor.unwrap_or_else(|| fallback.min(last));
        let to = match movement {
            Movement::Up if self.cursor.is_some() => from.saturating_sub(1),
            Movement::Down if self.cursor.is_some() => (from + 1).min(last),
            Movement::Up | Movement::Down => from,
            Movement::PageUp => from.saturating_sub(page),
            Movement::PageDown => (from + page).min(last),
            Movement::First => 0,
            Movement::Last => last,
        };

        self.selected_all = false;
        if extend {
            let anchor = *self.anchor.get_or_insert(from);
            self.selected.clear();
            self.selected
                .insert_range(anchor.min(to)..anchor.max(to) + 1);

            self.cursor = Some(to);
        } else {
            self.select_only(to);
        }

        Some(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_stays_on_its_rows_when_others_come_and_go() {
        let mut selection = RowSelection::default();
        selection.click(2, false, false);
        selection.click(6, true, false);
        // Three rows went in before row 4, and rows 6 and up went away.
        selection.rearrange(&[RowMove { from: 0..4, to: 0 }, RowMove { from: 4..6, to: 7 }]);
        assert_eq!(selection.rows().ranges(), [2..4, 7..9]);
        assert_eq!(selection.anchor, Some(2));
        assert_eq!(selection.cursor, None, "its row is gone");

        selection.rearrange(&[RowMove { from: 7..9, to: 0 }, RowMove { from: 0..7, to: 2 }]);
        assert_eq!(
            selection.rows().ranges(),
            [0..2, 4..6],
            "the parts swapped places"
        );
        assert_eq!(selection.anchor, Some(4));

        selection.rearrange(&[]);
        assert_eq!(selection, RowSelection::default());
    }

    fn rows(selection: &RowSelection) -> Vec<usize> {
        selection.rows().iter().collect()
    }

    #[test]
    fn row_sets_merge_split_and_count() {
        let mut set = RowSet::default();
        set.insert_range(10..20);
        set.insert_range(30..40);
        set.insert(20);
        assert_eq!(set.ranges(), &[10..21, 30..40]);
        set.insert_range(15..35);
        assert_eq!(set.ranges(), std::slice::from_ref(&(10..40)));
        assert!(set.remove(10));
        assert!(set.remove(25));
        assert!(!set.remove(25));
        assert!(!set.remove(99));
        assert_eq!(set.ranges(), &[11..25, 26..40]);
        assert_eq!(set.len(), 28);
        assert!(set.contains(11) && set.contains(39) && !set.contains(25) && !set.contains(40));
        set.insert_range(0..0);
        assert_eq!(set.ranges().len(), 2);
    }

    #[test]
    fn selecting_everything_is_one_range() {
        let mut selection = RowSelection::default();
        selection.select_all(usize::MAX / 2);
        assert_eq!(
            selection.rows().ranges(),
            std::slice::from_ref(&(0..usize::MAX / 2))
        );
        assert_eq!(selection.rows().len(), usize::MAX / 2);
    }

    #[test]
    fn clicks_select_extend_and_toggle() {
        let mut selection = RowSelection::default();
        selection.click(3, false, false);
        assert_eq!(rows(&selection), vec![3]);
        selection.click(6, true, false);
        assert_eq!(rows(&selection), vec![3, 4, 5, 6]);
        selection.click(10, false, true);
        assert_eq!(rows(&selection), vec![3, 4, 5, 6, 10]);
        selection.click(4, false, true);
        assert_eq!(rows(&selection), vec![3, 5, 6, 10]);
        assert_eq!(selection.cursor, Some(4));
    }

    #[test]
    fn a_menu_keeps_the_selection_it_is_opened_on() {
        let mut selection = RowSelection::default();
        selection.click(3, false, false);
        selection.click(6, true, false);
        let before = selection.clone();
        selection.select_for_menu(4);
        assert_eq!(selection, before);
        selection.select_for_menu(8);
        assert_eq!(rows(&selection), vec![8]);
        assert_eq!(selection.cursor, Some(8));
    }

    #[test]
    fn selecting_everything_marks_no_row_until_the_next_choice() {
        let mut selection = RowSelection::default();
        selection.click(3, false, false);
        assert_eq!(selection.marked_cursor(), Some(3));
        selection.select_all(10);
        assert_eq!(selection.marked_cursor(), None);
        selection.select_for_menu(5);
        assert_eq!(selection.marked_cursor(), None, "all of it stays selected");
        selection.move_cursor(Movement::Down, false, 10, 5, 0);
        assert_eq!(selection.marked_cursor(), Some(4), "on from the cursor");
        selection.select_all(10);
        selection.click(7, false, false);
        assert_eq!(rows(&selection), vec![7]);
        assert_eq!(selection.marked_cursor(), Some(7));
    }

    #[test]
    fn the_keyboard_moves_and_extends_the_selection() {
        let mut selection = RowSelection::default();
        assert_eq!(
            selection.move_cursor(Movement::Down, false, 100, 10, 40),
            Some(40)
        );
        assert_eq!(
            selection.move_cursor(Movement::Down, false, 100, 10, 0),
            Some(41)
        );
        assert_eq!(
            selection.move_cursor(Movement::Up, false, 100, 10, 0),
            Some(40)
        );
        assert_eq!(
            selection.move_cursor(Movement::PageDown, true, 100, 10, 0),
            Some(50)
        );
        assert_eq!(rows(&selection), (40..=50).collect::<Vec<_>>());
        assert_eq!(
            selection.move_cursor(Movement::Up, true, 100, 10, 0),
            Some(49)
        );
        assert_eq!(rows(&selection), (40..=49).collect::<Vec<_>>());
        assert_eq!(
            selection.move_cursor(Movement::Last, false, 100, 10, 0),
            Some(99)
        );
        assert_eq!(rows(&selection), vec![99]);
        assert_eq!(
            selection.move_cursor(Movement::Down, false, 100, 10, 0),
            Some(99)
        );
        assert_eq!(
            selection.move_cursor(Movement::First, false, 100, 10, 0),
            Some(0)
        );
        assert_eq!(
            selection.move_cursor(Movement::PageUp, false, 100, 10, 0),
            Some(0)
        );
        assert_eq!(selection.move_cursor(Movement::Down, false, 0, 10, 0), None);
    }
}
