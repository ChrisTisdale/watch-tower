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

use crate::highlight_engine::{CompiledHighlightRule, MIN_TEXT_CONTRAST, RowStyle, ensure_contrast, resolve_row_style};
use crate::rule_color::HighlightPalette;
use crate::session::line_gutter::{GutterColors, gutter_cell};
use crate::session::line_render::{AnsiPalette, RunColors, TokenColors, build_highlights, highlights_in};
use crate::session::wrapped_scroll::RowStarts;
use crate::style::{ContentMetrics, LEVEL_STRIPE_WIDTH};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Theme, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AccessibleAction, App, Bounds, Div, ElementId, HighlightStyle, Hsla, Pixels, Point, Role, ScrollEvent, Size,
    Stateful, StyledText, Window, canvas, div, linear_color_stop, linear_gradient, point, px, size,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use watch_tower_text::{PreparedLine, prepare_line};

pub const TEXT_PADDING: f32 = 8.0;
const CLIP_FADE_WIDTH: f32 = 12.0;
const END_PADDING: f32 = 24.0;
const KEY_SCROLL_COLUMNS: f32 = 8.0;
pub const ROW_GROUP: &str = "log-row";

#[derive(Debug, Clone, Default)]
pub struct HorizontalScroll {
    offset: Rc<Cell<Pixels>>,
    viewport: Rc<Cell<Bounds<Pixels>>>,
    content_width: Rc<Cell<Pixels>>,
}

impl HorizontalScroll {
    #[must_use]
    pub fn offset(&self) -> Pixels {
        self.offset.get()
    }

    #[must_use]
    pub fn viewport_width(&self) -> Pixels {
        self.viewport.get().size.width
    }

    fn max_offset(&self) -> Pixels {
        (self.content_width.get() - self.viewport_width()).max(px(0.0))
    }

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

    #[must_use]
    pub fn scroll_by(&self, delta: Pixels) -> bool {
        let before = self.offset.get();
        self.offset
            .set((before - delta).clamp(px(0.0), self.max_offset()));

        self.offset.get() != before
    }

    #[must_use]
    pub fn scroll_by_columns(&self, left: bool, char_advance: Pixels) -> bool {
        let step = KEY_SCROLL_COLUMNS * char_advance;
        self.scroll_by(if left { step } else { -step })
    }

    #[must_use]
    pub fn handle_scroll(&self, event: &ScrollEvent, line_height: Pixels) -> bool {
        let delta = event.delta.pixel_delta(line_height);
        if delta.x.abs() <= delta.y.abs() {
            return false;
        }

        self.scroll_by(delta.x)
    }

    pub fn reset(&self) {
        self.offset.set(px(0.0));
    }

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

#[derive(Debug)]
pub struct RowContext {
    pub metrics: ContentMetrics,
    pub gutter_width: Pixels,
    pub gutter_colors: GutterColors,
    pub palette: HighlightPalette,
    pub ansi_palette: AnsiPalette,
    pub rules: Arc<[CompiledHighlightRule]>,
    pub background: Hsla,
    pub foreground: Hsla,
    pub selection: Hsla,
    pub hover: Hsla,
    pub ring: Hsla,
    pub flash: Hsla,
    pub search_match: Hsla,
    pub current_match: Hsla,
    pub whitespace: Hsla,
    pub scroll_offset: Pixels,
    pub viewport_width: Pixels,
    pub show_tint: bool,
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
            flash: theme.accent,
            search_match: theme.warning.opacity(0.35),
            current_match: theme.warning.opacity(0.6),
            whitespace: theme.muted_foreground.opacity(0.4),
            scroll_offset: scroll.offset(),
            viewport_width: scroll.viewport_width(),
            show_tint: true,
            focused,
            metrics,
        }
    }

    #[must_use]
    pub fn prepare(&self, raw: &str) -> PreparedRow {
        let line = prepare_line(raw, &self.metrics.line_options);
        let style = resolve_row_style(&line.text, &self.rules, &self.palette);
        PreparedRow { line, style }
    }

    #[must_use]
    pub fn text_width(&self, line: &PreparedLine) -> Pixels {
        line.columns * self.metrics.char_advance + px(TEXT_PADDING)
    }
}

#[derive(Debug)]
pub struct PreparedRow {
    pub line: PreparedLine,
    pub style: RowStyle,
}

#[derive(Debug)]
pub struct RowSpec {
    pub id: ElementId,
    pub line_number: usize,
    pub line: PreparedLine,
    pub style: RowStyle,
    pub selected: bool,
    pub cursor: bool,
    pub flash: Option<f32>,
    pub search: Vec<Range<usize>>,
    pub current_search: Option<usize>,
    pub wrapped: Option<WrappedRows>,
}

/// The rows of a wrapped line, and which of them to draw.
#[derive(Debug)]
pub struct WrappedRows {
    pub starts: RowStarts,
    pub shown: Range<usize>,
}

#[derive(Debug)]
pub struct RowAccess {
    pub label: String,
    pub description: Option<String>,
    pub index: usize,
    pub selected: bool,
    pub cursor: bool,
}

pub fn list_option(
    row: Stateful<Div>,
    access: RowAccess,
    choose: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    row.role(Role::ListBoxOption)
        .aria_label(access.label)
        .when_some(
            access.description,
            StatefulInteractiveElement::aria_description,
        )
        .aria_selected(access.selected)
        .aria_position_in_set(access.index + 1)
        .when(
            access.cursor,
            StatefulInteractiveElement::aria_active_descendant,
        )
        // Assistive technology only offers to choose a row that says it can be
        // clicked.
        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
            choose(window, cx);
        })
}

