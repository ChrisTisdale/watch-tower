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

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::{App, ParentElement as _, Styled as _, Window, div, px};
use tracing::info;
use watch_tower_localization::translate;

const DIALOG_WIDTH: f32 = 640.0;
const MAX_TEXT_HEIGHT: f32 = 560.0;
const WINDOW_HEIGHT_SHARE: f32 = 0.65;
/// The license of Watch Tower, then those of the font and crates compiled into
/// it, whose notices have to come with every copy.
const LICENSES: &str = concat!(
    include_str!("../../../../LICENSE.md"),
    "\n\n---\n\n",
    include_str!("../../../../resources/fonts/roboto-mono/LICENSES.md"),
    "\n\n---\n\n",
    include_str!("../../../../resources/third-party-licenses.md"),
);

pub fn open(window: &mut Window, cx: &mut App) {
    info!("Opening the license dialog");
    window.open_dialog(cx, |dialog, window, _| {
        let text_height = (window.viewport_size().height * WINDOW_HEIGHT_SHARE).min(px(MAX_TEXT_HEIGHT));
        dialog
            .w(px(DIALOG_WIDTH))
            .centered()
            .title(translate!("license-title"))
            .child(
                // A scrollable text view only lays out what is visible, but
                // needs a fixed height.
                div()
                    .w_full()
                    .h(text_height)
                    .text_sm()
                    .child(TextView::markdown("license-text", LICENSES).scrollable(true)),
            )
    });
}
