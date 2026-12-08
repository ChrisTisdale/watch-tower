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

//! One row of the log view: the gutter, the level stripe, the row tint or
//! selection, and the styled line text, scrolled horizontally.

use crate::highlight_engine::{CompiledHighlightRule, MIN_TEXT_CONTRAST, RowStyle, ensure_contrast, resolve_row_style};
use crate::rule_color::HighlightPalette;
use crate::session::line_gutter::{GutterColors, gutter_cell};
use crate::session::line_render::{AnsiPalette, RunColors, TokenColors, build_highlights};
use crate::style::{ContentMetrics, LEVEL_STRIPE_WIDTH};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Theme, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Div, ElementId, Hsla, Pixels, Point, ScrollEvent, Size, Stateful, StyledText, Window, canvas, div,
    linear_color_stop, linear_gradient, point, px, size,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use watch_tower_text::{PreparedLine, prepare_line};

/// Left padding of the line text inside its cell.
const TEXT_PADDING: f32 = 8.0;
/// Width of the fade at the right edge of a clipped line.
const CLIP_FADE_WIDTH: f32 = 12.0;
/// Room past the end of the longest line when scrolled fully right.
const END_PADDING: f32 = 24.0;
/// Group name rows use for hover styling.
pub const ROW_GROUP: &str = "log-row";

/// Horizontal scroll position of a list's line text. The gutter doesn't
/// scroll, so this is kept apart from the list's vertical scroll handle and
/// applied to each row's text.
#[derive(Debug, Clone, Default)]
pub struct HorizontalScroll {
    offset: Rc<Cell<Pixels>>,
    viewport: Rc<Cell<Bounds<Pixels>>>,
    content_width: Rc<Cell<Pixels>>,
}

impl HorizontalScroll {
    /// How far the text is scrolled to the left, as a positive distance.
    #[must_use]
    pub fn offset(&self) -> Pixels {
        self.offset.get()
    }

    /// Width of the area the text is drawn in.
    #[must_use]
    pub fn viewport_width(&self) -> Pixels {
        self.viewport.get().size.width
    }

    fn max_offset(&self) -> Pixels {
        (self.content_width.get() - self.viewport_width()).max(px(0.0))
    }

    /// Sets the width of the widest visible line, and keeps the offset in range.
    pub fn set_content_width(&self, width: Pixels) {
        self.content_width.set(width + px(END_PADDING));
        self.offset.set(self.offset.get().min(self.max_offset()));
    }

    /// Widens the content to `width` if it is wider, keeping the offset.
    /// Used while some rows on screen still wait for their text, which would
    /// otherwise narrow the content and scroll the text back to the left.
    pub fn grow_content_width(&self, width: Pixels) {
        let width = width + px(END_PADDING);
        if width > self.content_width.get() {
            self.content_width.set(width);
        }
    }

    /// Scrolls by `delta` pixels; returns whether the offset changed.
    #[must_use]
    pub fn scroll_by(&self, delta: Pixels) -> bool {
        let before = self.offset.get();
        self.offset
            .set((before - delta).clamp(px(0.0), self.max_offset()));
        self.offset.get() != before
    }

    /// Scrolls a horizontal wheel or trackpad event, returning whether it moved.
    #[must_use]
    pub fn handle_scroll(&self, event: &ScrollEvent, line_height: Pixels) -> bool {
        let delta = event.delta.pixel_delta(line_height);
        if delta.x.abs() <= delta.y.abs() {
            return false;
        }
        self.scroll_by(delta.x)
    }

    /// An invisible element that records the text area's bounds as it is laid out.
    #[must_use]
    pub fn measure(&self) -> impl IntoElement {
        let viewport = Rc::clone(&self.viewport);
        canvas(move |bounds, _, _| viewport.set(bounds), |_, (), _, _| {})
            .absolute()
            .size_full()
    }
}

