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

//! Text shown in the interface without the UI.
//!
//! Control and bidirectional formatting characters are escaped here, so a
//! crafted file name can't hide or reorder the text shown around it. Lines of
//! file content are prepared for drawing in [`line`]: ANSI escapes parsed,
//! tabs expanded and the same characters escaped.

mod line;

pub use line::{AnsiColor, AnsiMode, AnsiStyle, LineOptions, PreparedLine, is_wide, prepare_line};
use std::borrow::Cow;

/// Whether `c` is shown as an escape: C0 and C1 control characters other
/// than tab, DEL, and the bidirectional marks, embeddings, overrides and
/// isolates, which could hide text or reorder it on screen ("Trojan Source").
const fn needs_escape(c: char) -> bool {
    matches!(c,
        '\u{0}'..='\u{8}'
        | '\u{a}'..='\u{1f}'
        | '\u{7f}'..='\u{9f}'
        | '\u{61c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}')
}

/// Appends `c` as `\u{XXXX}`. Every escaped character is below U+10000, so
/// four hex digits always suffice.
fn push_escape(text: &mut String, c: char) {
    let code = u32::from(c);
    text.push_str("\\u{");
    for shift in (0..4).rev() {
        let digit = char::from_digit((code >> (shift * 4)) & 0xF, 16).unwrap_or('0');
        text.push(digit.to_ascii_uppercase());
    }
    text.push('}');
}

/// `text` with control and bidirectional formatting characters shown as
/// `\u{XXXX}`, borrowed when it has none. Used for file names and paths, so
/// a crafted name can't hide or reorder the text shown around it.
#[must_use]
pub fn escape_controls(text: &str) -> Cow<'_, str> {
    if !text.chars().any(needs_escape) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if needs_escape(c) {
            push_escape(&mut escaped, c);
        } else {
            escaped.push(c);
        }
    }
    Cow::Owned(escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_and_bidi_characters_are_shown_as_escapes() {
        assert_eq!(
            escape_controls("user=admin\u{202E}nimda=resu\u{0}end\u{7f}"),
            "user=admin\\u{202E}nimda=resu\\u{0000}end\\u{007F}"
        );
        assert_eq!(
            escape_controls("a\u{2066}b\u{85}c"),
            "a\\u{2066}b\\u{0085}c"
        );
        assert!(matches!(
            escape_controls("héllo\t世界"),
            Cow::Borrowed("héllo\t世界")
        ));
    }
}
