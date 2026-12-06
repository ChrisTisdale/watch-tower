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

//! How names and paths are shown in the interface.

use watch_tower_text::escape_controls;

/// Shortens `text` to at most `max_chars` characters by replacing its middle
/// with an ellipsis, so both the start and the end (often a number or an
/// extension) stay readable.
#[must_use]
pub fn middle_ellipsis(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars || max_chars < 3 {
        return text.to_string();
    }
    let keep = max_chars - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// `path` as shown in the interface. Control and bidirectional formatting
/// characters are escaped, so a crafted name can't hide or reorder text.
#[must_use]
pub fn display_path(path: &std::path::Path) -> String {
    escape_controls(&path.to_string_lossy()).into_owned()
}

/// The file name of `path` as shown in the interface (the whole path if it
/// has none), escaped like [`display_path`].
#[must_use]
pub fn display_file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || display_path(path),
        |name| escape_controls(&name.to_string_lossy()).into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn middle_ellipsis_keeps_both_ends() {
        assert_eq!(middle_ellipsis("short.log", 20), "short.log");
        assert_eq!(
            middle_ellipsis("application-server-2026-12-04.log", 15),
            "applica…-04.log"
        );
        assert_eq!(
            middle_ellipsis("application-server-2026-12-04.log", 15)
                .chars()
                .count(),
            15
        );
    }

    #[test]
    fn names_and_paths_escape_bidi_and_control_characters() {
        let path = Path::new("/var/log/inv\u{202e}gol.exe\n.log");
        assert_eq!(display_file_name(path), "inv\\u{202E}gol.exe\\u{000A}.log");
        assert_eq!(
            display_path(path),
            "/var/log/inv\\u{202E}gol.exe\\u{000A}.log"
        );
        assert_eq!(
            display_file_name(Path::new("/var/log/plain.log")),
            "plain.log"
        );
        assert_eq!(display_file_name(Path::new("/")), "/");
    }
}
