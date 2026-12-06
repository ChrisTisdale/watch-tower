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

use gpui_kit::{App, Bounds, DisplayId, Pixels, Point, Size, point, px, size};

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
