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

//! Natural ordering of names, so `service-2` sorts before `service-10`.

use std::cmp::Ordering;
use std::path::Path;

/// One run of a name: digits compare by value, anything else by text.
#[derive(Debug, PartialEq, Eq)]
enum Chunk<'a> {
    Number(&'a str),
    Text(&'a str),
}

fn chunks(text: &str) -> Vec<Chunk<'_>> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut digits: Option<bool> = None;
    for (ix, c) in text.char_indices() {
        let is_digit = c.is_ascii_digit();
        if digits.is_some_and(|d| d != is_digit) {
            chunks.push(chunk(&text[start..ix], digits == Some(true)));
            start = ix;
        }
        digits = Some(is_digit);
    }
    if start < text.len() {
        chunks.push(chunk(&text[start..], digits == Some(true)));
    }
    chunks
}

const fn chunk(text: &str, digits: bool) -> Chunk<'_> {
    if digits {
        Chunk::Number(text)
    } else {
        Chunk::Text(text)
    }
}

fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a_trimmed = a.trim_start_matches('0');
    let b_trimmed = b.trim_start_matches('0');
    a_trimmed
        .len()
        .cmp(&b_trimmed.len())
        .then_with(|| a_trimmed.cmp(b_trimmed))
        // Equal values: fewer leading zeros first, so the order is total.
        .then_with(|| a.len().cmp(&b.len()))
}

/// Compares two names the way people sort them: numbers by value, text
/// without regard to case (case only breaks ties).
#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (left, right) = (chunks(a), chunks(b));
    for (l, r) in left.iter().zip(&right) {
        let order = match (l, r) {
            (Chunk::Number(x), Chunk::Number(y)) => compare_numbers(x, y),
            (Chunk::Text(x), Chunk::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
            (Chunk::Number(_), Chunk::Text(_)) => Ordering::Less,
            (Chunk::Text(_), Chunk::Number(_)) => Ordering::Greater,
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

/// Compares two paths naturally, folder by folder.
#[must_use]
pub fn natural_path_cmp(a: &Path, b: &Path) -> Ordering {
    natural_cmp(&a.to_string_lossy(), &b.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn numbers_sort_by_value() {
        let mut names = vec!["service-10.log", "service-2.log", "service-1.log", "service-11.log"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            ["service-1.log", "service-2.log", "service-10.log", "service-11.log"]
        );
    }

    #[test]
    fn text_ignores_case_and_leading_zeros_compare_by_value() {
        assert!(natural_cmp("App.log", "app.log").is_ne());
        assert_eq!(natural_cmp("alpha", "Beta"), Ordering::Less);
        assert_eq!(natural_cmp("log-007", "log-8"), Ordering::Less);
        assert_eq!(natural_cmp("log-08", "log-8"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
    }

    #[test]
    fn paths_sort_naturally() {
        let mut paths = [PathBuf::from("/l/s-12.log"), PathBuf::from("/l/s-3.log")];
        paths.sort_by(|a, b| natural_path_cmp(a, b));
        assert_eq!(paths[0], PathBuf::from("/l/s-3.log"));
    }
}
