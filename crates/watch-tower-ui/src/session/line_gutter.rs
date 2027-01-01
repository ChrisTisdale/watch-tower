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

use crate::highlight_engine::{MIN_TEXT_CONTRAST, contrast_ratio, ensure_contrast, is_light};
use crate::style::ContentMetrics;
use gpui_kit::component::Theme;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Hsla, Pixels, SharedString, div, px};
use watch_tower_localization::format_line_number;

const MIN_DIGITS: usize = 4;
const GUTTER_PADDING: f32 = 20.0;
const SELECTED_BAR_WIDTH: f32 = 2.0;
const NUMBER_CONTRAST: f32 = 3.0;
/// Below this contrast with the background, the theme's tab bar color can't
/// set the gutter apart, so a tint of the foreground is used instead.
const MIN_GUTTER_CONTRAST: f32 = 1.05;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GutterColors {
    pub background: Hsla,
    border: Hsla,
    number: Hsla,
    selected_number: Hsla,
    selected_bar: Hsla,
}

#[must_use]
pub fn gutter_background(tab_bar: Hsla, background: Hsla, foreground: Hsla) -> Hsla {
    let opaque_tab_bar = background.blend(tab_bar);
    if contrast_ratio(opaque_tab_bar, background) >= MIN_GUTTER_CONTRAST {
        return tab_bar;
    }

    let tint = if is_light(background) { 0.03 } else { 0.04 };
    background.blend(foreground.opacity(tint))
}

impl GutterColors {
    #[must_use]
    pub fn from_theme(theme: &Theme) -> Self {
        let background = gutter_background(theme.tab_bar, theme.background, theme.foreground);
        let opaque = theme.background.blend(background);
        Self {
            background,
            border: theme.border,
            number: ensure_contrast(theme.muted_foreground, opaque, NUMBER_CONTRAST),
            selected_number: ensure_contrast(theme.foreground, opaque, MIN_TEXT_CONTRAST),
            selected_bar: theme.primary,
        }
    }
}

#[must_use]
pub fn gutter_width(max_line_number: usize, digit_advance: Pixels) -> Pixels {
    let shown = format_line_number(max_line_number.max(1));
    let width = shown.chars().count().max(MIN_DIGITS);
    width * digit_advance + px(GUTTER_PADDING)
}

#[must_use]
pub fn gutter_cell(
    line_number: usize,
    width: Pixels,
    selected: bool,
    colors: &GutterColors,
    metrics: &ContentMetrics,
    group: impl Into<SharedString>,
) -> Div {
    div()
        .relative()
        .h_full()
        .w(width)
        .flex_shrink_0()
        .flex()
        .items_start()
        .justify_end()
        .pr_2()
        .bg(colors.background)
        .border_r_1()
        .border_color(colors.border)
        .text_size(metrics.gutter_font_size)
        .text_color(if selected {
            colors.selected_number
        } else {
            colors.number
        })
        .group_hover(group, |style| style.text_color(colors.selected_number))
        .when(selected, |cell| {
            cell.font_weight(FontWeight::SEMIBOLD).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(SELECTED_BAR_WIDTH))
                    .bg(colors.selected_bar),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .h(metrics.row_height)
                .child(format_line_number(line_number)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(raw: &str) -> Hsla {
        let value = u32::from_str_radix(raw.trim_start_matches('#'), 16).unwrap();
        gpui_kit::rgb(value).into()
    }

    #[test]
    fn gutter_grows_with_the_largest_line_number() {
        let digit = px(7.8);
        assert_eq!(gutter_width(1, digit), gutter_width(9_999, digit));
        assert!(gutter_width(100_000, digit) > gutter_width(9_999, digit));
        assert!(gutter_width(10_000_000, digit) > gutter_width(100_000, digit));
        assert!(gutter_width(9_999, px(10.0)) > gutter_width(9_999, digit));
    }

    #[test]
    fn gutter_stands_apart_when_the_tab_bar_matches_the_background() {
        let background = hex("#1A1B26");
        let foreground = hex("#C0CAF5");
        let gutter = gutter_background(background, background, foreground);
        assert!(contrast_ratio(gutter, background) > 1.05);
        let tab_bar = hex("#E6E9EF");
        let light = hex("#EFF1F5");
        let darker = hex("#CCD0DA");
        assert_eq!(gutter_background(darker, light, foreground), darker);
        assert_ne!(gutter_background(tab_bar, tab_bar, foreground), tab_bar);
    }
}