fn token_colors(style: &RowStyle) -> Option<TokenColors> {
    let token_background = style.background.filter(|_| style.matched_only);
    (style.foreground.is_some() || token_background.is_some() || style.bold).then_some(TokenColors {
        color: style.foreground,
        background: token_background,
        bold: style.bold,
    })
}

fn level_stripe(color: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .h_full()
        .w(LEVEL_STRIPE_WIDTH)
        .bg(color)
}

fn text_layer(text: StyledText, left: Pixels, row: usize, row_height: Pixels) -> Div {
    div()
        .absolute()
        .top(row_height * row)
        .h(row_height)
        .left(left)
        .flex()
        .items_center()
        .whitespace_nowrap()
        .child(text)
}

fn text_layers(
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    wrapped: Option<&WrappedRows>,
    left: Pixels,
    row_height: Pixels,
) -> Vec<Div> {
    let Some(rows) = wrapped else {
        let text = StyledText::new(text).with_highlights(highlights);
        return vec![text_layer(text, left, 0, row_height)];
    };

    rows.shown
        .clone()
        .filter_map(|row| {
            let start = *rows.starts.get(row)?;
            let end = rows.starts.get(row + 1).copied().unwrap_or(text.len());
            let shown = StyledText::new(text.get(start..end)?.to_owned())
                .with_highlights(highlights_in(&highlights, &(start..end)));

            Some(text_layer(shown, left, row, row_height))
        })
        .collect()
}

/// Drawn over the row, as a border of its own would move the text.
fn cursor_ring(color: Hsla) -> Div {
    div().absolute().inset_0().border_1().border_color(color)
}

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

fn row_background(style: &RowStyle, flash: Option<f32>, selected: bool, cx_row: &RowContext) -> Hsla {
    let tint = style
        .background
        .filter(|_| cx_row.show_tint && !style.matched_only);

    let mut background = tint.map_or(cx_row.background, |tint| cx_row.background.blend(tint));
    if let Some(alpha) = flash {
        background = background.blend(cx_row.flash.opacity(alpha));
    }

    if selected {
        background = background.blend(cx_row.selection);
    }

    background
}

#[must_use]
pub fn render_row(spec: RowSpec, cx_row: &RowContext) -> Stateful<Div> {
    let RowSpec {
        id,
        line_number,
        line,
        style,
        selected,
        cursor,
        flash,
        search,
        current_search,
        wrapped,
    } = spec;

    let background = row_background(&style, flash, selected, cx_row);
    let row_text = style.foreground.filter(|_| !style.matched_only);
    let foreground = ensure_contrast(
        row_text.unwrap_or(cx_row.foreground),
        background,
        MIN_TEXT_CONTRAST,
    );

    let colors = RunColors {
        row_background: background,
        token: token_colors(&style),
        search_match: cx_row.search_match,
        current_match: cx_row.current_match,
        whitespace: cx_row.whitespace,
    };

    let highlights = build_highlights(
        &line,
        &style.tokens,
        &search,
        current_search,
        &cx_row.ansi_palette,
        &colors,
    );

    let text_width = cx_row.text_width(&line);
    let overflows = text_width - cx_row.scroll_offset > cx_row.viewport_width && cx_row.viewport_width > px(0.0);
    let clipped = wrapped.is_none() && overflows;
    let full_text = line.text.clone();
    let font_family = cx_row.metrics.font_family.clone();
    let font_size = cx_row.metrics.font_size;
    let hover = cx_row.hover;
    let row_height = cx_row.metrics.row_height;
    let height = row_height * wrapped.as_ref().map_or(1, |rows| rows.starts.len());
    let left = px(TEXT_PADDING) - cx_row.scroll_offset;
    let layers = text_layers(line.text, highlights, wrapped.as_ref(), left, row_height);

    h_flex()
        .id(id.clone())
        .group(ROW_GROUP)
        .w_full()
        .h(height)
        .font_family(cx_row.metrics.font_family.clone())
        .text_size(cx_row.metrics.font_size)
        .child(gutter_cell(
            line_number,
            cx_row.gutter_width,
            selected,
            &cx_row.gutter_colors,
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
                .text_color(foreground)
                .children(layers)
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
                })
                .when(cursor && cx_row.focused, |cell| {
                    cell.child(cursor_ring(cx_row.ring))
                }),
        )
}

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
        let (red, tint) = (gpui_kit::red(), gpui_kit::yellow().opacity(0.2));
        let row = RowStyle {
            foreground: Some(red),
            background: Some(tint),
            bold: true,
            ..RowStyle::default()
        };

        let token = token_colors(&row).unwrap();
        assert_eq!(
            (token.color, token.background, token.bold),
            (Some(red), None, true)
        );

        let matched = RowStyle {
            matched_only: true,
            ..row
        };

        let token = token_colors(&matched).unwrap();
        assert_eq!(token.background, Some(tint));
        let bold_only = RowStyle {
            bold: true,
            ..RowStyle::default()
        };

        assert!(token_colors(&bold_only).is_some_and(|token| token.bold));
        assert!(token_colors(&RowStyle::default()).is_none());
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
        scroll.grow_content_width(px(20.0));
        assert_eq!(scroll.offset(), px(150.0));
        assert!(scroll.scroll_by(px(-1000.0)));
        assert_eq!(scroll.offset(), px(224.0));
        scroll.grow_content_width(px(400.0));
        assert!(scroll.scroll_by(px(-1000.0)));
        assert_eq!(scroll.offset(), px(324.0));
    }
}
