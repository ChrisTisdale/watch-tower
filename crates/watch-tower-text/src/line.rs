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

use crate::{needs_escape, push_escape};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::ops::Range;

/// What to do with ANSI color escape sequences in file content.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AnsiMode {
    /// Show the colors, mapped to the theme's palette.
    #[default]
    Render,
    /// Remove the escape sequences and show plain text.
    Strip,
}

/// A color named by an ANSI SGR sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnsiColor {
    /// One of the 256 indexed colors; 0-15 are the theme's palette.
    Indexed(u8),
    /// A 24-bit color: red, green and blue.
    Rgb(u8, u8, u8),
}

/// The style an ANSI SGR sequence gives a range of text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnsiStyle {
    /// The text color; `None` keeps the default.
    pub foreground: Option<AnsiColor>,
    /// The background color; `None` keeps the default.
    pub background: Option<AnsiColor>,
    /// Whether the text is bold.
    pub bold: bool,
    /// Whether the text is underlined.
    pub underline: bool,
}

impl AnsiStyle {
    const fn is_plain(&self) -> bool {
        self.foreground.is_none() && self.background.is_none() && !self.bold && !self.underline
    }

    fn apply_sgr(&mut self, params: &str) {
        let mut codes = params
            .split([';', ':'])
            .map(|code| code.parse::<u16>().unwrap_or(0));

        if params.is_empty() {
            *self = Self::default();
            return;
        }

        while let Some(code) = codes.next() {
            match code {
                0 => *self = Self::default(),
                1 => self.bold = true,
                4 => self.underline = true,
                22 => self.bold = false,
                24 => self.underline = false,
                30..=37 => self.foreground = u8::try_from(code - 30).ok().map(AnsiColor::Indexed),
                90..=97 => self.foreground = u8::try_from(code - 90 + 8).ok().map(AnsiColor::Indexed),
                39 => self.foreground = None,
                40..=47 => self.background = u8::try_from(code - 40).ok().map(AnsiColor::Indexed),
                100..=107 => self.background = u8::try_from(code - 100 + 8).ok().map(AnsiColor::Indexed),
                49 => self.background = None,
                38 | 48 => {
                    let color = match codes.next() {
                        Some(5) => codes
                            .next()
                            .and_then(|n| u8::try_from(n).ok())
                            .map(AnsiColor::Indexed),
                        Some(2) => {
                            let mut channel = || codes.next().and_then(|n| u8::try_from(n).ok()).unwrap_or(0);
                            Some(AnsiColor::Rgb(channel(), channel(), channel()))
                        }
                        _ => None,
                    };

                    if code == 38 {
                        self.foreground = color;
                    } else {
                        self.background = color;
                    }
                }
                _ => {}
            }
        }
    }
}

/// How a line is turned into display text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineOptions {
    /// What to do with ANSI escape sequences.
    pub ansi: AnsiMode,
    /// Columns between tab stops when tabs are expanded.
    pub tab_width: usize,
    /// Mark tabs with an arrow.
    pub show_whitespace: bool,
    /// Show control and bidirectional formatting characters as `\u{XXXX}`,
    /// so a line can't hide or visually reorder its content.
    pub escape_controls: bool,
}

impl Default for LineOptions {
    fn default() -> Self {
        Self {
            ansi: AnsiMode::Render,
            tab_width: 4,
            show_whitespace: false,
            escape_controls: true,
        }
    }
}

/// A line ready to draw: its display text and the ranges styled by ANSI codes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedLine {
    /// The text to draw.
    pub text: String,
    /// Byte ranges of `text` with an ANSI style, in order and not overlapping.
    pub ansi: Vec<(Range<usize>, AnsiStyle)>,
    /// Byte ranges of `text` that mark an expanded tab.
    pub whitespace_marks: Vec<Range<usize>>,
    /// Width of the text in monospace columns.
    pub columns: usize,
}

const TAB_MARK: char = '→';

/// Whether `c` takes two columns in a monospace font (CJK, full-width forms and emoji).
#[must_use]
pub const fn is_wide(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{303E}'
        | '\u{3041}'..='\u{33FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A000}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{1F300}'..='\u{1F64F}'
        | '\u{1F900}'..='\u{1F9FF}'
        | '\u{20000}'..='\u{3FFFD}')
}

