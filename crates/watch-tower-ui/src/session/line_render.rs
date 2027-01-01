/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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

use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use gpui_kit::component::ThemeColor;
use gpui_kit::{FontWeight, HighlightStyle, Hsla, Rgba, UnderlineStyle, px};
use std::borrow::Cow;
use std::ops::Range;
use watch_tower_text::{AnsiColor, PreparedLine};

#[must_use]
pub fn shown_text(text: &str, truncated: bool) -> Cow<'_, str> {
    if truncated {
        Cow::Owned(format!(
            "{text} {}",
            watch_tower_localization::translate!("truncated")
        ))
    } else {
        Cow::Borrowed(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsiPalette {
    colors: [Hsla; 16],
}

impl AnsiPalette {
    #[must_use]
    pub const fn from_theme(theme: &ThemeColor) -> Self {
        Self {
            colors: [
                theme.muted_foreground,
                theme.red,
                theme.green,
                theme.yellow,
                theme.blue,
                theme.magenta,
                theme.cyan,
                theme.foreground,
                theme.muted_foreground,
                theme.red_light,
                theme.green_light,
                theme.yellow_light,
                theme.blue_light,
                theme.magenta_light,
                theme.cyan_light,
                theme.foreground,
            ],
        }
    }

    #[must_use]
    pub fn resolve(&self, color: &AnsiColor) -> Hsla {
        let rgb = |r: u8, g: u8, b: u8| -> Hsla {
            Rgba {
                r: f32::from(r) / 255.0,
                g: f32::from(g) / 255.0,
                b: f32::from(b) / 255.0,
                a: 1.0,
            }
            .into()
        };

        match *color {
            AnsiColor::Indexed(ix @ 0..=15) => self.colors[usize::from(ix)],
            AnsiColor::Indexed(ix @ 16..=231) => {
                let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
                let n = ix - 16;
                rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
            }
            AnsiColor::Indexed(ix) => {
                let gray = 8 + (ix - 232) * 10;
                rgb(gray, gray, gray)
            }
            AnsiColor::Rgb(r, g, b) => rgb(r, g, b),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenColors {
    pub color: Option<Hsla>,
    pub background: Option<Hsla>,
    pub bold: bool,
}

#[derive(Debug, Clone)]
pub struct RunColors {
    pub row_background: Hsla,
    pub token: Option<TokenColors>,
    pub search_match: Hsla,
    pub current_match: Hsla,
    pub whitespace: Hsla,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Ansi(usize),
    Token,
    Search,
    Current,
    Whitespace,
}

fn apply_layer(
    layer: Layer,
    line: &PreparedLine,
    ansi_palette: &AnsiPalette,
    colors: &RunColors,
    style: &mut HighlightStyle,
    background: &mut Hsla,
) {
    match layer {
        Layer::Ansi(ix) => {
            let ansi = &line.ansi[ix].1;
            if let Some(bg) = &ansi.background {
                let bg = ansi_palette.resolve(bg);
                *background = background.blend(bg);
                style.background_color = Some(bg);
            }

            if let Some(fg) = &ansi.foreground {
                style.color = Some(ansi_palette.resolve(fg));
            }

            if ansi.bold {
                style.font_weight = Some(FontWeight::BOLD);
            }

            if ansi.underline {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: None,
                    wavy: false,
                });
            }
        }
        Layer::Token => {
            if let Some(token) = &colors.token {
                if let Some(color) = token.color {
                    style.color = Some(color);
                }

                if let Some(bg) = token.background {
                    *background = background.blend(bg);
                    style.background_color = Some(bg);
                }

                if token.bold {
                    style.font_weight = Some(FontWeight::BOLD);
                }
            }
        }
        Layer::Search | Layer::Current => {
            let bg = if layer == Layer::Current {
                colors.current_match
            } else {
                colors.search_match
            };

            *background = colors.row_background.blend(bg);
            style.background_color = Some(bg);
            if layer == Layer::Current {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(Hsla { a: 1.0, ..bg }),
                    wavy: false,
                });
            }
        }
        Layer::Whitespace => style.color = Some(colors.whitespace),
    }
}

#[must_use]
pub fn build_highlights(
    line: &PreparedLine,
    tokens: &[Range<usize>],
    search: &[Range<usize>],
    current_search: Option<usize>,
    ansi_palette: &AnsiPalette,
    colors: &RunColors,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut layers: Vec<(Range<usize>, Layer)> = Vec::new();
    layers.extend(
        line.ansi
            .iter()
            .enumerate()
            .map(|(ix, (range, _))| (range.clone(), Layer::Ansi(ix))),
    );

    if colors.token.is_some() {
        layers.extend(tokens.iter().map(|range| (range.clone(), Layer::Token)));
    }

    layers.extend(search.iter().enumerate().map(|(ix, range)| {
        let layer = if Some(ix) == current_search {
            Layer::Current
        } else {
            Layer::Search
        };

        (range.clone(), layer)
    }));

    layers.extend(
        line.whitespace_marks
            .iter()
            .map(|range| (range.clone(), Layer::Whitespace)),
    );

    let text_len = line.text.len();
    layers.retain(|(range, _)| range.start < range.end && range.end <= text_len);
    if layers.is_empty() {
        return Vec::new();
    }

    let mut bounds: Vec<usize> = layers
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .collect();

    bounds.sort_unstable();
    bounds.dedup();

    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let segment = start..end;
        if !line.text.is_char_boundary(segment.start) || !line.text.is_char_boundary(segment.end) {
            continue;
        }

        let mut style = HighlightStyle::default();
        let mut any = false;
        let mut background = colors.row_background;
        // Later layers win: ANSI, then rule tokens, then search, then whitespace marks.
        for (range, layer) in &layers {
            if range.start > segment.start || range.end < segment.end {
                continue;
            }

            any = true;
            apply_layer(
                *layer,
                line,
                ansi_palette,
                colors,
                &mut style,
                &mut background,
            );
        }

        if !any {
            continue;
        }

        if let Some(color) = style.color {
            style.color = Some(ensure_contrast(color, background, MIN_TEXT_CONTRAST));
        }

        match highlights.last_mut() {
            Some((range, last)) if range.end == start && *last == style => range.end = end,
            _ => highlights.push((segment, style)),
        }
    }

    highlights
}

