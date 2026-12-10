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
//! every reader of the file (the log view and search) shows a line the same
//! way.

/// The most bytes of a line that are shown; the rest is cut.
pub const MAX_DISPLAY_LINE_BYTES: usize = 16 * 1024;

/// `raw` without its trailing `\n` and `\r` bytes.
#[must_use]
pub fn trim_line_ending(raw: &[u8]) -> &[u8] {
    let end = raw
        .iter()
        .rposition(|&byte| byte != b'\n' && byte != b'\r')
        .map_or(0, |ix| ix + 1);
    &raw[..end]
}

/// A line's raw bytes cut to at most [`MAX_DISPLAY_LINE_BYTES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CappedLine<'a> {
    /// The bytes kept, at most [`MAX_DISPLAY_LINE_BYTES`].
    pub bytes: &'a [u8],
    /// Whether the line was longer and `bytes` holds only its start.
    pub truncated: bool,
}

/// At most [`MAX_DISPLAY_LINE_BYTES`] of `raw`, and whether it was cut.
#[must_use]
pub fn cap_line(raw: &[u8]) -> CappedLine<'_> {
    if raw.len() > MAX_DISPLAY_LINE_BYTES {
        CappedLine {
            bytes: &raw[..MAX_DISPLAY_LINE_BYTES],
            truncated: true,
        }
    } else {
        CappedLine {
            bytes: raw,
            truncated: false,
        }
    }
}

/// A line as the viewer shows it: its bytes decoded lossily as UTF-8, cut
/// at 16 KiB. The UI marks a `truncated` line.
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
    pub fn decode(raw: &[u8], truncated: bool) -> Self {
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

    #[test]
    fn lines_are_cut_only_past_the_limit() {
        let exact = vec![b'a'; MAX_DISPLAY_LINE_BYTES];
        assert_eq!(
            cap_line(&exact),
            CappedLine {
                bytes: exact.as_slice(),
                truncated: false,
            }
        );

        let long = vec![b'a'; MAX_DISPLAY_LINE_BYTES + 1];
        let capped = cap_line(&long);
        assert!(capped.truncated);
        assert_eq!(capped.bytes.len(), MAX_DISPLAY_LINE_BYTES);
        let line = DisplayLine::decode(capped.bytes, capped.truncated);
        assert_eq!(line.text, "a".repeat(MAX_DISPLAY_LINE_BYTES));
        assert!(line.truncated);
    }

    #[test]
    fn a_character_across_the_limit_is_cut_the_same_way_everywhere() {
        let mut line = vec![b'a'; MAX_DISPLAY_LINE_BYTES - 1];
        line.extend_from_slice("é".as_bytes());
        let capped = cap_line(&line);
        assert!(capped.truncated);
        assert!(
            DisplayLine::decode(capped.bytes, capped.truncated)
                .text
                .starts_with(&format!(
                    "{}\u{fffd}",
                    "a".repeat(MAX_DISPLAY_LINE_BYTES - 1)
                ))
        );
    }
}