fn take_escape<'a>(rest: &mut std::iter::Peekable<std::str::CharIndices<'a>>, raw: &'a str) -> Option<&'a str> {
    match rest.peek().map(|&(_, c)| c) {
        Some('[') => {
            let (open, _) = rest.next()?;
            for (ix, c) in rest.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    let params = &raw[open + 1..ix];
                    return (c == 'm').then_some(params);
                }
            }

            None
        }
        Some(']') => {
            // Operating system command: ends with BEL or ESC \.
            rest.next();
            while let Some((_, c)) = rest.next() {
                if c == '\u{7}' {
                    break;
                }

                if c == '\x1b' {
                    if rest.peek().map(|&(_, c)| c) == Some('\\') {
                        rest.next();
                    }

                    break;
                }
            }

            None
        }
        Some(_) => {
            rest.next();
            None
        }
        None => None,
    }
}

/// `raw` without its ANSI escape sequences, borrowed when it has none.
/// Control characters are kept, so search compares the text as written.
#[must_use]
pub fn strip_ansi(raw: &str) -> Cow<'_, str> {
    let Some(mut escape) = raw.find('\x1b') else {
        return Cow::Borrowed(raw);
    };

    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        text.push_str(&rest[..escape]);
        let mut chars = rest[escape + 1..].char_indices().peekable();
        take_escape(&mut chars, &rest[escape + 1..]);
        let Some((after, _)) = chars.next() else {
            break;
        };

        rest = &rest[escape + 1 + after..];
        let Some(next) = rest.find('\x1b') else {
            text.push_str(rest);
            break;
        };

        escape = next;
    }

    Cow::Owned(text)
}