/// The parts of `highlights` in `range`, counted from its start.
#[must_use]
pub fn highlights_in(
    highlights: &[(Range<usize>, HighlightStyle)],
    range: &Range<usize>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    highlights
        .iter()
        .map(|(part, style)| (part.start.max(range.start)..part.end.min(range.end), *style))
        .filter(|(part, _)| part.start < part.end)
        .map(|(part, style)| (part.start - range.start..part.end - range.start, style))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use watch_tower_text::{LineOptions, prepare_line};

    fn render(raw: &str) -> PreparedLine {
        prepare_line(raw, &LineOptions::default())
    }

    #[test]
    fn indexed_colors_resolve_to_the_xterm_cube_and_ramp() {
        let palette = AnsiPalette {
            colors: [Hsla::default(); 16],
        };

        let red: Rgba = palette.resolve(&AnsiColor::Indexed(196)).into();
        assert!((red.r - 1.0).abs() < 0.01 && red.g < 0.01 && red.b < 0.01);
        let gray: Rgba = palette.resolve(&AnsiColor::Indexed(244)).into();
        assert!((gray.r - 128.0 / 255.0).abs() < 0.01);
    }

    #[test]
    fn highlights_are_split_between_the_rows_of_a_line() {
        let style = HighlightStyle::default();
        let highlights = [(2..5, style), (8..14, style), (15..16, style)];
        let in_row = |range| {
            highlights_in(&highlights, &range)
                .into_iter()
                .map(|(part, _)| part)
                .collect::<Vec<_>>()
        };

        assert_eq!(in_row(0..10), [2..5, 8..10]);
        assert_eq!(in_row(10..20), [0..4, 5..6]);
        assert_eq!(in_row(20..30), Vec::<Range<usize>>::new());
    }

    #[test]
    fn highlights_are_sorted_and_do_not_overlap() {
        let line = prepare_line(
            "\x1b[32mok\x1b[0m\tERROR \x1b[1;31mfound\x1b[0m",
            &LineOptions {
                show_whitespace: true,
                ..LineOptions::default()
            },
        );

        assert_eq!(line.text, "ok→ ERROR found");
        let palette = AnsiPalette {
            colors: [gpui_kit::black(); 16],
        };

        let colors = RunColors {
            row_background: gpui_kit::white(),
            token: None,
            search_match: gpui_kit::yellow(),
            current_match: gpui_kit::yellow(),
            whitespace: gpui_kit::blue(),
        };

        let runs = build_highlights(&line, &[], &[], None, &palette, &colors);
        for pair in runs.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }

        let ranges: Vec<Range<usize>> = runs.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, vec![0..2, 2..5, 12..17]);
        assert!(runs[1].1.color.is_some());
        assert_eq!(runs[2].1.font_weight, Some(FontWeight::BOLD));
    }

    #[test]
    fn rule_tokens_layer_between_ansi_and_whitespace() {
        let line = prepare_line(
            "\x1b[32mok\x1b[0m ERROR\tfound ERROR",
            &LineOptions {
                show_whitespace: true,
                ..LineOptions::default()
            },
        );

        assert_eq!(line.text, "ok ERROR→   found ERROR");
        let palette = AnsiPalette {
            colors: [gpui_kit::black(); 16],
        };

        let colors = RunColors {
            row_background: gpui_kit::white(),
            token: Some(TokenColors {
                color: Some(gpui_kit::red()),
                background: Some(gpui_kit::yellow().opacity(0.35)),
                bold: true,
            }),
            search_match: gpui_kit::yellow(),
            current_match: gpui_kit::yellow(),
            whitespace: gpui_kit::blue(),
        };

        let tokens = [3..8, 8..13];
        let runs = build_highlights(&line, &tokens, &[], None, &palette, &colors);
        let ranges: Vec<Range<usize>> = runs.iter().map(|(range, _)| range.clone()).collect();
        let tab = 8..8 + "→".len();
        assert_eq!(ranges, vec![0..2, 3..8, tab.clone(), tab.end..13]);
        assert_eq!(runs[1].1.font_weight, Some(FontWeight::BOLD));
        assert!(runs[1].1.background_color.is_some());
        assert_eq!(runs[2].1.font_weight, Some(FontWeight::BOLD));
        assert!(runs[2].1.background_color.is_some());
        assert_ne!(runs[2].1.color, runs[1].1.color);
        let plain = RunColors {
            token: None,
            ..colors
        };

        assert_eq!(
            build_highlights(&line, &tokens, &[], None, &palette, &plain).len(),
            2
        );
    }

    #[test]
    fn search_matches_layer_over_rule_tokens() {
        let line = render("\x1b[32mok\x1b[0m ERROR found ERROR");
        let palette = AnsiPalette {
            colors: [gpui_kit::black(); 16],
        };

        let colors = RunColors {
            row_background: gpui_kit::white(),
            token: Some(TokenColors {
                color: Some(gpui_kit::red()),
                background: None,
                bold: true,
            }),
            search_match: gpui_kit::yellow().opacity(0.35),
            current_match: gpui_kit::yellow().opacity(0.6),
            whitespace: gpui_kit::black(),
        };

        let tokens = [3..8, 15..20];
        let search = [Range { start: 4, end: 11 }];
        let runs = build_highlights(&line, &tokens, &search, Some(0), &palette, &colors);
        for pair in runs.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }

        let starts: Vec<usize> = runs.iter().map(|(range, _)| range.start).collect();
        assert_eq!(starts, [0, 3, 4, 8, 15]);
        assert_eq!(runs[2].1.font_weight, Some(FontWeight::BOLD));
        assert!(runs[2].1.background_color.is_some());
        assert!(runs[2].1.underline.is_some());

        let other = build_highlights(&line, &tokens, &search, None, &palette, &colors);
        assert!(other[2].1.underline.is_none());
    }

    #[test]
    fn plain_lines_have_no_highlights() {
        let line = render("plain text");
        let palette = AnsiPalette {
            colors: [gpui_kit::black(); 16],
        };

        let colors = RunColors {
            row_background: gpui_kit::white(),
            token: None,
            search_match: gpui_kit::yellow(),
            current_match: gpui_kit::yellow(),
            whitespace: gpui_kit::blue(),
        };

        assert_eq!(
            build_highlights(&line, &[], &[], None, &palette, &colors),
            Vec::new()
        );
    }

    #[test]
    fn truncated_lines_end_with_the_marker() {
        assert_eq!(shown_text("short", false), "short");
        assert!(shown_text("cut", true).starts_with("cut "));
        assert!(shown_text("cut", true).len() > "cut ".len());
    }
}
