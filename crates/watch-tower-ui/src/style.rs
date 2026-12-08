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

//! Shared sizes for the UI, so views that should line up use the same values.

use crate::state::AppState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Bounds, DisplayId, Pixels, Point, SharedString, Size, Window, font, point, px, size};
use watch_tower_config::LogViewConfig;
use watch_tower_text::LineOptions;

/// Height of one row in the log at the default font size and density.
#[cfg(test)]
const ROW_HEIGHT: Pixels = px(22.0);
/// Height of the session toolbar above the log.
pub const TOOLBAR_HEIGHT: Pixels = px(32.0);
/// Height of the controls in the session toolbar.
pub const TOOLBAR_CONTROL_HEIGHT: Pixels = px(24.0);
/// Window width below which the session toolbar drops its labels.
pub const NARROW_WINDOW_WIDTH: Pixels = px(900.0);
/// Below this window width the status bar keeps only its left-hand facts.
pub const VERY_NARROW_WINDOW_WIDTH: Pixels = px(640.0);
/// Width of dropdowns and other value controls in settings.
pub const CONTROL_WIDTH: Pixels = px(280.0);
/// Height of the status bar at the bottom of the window.
pub const STATUS_BAR_HEIGHT: Pixels = px(26.0);
/// Width of the empty state's lists.
pub const EMPTY_STATE_WIDTH: Pixels = px(420.0);
/// Width of the notification shown when the settings file couldn't be read.
pub const CONFIG_NOTIFICATION_WIDTH: Pixels = px(360.0);
/// Height of the tab strip, which doubles as the window's title bar.
pub const TAB_BAR_HEIGHT: Pixels = px(36.0);
/// The smallest size the window can be made.
pub const WINDOW_MIN_SIZE: Size<Pixels> = size(px(640.0), px(400.0));

/// The size of a new window when there are no saved bounds.
pub const DEFAULT_WINDOW_SIZE: Size<Pixels> = size(px(1200.0), px(800.0));

/// Where the window opens when there are no saved bounds: `DEFAULT_WINDOW_SIZE`
/// in the middle of `display`, or of the main display.
#[must_use]
pub fn default_window_bounds(display: Option<DisplayId>, cx: &App) -> Bounds<Pixels> {
    Bounds::centered(display, DEFAULT_WINDOW_SIZE, cx)
}
/// Where the macOS window buttons sit, from the window's top-left corner.
/// `TRAFFIC_LIGHT_INSET` must leave room for them, so change the two together.
pub const TRAFFIC_LIGHT_POSITION: Point<Pixels> = point(px(12.0), px(11.0));
/// Room left at the start of the tab strip for the macOS window buttons.
pub const TRAFFIC_LIGHT_INSET: Pixels = px(78.0);
/// Smallest and largest width of a tab.
pub const TAB_MIN_WIDTH: Pixels = px(96.0);
pub const TAB_MAX_WIDTH: Pixels = px(220.0);
/// Width of the level stripe at the left edge of a highlighted row.
pub const LEVEL_STRIPE_WIDTH: Pixels = px(3.0);

/// Font, sizes and line handling for file content, from the log view settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentMetrics {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub row_height: Pixels,
    /// Advance of one monospace column.
    pub char_advance: Pixels,
    /// Line numbers are one pixel smaller than content, so content dominates.
    pub gutter_font_size: Pixels,
    /// Advance of one digit in the gutter.
    pub digit_advance: Pixels,
    pub line_options: LineOptions,
}

/// How many whole rows of `row_height` fit in `extent`: zero for a negative
/// extent, and saturating at `usize::MAX`.
#[must_use]
pub fn whole_rows(extent: Pixels, row_height: Pixels) -> usize {
    usize::from(px((extent / row_height).floor()))
}

/// The font families installed on this system, read once.
pub fn installed_font_families(cx: &App) -> &'static [String] {
    static INSTALLED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    INSTALLED.get_or_init(|| cx.text_system().all_font_names())
}

/// The installed family a configured font name refers to, ignoring case and
/// surrounding spaces, or `None` when it is empty or not installed.
#[must_use]
pub fn match_installed_font<'a>(configured: &str, installed: &'a [String]) -> Option<&'a str> {
    let wanted = configured.trim();
    if wanted.is_empty() {
        return None;
    }
    installed
        .iter()
        .find(|name| name.eq_ignore_ascii_case(wanted))
        .map(String::as_str)
}

/// The family log text is drawn in: the configured one when it is installed,
/// otherwise the theme's monospace font.
#[must_use]
fn content_font_family(configured: Option<&str>, cx: &App) -> SharedString {
    configured
        .and_then(|name| match_installed_font(name, installed_font_families(cx)))
        .map_or_else(
            || cx.theme().mono_font_family.clone(),
            |name| SharedString::from(name.to_string()),
        )
}

/// Row height for a font size and density, rounded to whole pixels.
#[must_use]
fn row_height_for(log_view: &LogViewConfig) -> Pixels {
    let size = f32::from(log_view.clamped_font_size());
    px((size * log_view.row_density.line_height_factor()).round())
}

impl ContentMetrics {
    /// The metrics for the current settings, measuring the font's advance.
    #[must_use]
    pub fn current(window: &Window, cx: &App) -> Self {
        let log_view = AppState::log_view(cx);
        let font_family = content_font_family(log_view.font_family.as_deref(), cx);
        let font_size = px(f32::from(log_view.clamped_font_size()));
        let gutter_font_size = font_size - px(1.0);
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font(font_family.clone()));
        let advance = |size: Pixels, ch: char| {
            text_system
                .advance(font_id, size, ch)
                .map_or(size * 0.6, |advance| advance.width)
        };
        Self {
            char_advance: advance(font_size, 'm'),
            digit_advance: advance(gutter_font_size, '0'),
            row_height: row_height_for(log_view),
            font_family,
            font_size,
            gutter_font_size,
            line_options: LineOptions {
                ansi: log_view.ansi,
                tab_width: log_view.tab_stop(),
                show_whitespace: log_view.show_whitespace,
                escape_controls: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use watch_tower_config::RowDensity;

    #[test]
    fn matches_installed_fonts_and_rejects_unknown_ones() {
        let installed = vec!["Menlo".to_string(), "JetBrains Mono".to_string()];
        assert_eq!(match_installed_font("Menlo", &installed), Some("Menlo"));
        assert_eq!(
            match_installed_font("  jetbrains mono ", &installed),
            Some("JetBrains Mono")
        );
        assert_eq!(match_installed_font("Not A Font", &installed), None);
        assert_eq!(match_installed_font("Men", &installed), None);
        assert_eq!(match_installed_font("   ", &installed), None);
    }

    #[test]
    fn row_height_follows_font_size_and_density() {
        let mut log_view = LogViewConfig::default();
        assert_eq!(row_height_for(&log_view), ROW_HEIGHT);
        log_view.row_density = RowDensity::Compact;
        assert_eq!(row_height_for(&log_view), px(18.0));
        log_view.font_size = 20;
        log_view.row_density = RowDensity::Relaxed;
        assert_eq!(row_height_for(&log_view), px(40.0));
    }

    #[test]
    fn whole_rows_rounds_down_and_ignores_negative_extents() {
        assert_eq!(whole_rows(px(100.0), px(22.0)), 4);
        assert_eq!(whole_rows(px(88.0), px(22.0)), 4);
        assert_eq!(whole_rows(px(-10.0), px(22.0)), 0);
    }
}
