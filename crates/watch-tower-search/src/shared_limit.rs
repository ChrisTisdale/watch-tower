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

//! Sharing one result limit between the files of a search.

use crate::searcher::SearchMatch;

/// The most text the matches of a search keep.
pub const MAX_MATCH_TEXT_BYTES: usize = 32 * 1024 * 1024;

/// The most matches each file may keep so that all of them together keep at
/// most `total`, or `None` if they fit as they are.
///
/// Files with fewer matches than an even share leave the rest of theirs to
/// the others, so a file is only cut short when the results are really full.
///
/// Cutting some of the files to their limit before the others are known never
/// changes the outcome: more files only ever lower the limit. The order in
/// which files finish therefore doesn't matter.
///
/// ```
/// use watch_tower_search::matches_per_file;
///
/// assert_eq!(matches_per_file([10, 20], 50), None);
/// assert_eq!(matches_per_file([10, 100, 70], 50), Some(20));
/// ```
#[must_use]
pub fn matches_per_file(counts: impl IntoIterator<Item = usize>, total: usize) -> Option<usize> {
    let mut counts: Vec<usize> = counts.into_iter().collect();
    counts.sort_unstable();
    let mut left = total;
    let files = counts.len();
    for (ix, count) in counts.into_iter().enumerate() {
        let share = left / (files - ix);
        if count > share {
            return Some(share);
        }

        left -= count;
    }

    None
}

/// Shortens the longest texts so that all of them together have at most `total`
/// bytes, and marks those matches as truncated. Returns how many bytes are left.
pub fn share_match_text<'a>(files: impl IntoIterator<Item = &'a mut Vec<SearchMatch>>, total: usize) -> usize {
    let mut matches: Vec<&mut SearchMatch> = files.into_iter().flatten().collect();
    let held = matches.iter().map(|found| found.text.len()).sum();
    if held <= total {
        return held;
    }

    let Some(limit) = matches_per_file(matches.iter().map(|found| found.text.len()), total) else {
        return held;
    };

    for found in &mut matches {
        if found.text.len() > limit {
            found.text.truncate(found.text.floor_char_boundary(limit));
            found.text.shrink_to_fit();
            found.truncated = true;
        }
    }

    matches.iter().map(|found| found.text.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_longest_texts_are_shortened() {
        let found = |text: &str| SearchMatch {
            line_index: 0,
            text: text.to_owned(),
            truncated: false,
        };

        let mut first = vec![found("abc"), found("éééééé")];
        let mut second = vec![found("abcdefghijkl")];
        assert_eq!(share_match_text([&mut first, &mut second], 27), 27);
        assert!(first.iter().chain(&second).all(|m| !m.truncated));

        assert_eq!(share_match_text([&mut first, &mut second], 14), 12);
        let texts: Vec<_> = first
            .iter()
            .chain(&second)
            .map(|m| (m.text.as_str(), m.truncated))
            .collect();

        assert_eq!(texts, [("abc", false), ("éé", true), ("abcde", true)]);
    }

    #[test]
    fn files_share_the_limit() {
        let cases: [(&str, &[usize], Option<usize>); 7] = [
            ("nothing searched", &[], None),
            ("one file may use it all", &[100], None),
            ("one file over", &[101], Some(100)),
            ("all fit", &[30, 30, 40], None),
            (
                "unused shares go to the busy file",
                &[0, 0, 500, 10],
                Some(90),
            ),
            ("busy files split what is left", &[500, 20, 500], Some(40)),
            ("all busy", &[500, 500, 500], Some(33)),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                matches_per_file(counts.iter().copied(), 100),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn the_order_files_finish_in_does_not_matter() {
        let found = [70, 5, 300, 45, 0, 120];
        let cut = |counts: &mut Vec<(usize, usize)>| {
            if let Some(limit) = matches_per_file(counts.iter().map(|(_, count)| *count), 100) {
                for (_, count) in counts {
                    *count = limit.min(*count);
                }
            }
        };

        let finish_in = |order: &[usize]| {
            let mut kept = Vec::new();
            for &file in order {
                kept.push((file, found[file]));
                cut(&mut kept);
            }

            kept.sort_unstable();
            kept
        };

        let expected = finish_in(&[0, 1, 2, 3, 4, 5]);
        assert!(expected.iter().map(|(_, count)| count).sum::<usize>() <= 100);
        for order in [[5, 4, 3, 2, 1, 0], [2, 0, 4, 1, 5, 3], [1, 4, 3, 0, 5, 2]] {
            assert_eq!(finish_in(&order), expected, "{order:?}");
        }
    }
}