impl gpui_kit::component::scroll::ScrollbarHandle for HorizontalScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.viewport.get()
    }

    fn offset(&self) -> Point<Pixels> {
        point(-self.offset.get(), px(0.0))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.offset
            .set((-offset.x).clamp(px(0.0), self.max_offset()));
    }

    fn content_size(&self) -> Size<Pixels> {
        let viewport = self.viewport.get().size;
        size(
            self.content_width.get().max(viewport.width),
            viewport.height,
        )
    }
}

/// Whether a list's render call is only measuring its first row's size.
///
/// `uniform_list` renders row 0 on its own to size its rows, besides the
/// visible range, so that call must not set the scrollable width: it would
/// replace the visible rows' width with the first row's.
#[must_use]
pub const fn is_measure_pass(range: &Range<usize>, item_count: usize) -> bool {
    item_count > 1 && range.start == 0 && range.end == 1
}

/// What every row of a list shares in one frame.
#[derive(Debug)]
pub struct RowContext {
    pub metrics: ContentMetrics,
    pub gutter_width: Pixels,
    pub gutter_colors: GutterColors,
    /// The colors highlight rules resolve against.
    pub palette: HighlightPalette,
    pub ansi_palette: AnsiPalette,
    /// The compiled highlight rules, in order.
    pub rules: Arc<[CompiledHighlightRule]>,
    pub background: Hsla,
    pub foreground: Hsla,
    pub selection: Hsla,
    pub hover: Hsla,
    pub ring: Hsla,
    pub whitespace: Hsla,
    pub scroll_offset: Pixels,
    pub viewport_width: Pixels,
    /// Whether the list has keyboard focus. Selection is dimmer without it.
    pub focused: bool,
}

impl RowContext {
    #[must_use]
    pub fn new(
        theme: &Theme,
        palette: HighlightPalette,
        rules: Arc<[CompiledHighlightRule]>,
        metrics: ContentMetrics,
        gutter_width: Pixels,
        scroll: &HorizontalScroll,
        focused: bool,
    ) -> Self {
        Self {
            gutter_width,
            gutter_colors: GutterColors::from_theme(theme),
            palette,
            ansi_palette: AnsiPalette::from_theme(theme),
            rules,
            background: theme.background,
            foreground: theme.foreground,
            selection: if focused {
                theme.selection
            } else {
                theme.selection.opacity(0.5)
            },
            hover: theme.list_hover,
            ring: theme.ring,
            whitespace: theme.muted_foreground.opacity(0.4),
            scroll_offset: scroll.offset(),
            viewport_width: scroll.viewport_width(),
            focused,
            metrics,
        }
    }

    /// Prepares a raw line for drawing and works out how the highlight rules
    /// style it. Rules match the prepared text, as it is shown.
    #[must_use]
    pub fn prepare(&self, raw: &str) -> (PreparedLine, RowStyle) {
        let line = prepare_line(raw, self.metrics.line_options);
        let style = resolve_row_style(&line.text, &self.rules, &self.palette);
        (line, style)
    }

    /// The width of a prepared line's text.
    #[must_use]
    pub fn text_width(&self, line: &PreparedLine) -> Pixels {
        line.columns * self.metrics.char_advance + px(TEXT_PADDING)
    }
}

/// One row's own state.
#[derive(Debug)]
pub struct RowSpec {
    pub id: ElementId,
    pub line_number: usize,
    pub line: PreparedLine,
    /// How the highlight rules style the row.
    pub style: RowStyle,
    pub selected: bool,
    /// The keyboard cursor is on this row.
    pub cursor: bool,
}

/// The colors of a row's text runs: the text a rule matched, and
/// whitespace marks. A whole-row rule draws its matched text in its text
/// color and weight over the row's tint; a matched-text rule also puts its
/// background behind it. `build_highlights` keeps the colors readable.
fn run_colors(style: &RowStyle, background: Hsla, whitespace: Hsla) -> RunColors {
    let token_background = style.background.filter(|_| style.matched_only);
    let token = (style.foreground.is_some() || token_background.is_some() || style.bold).then_some(TokenColors {
        color: style.foreground,
        background: token_background,
        bold: style.bold,
    });
    RunColors {
        row_background: background,
        token,
        whitespace,
    }
}

