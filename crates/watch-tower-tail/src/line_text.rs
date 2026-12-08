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

//! Turning a line's raw bytes into the text shown for it, in one place, so
//! every reader of the file (the log view now, search later) shows a line
//! the same way.

/// The most bytes of a line that are shown; longer lines are cut and marked.
pub(crate) const MAX_DISPLAY_LINE_BYTES: usize = 16 * 1024;

/// `raw` without its trailing `\n` and `\r` bytes.
#[must_use]
pub(crate) fn trim_line_ending(raw: &[u8]) -> &[u8] {
    let end = raw
        .iter()
        .rposition(|&byte| byte != b'\n' && byte != b'\r')
        .map_or(0, |ix| ix + 1);
    &raw[..end]
}

/// A line as the viewer shows it: its bytes decoded lossily as UTF-8, cut
/// at [`MAX_DISPLAY_LINE_BYTES`]. The UI marks a `truncated` line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayLine {
    /// The decoded text, cut at the limit.
    pub text: String,
    /// Whether the line was longer and `text` holds only its start.
    pub truncated: bool,
}

impl DisplayLine {
    /// The line for `raw` bytes that were already cut, if `truncated`.
    #[must_use]
    pub(crate) fn decode(raw: &[u8], truncated: bool) -> Self {
        Self {
            text: String::from_utf8_lossy(raw).into_owned(),
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_are_removed() {
        assert_eq!(trim_line_ending(b"text\r\n"), b"text");
        assert_eq!(trim_line_ending(b"text\n"), b"text");
        assert_eq!(trim_line_ending(b"text"), b"text");
        assert_eq!(trim_line_ending(b"\r\n"), b"");
        assert_eq!(trim_line_ending(b"a\rb\n"), b"a\rb");
    }

    #[test]
    fn invalid_utf8_is_decoded_lossily() {
        assert_eq!(
            DisplayLine::decode(b"ok \xff end", false).text,
            "ok \u{fffd} end"
        );
    }
}
