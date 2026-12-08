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

//! Putting copied lines on the clipboard, or saying why they weren't.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, ClipboardItem, Window};
use tracing::{error, info, warn};
use watch_tower_localization::translate;
use watch_tower_tail::LineCopyError;

/// Writes `text` to the clipboard, or shows a notification if reading the
/// lines failed or there were too many to copy.
pub fn finish_copy(result: Result<String, LineCopyError>, lines: usize, window: &mut Window, cx: &mut App) {
    match result {
        Ok(text) if text.is_empty() => {}
        Ok(text) => {
            info!(lines, bytes = text.len(), "Copying rows to the clipboard");
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        Err(LineCopyError::TooLarge { limit }) => {
            warn!(lines, limit, "Selection too large to copy");
            window.push_notification(
                Notification::warning(translate!("copy-too-large", {
                    "megabytes" => limit / (1024 * 1024)
                }))
                .title(translate!("copy-too-large-title")),
                cx,
            );
        }
        Err(LineCopyError::Io { source: err }) => {
            error!(lines, error = %err, "Reading rows to copy failed");
            window.push_notification(
                Notification::error(translate!("copy-failed")).title(translate!("copy-failed-title")),
                cx,
            );
        }
    }
}