/// Removes ANSI escape sequences (keeping their colors unless stripping),
/// expands tabs to the next tab stop, and shows control and bidirectional
/// formatting characters as escapes.
#[must_use]
pub fn prepare_line(raw: &str, options: &LineOptions) -> PreparedLine {
    let mut line = PreparedLine {
        text: String::with_capacity(raw.len()),
        ..PreparedLine::default()
    };

    let mut style = AnsiStyle::default();
    let mut style_start = 0;
    let mut chars = raw.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        match c {
            '\x1b' => {
                if let Some(params) = take_escape(&mut chars, raw)
                    && options.ansi == AnsiMode::Render
                {
                    let mut next = style.clone();
                    next.apply_sgr(params);
                    if next != style {
                        if !style.is_plain() && style_start < line.text.len() {
                            line.ansi.push((style_start..line.text.len(), style));
                        }

                        style = next;
                        style_start = line.text.len();
                    }
                }
            }
            '\t' if options.tab_width > 0 => {
                let spaces = options.tab_width - line.columns % options.tab_width;
                let start = line.text.len();
                if options.show_whitespace {
                    line.text.push(TAB_MARK);
                    line.whitespace_marks.push(start..line.text.len());
                    line.text.extend(std::iter::repeat_n(' ', spaces - 1));
                } else {
                    line.text.extend(std::iter::repeat_n(' ', spaces));
                }

                line.columns += spaces;
            }
            c if options.escape_controls && needs_escape(c) => {
                let start = line.text.len();
                push_escape(&mut line.text, c);
                line.columns += line.text.len() - start;
            }
            c => {
                line.text.push(c);
                line.columns += if is_wide(c) { 2 } else { 1 };
            }
        }
    }

    if !style.is_plain() && style_start < line.text.len() {
        line.ansi.push((style_start..line.text.len(), style));
    }

    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(raw: &str) -> PreparedLine {
        prepare_line(raw, &LineOptions::default())
    }

    #[test]
    fn plain_lines_are_unchanged() {
        let line = render("2026-12-04 INFO started");
        assert_eq!(line.text, "2026-12-04 INFO started");
        assert_eq!(line.ansi.len(), 0, "{:?}", line.ansi);
        assert_eq!(line.columns, 23);
    }

    #[test]
    fn ansi_color_codes_become_runs() {
        let line = render("\x1b[31mERROR\x1b[0m done \x1b[1;33mWARN\x1b[0m");
        assert_eq!(line.text, "ERROR done WARN");
        assert_eq!(
            line.ansi,
            vec![
                (
                    0..5,
                    AnsiStyle {
                        foreground: Some(AnsiColor::Indexed(1)),
                        ..AnsiStyle::default()
                    }
                ),
                (
                    11..15,
                    AnsiStyle {
                        foreground: Some(AnsiColor::Indexed(3)),
                        bold: true,
                        ..AnsiStyle::default()
                    }
                ),
            ]
        );
    }

    #[test]
    fn extended_colors_and_other_sequences_are_parsed_or_removed() {
        let line = render("\x1b[38;5;208mA\x1b[48;2;1;2;3mB\x1b[39;49m\x1b[2KC\x1b]0;title\x07D");
        assert_eq!(line.text, "ABCD");
        assert_eq!(line.ansi[0].1.foreground, Some(AnsiColor::Indexed(208)));
        assert_eq!(line.ansi[1].1.background, Some(AnsiColor::Rgb(1, 2, 3)));
        assert_eq!(line.ansi.len(), 2);
    }

    #[test]
    fn stripping_drops_colors_and_keeps_text() {
        let options = LineOptions {
            ansi: AnsiMode::Strip,
            ..LineOptions::default()
        };

        let line = prepare_line("\x1b[31mred\x1b[0m text", &options);
        assert_eq!(line.text, "red text");
        assert_eq!(line.ansi.len(), 0, "{:?}", line.ansi);
    }

    #[test]
    fn strip_ansi_removes_what_the_log_view_does() {
        const PARTS: [&str; 16] = [
            "\x1b", "\x1b[", "\x1b[31m", "\x1b[2K", "\x1b]0;", "\x1b\\", "\u{7}", "]", "[", "m", ";1", "text", "é",
            "日", "\t", "\u{202E}",
        ];

        let options = LineOptions {
            ansi: AnsiMode::Strip,
            tab_width: 0,
            show_whitespace: false,
            escape_controls: false,
        };

        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % 1_000_003).expect("fits") % below
        };

        for _ in 0..20_000 {
            let raw: String = (0..random(12))
                .map(|_| PARTS[random(PARTS.len())])
                .collect();

            assert_eq!(
                strip_ansi(&raw),
                prepare_line(&raw, &options).text,
                "{raw:?}"
            );
        }
    }

    #[test]
    fn strip_ansi_removes_escapes_and_keeps_other_text() {
        assert!(matches!(strip_ansi("plain"), Cow::Borrowed("plain")));
        assert_eq!(strip_ansi("\x1b[1mbold\x1b[0m"), "bold");
        assert_eq!(strip_ansi("\x1b[1ma\u{202E}b\tc"), "a\u{202E}b\tc");
    }

    #[test]
    fn control_and_bidi_characters_in_lines_are_shown_as_escapes() {
        let line = render("user=admin\u{202E}nimda=resu\u{0}end\u{7f}");
        assert_eq!(
            line.text,
            "user=admin\\u{202E}nimda=resu\\u{0000}end\\u{007F}"
        );
        assert_eq!(line.columns, line.text.chars().count());
        assert_eq!(render("a\u{2066}b\u{85}c").text, "a\\u{2066}b\\u{0085}c");
        assert_eq!(render("\x1b[31mred\x1b[0m\tx").text, "red x");
        assert_eq!(render("héllo 世界").text, "héllo 世界");
    }

    #[test]
    fn tabs_expand_to_the_next_tab_stop() {
        assert_eq!(render("a\tb").text, "a   b");
        assert_eq!(render("abcd\tb").text, "abcd    b");
        assert_eq!(
            render("plain\tTAB\tseparated").text,
            "plain   TAB separated"
        );

        let eight = LineOptions {
            tab_width: 8,
            ..LineOptions::default()
        };

        assert_eq!(prepare_line("ab\tc", &eight).text, "ab      c");
        assert_eq!(render("日本\tx").text, "日本    x");
        assert_eq!(render("日本\tx").columns, 9);
    }

    #[test]
    fn shown_whitespace_marks_tabs() {
        let options = LineOptions {
            show_whitespace: true,
            ..LineOptions::default()
        };

        let line = prepare_line("a\tb", &options);
        assert_eq!(line.text, "a→  b");
        assert_eq!(line.whitespace_marks, vec![1..4]);
    }
}