/// The level color stripe at a row's left edge.
fn level_stripe(color: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .h_full()
        .w(LEVEL_STRIPE_WIDTH)
        .bg(color)
}

/// The layer holding a row's text, scrolled horizontally to start at `left`.
fn text_layer(text: StyledText, left: Pixels) -> Div {
    div()
        .absolute()
        .top_0()
        .h_full()
        .left(left)
        .flex()
        .items_center()
        .whitespace_nowrap()
        .child(text)
}

/// The fade over the right edge of a row whose text is cut off.
fn clip_fade(background: Hsla) -> Div {
    div()
        .absolute()
        .right_0()
        .top_0()
        .h_full()
        .w(px(CLIP_FADE_WIDTH))
        .bg(linear_gradient(
            90.,
            linear_color_stop(background.opacity(0.0), 0.0),
            linear_color_stop(background, 1.0),
        ))
}

/// Draws one row: gutter, stripe, tint or selection, and the styled text.
#[must_use]
pub fn render_row(spec: RowSpec, cx_row: &RowContext) -> Stateful<Div> {
    let RowSpec {
        id,
        line_number,
        line,
        style,
        selected,
        cursor,
    } = spec;
    // A rule that styles only its matched text leaves the row alone.
    let tint = style.background.filter(|_| !style.matched_only);
    let mut background = tint.map_or(cx_row.background, |tint| cx_row.background.blend(tint));
    if selected {
        background = background.blend(cx_row.selection);
    }
    let row_text = style.foreground.filter(|_| !style.matched_only);
    let foreground = ensure_contrast(
        row_text.unwrap_or(cx_row.foreground),
        background,
        MIN_TEXT_CONTRAST,
    );
    let colors = run_colors(&style, background, cx_row.whitespace);
    let highlights = build_highlights(&line, &style.tokens, &cx_row.ansi_palette, &colors);
    let text_width = cx_row.text_width(&line);
    let clipped = text_width - cx_row.scroll_offset > cx_row.viewport_width && cx_row.viewport_width > px(0.0);
    let full_text = line.text.clone();
    let font_family = cx_row.metrics.font_family.clone();
    let font_size = cx_row.metrics.font_size;
    let hover = cx_row.hover;

    h_flex()
        .id(id.clone())
        .group(ROW_GROUP)
        .w_full()
        .h(cx_row.metrics.row_height)
        .font_family(cx_row.metrics.font_family.clone())
        .text_size(cx_row.metrics.font_size)
        .child(gutter_cell(
            line_number,
            cx_row.gutter_width,
            selected,
            cx_row.gutter_colors,
            &cx_row.metrics,
            ROW_GROUP,
        ))
        .child(
            div()
                .id(ElementId::NamedChild(Arc::new(id), "text".into()))
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .bg(background)
                .when(!selected, |cell| {
                    cell.group_hover(ROW_GROUP, move |s| s.bg(hover))
                })
                .when(cursor && cx_row.focused, |cell| {
                    cell.border_1().border_color(cx_row.ring)
                })
                .text_color(foreground)
                .child(text_layer(
                    StyledText::new(line.text).with_highlights(highlights),
                    px(TEXT_PADDING) - cx_row.scroll_offset,
                ))
                .when_some(style.stripe, |cell, stripe| {
                    cell.child(level_stripe(stripe))
                })
                .when(clipped, |cell| {
                    cell.child(clip_fade(background))
                        .tooltip(move |window, cx| {
                            line_tooltip(
                                full_text.clone(),
                                font_family.clone(),
                                font_size,
                                window,
                                cx,
                            )
                        })
                }),
        )
}

/// A tooltip showing a whole clipped line, wrapped, in the content font.
fn line_tooltip(
    text: String,
    font_family: gpui_kit::SharedString,
    font_size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::AnyView {
    let foreground = cx.theme().popover_foreground;
    Tooltip::element(move |_, _| {
        div()
            .max_w(px(900.0))
            .font_family(font_family.clone())
            .text_size(font_size)
            .text_color(foreground)
            .whitespace_normal()
            .child(text.clone())
    })
    .build(window, cx)
}

/// Scrolls a list only along the axis of the gesture, so a vertical swipe
/// doesn't drift sideways in a wide log.
pub trait RestrictScrollAxis: Styled + Sized {
    #[must_use]
    fn scroll_one_axis(mut self) -> Self {
        self.style().restrict_scroll_to_axis = Some(true);
        self
    }
}

impl RestrictScrollAxis for gpui_kit::UniformList {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_row_alone_is_a_measure_pass() {
        assert!(is_measure_pass(&(0..1), 300));
        assert!(!is_measure_pass(&(0..1), 1));
        assert!(!is_measure_pass(&(0..40), 300));
        assert!(!is_measure_pass(&(5..6), 300));
    }

    #[test]
    fn matched_text_takes_the_rule_style() {
        let (white, red, tint) = (
            gpui_kit::white(),
            gpui_kit::red(),
            gpui_kit::yellow().opacity(0.2),
        );
        let row = RowStyle {
            foreground: Some(red),
            background: Some(tint),
            bold: true,
            ..RowStyle::default()
        };
        let token = run_colors(&row, white, white).token.unwrap();
        // A whole-row rule's tint is on the row, not behind the matched text.
        assert_eq!(
            (token.color, token.background, token.bold),
            (Some(red), None, true)
        );
        let matched = RowStyle {
            matched_only: true,
            ..row
        };
        let token = run_colors(&matched, white, white).token.unwrap();
        assert_eq!(token.background, Some(tint));
        let bold_only = RowStyle {
            bold: true,
            ..RowStyle::default()
        };
        assert!(
            run_colors(&bold_only, white, white)
                .token
                .is_some_and(|token| token.bold)
        );
        assert!(
            run_colors(&RowStyle::default(), white, white)
                .token
                .is_none()
        );
    }

    #[test]
    fn horizontal_scroll_stays_within_the_content() {
        let scroll = HorizontalScroll::default();
        scroll.viewport.set(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(100.0), px(50.0)),
        ));
        scroll.set_content_width(px(300.0));
        assert!(scroll.scroll_by(px(-50.0)));
        assert_eq!(scroll.offset(), px(50.0));
        assert!(scroll.scroll_by(px(-1000.0)));
        assert_eq!(scroll.offset(), px(224.0));
        assert!(scroll.scroll_by(px(1000.0)));
        assert_eq!(scroll.offset(), px(0.0));
        assert!(!scroll.scroll_by(px(10.0)));
        // Narrower content pulls the offset back.
        assert!(scroll.scroll_by(px(-200.0)));
        scroll.set_content_width(px(50.0));
        assert_eq!(scroll.offset(), px(0.0));
    }

    #[test]
    fn rows_waiting_for_text_keep_the_horizontal_offset() {
        let scroll = HorizontalScroll::default();
        scroll.viewport.set(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(100.0), px(50.0)),
        ));
        scroll.set_content_width(px(300.0));
        assert!(scroll.scroll_by(px(-150.0)));
        // Empty rows measure narrower, but don't narrow the content.
        scroll.grow_content_width(px(20.0));
        assert_eq!(scroll.offset(), px(150.0));
        assert!(scroll.scroll_by(px(-1000.0)));
        assert_eq!(scroll.offset(), px(224.0));
        // A wider row still widens it.
        scroll.grow_content_width(px(400.0));
        assert!(scroll.scroll_by(px(-1000.0)));
        assert_eq!(scroll.offset(), px(324.0));
    }
}
