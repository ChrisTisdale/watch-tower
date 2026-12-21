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
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, ClipboardItem, Window};
use std::path::Path;
use tracing::{debug, info, warn};
use watch_tower_config::error_field;
use watch_tower_localization::translate;
use watch_tower_tail::LineCopyError;

/// Puts the copied text on the clipboard, or tells the user why it can't.
/// This is the one place a failed copy is logged; `path` is the file the
/// rows were read from, if any were.
pub fn finish_copy(
    result: Result<String, LineCopyError>,
    lines: usize,
    path: Option<&Path>,
    window: &mut Window,
    cx: &mut App,
) {
    match result {
        Ok(text) if text.is_empty() => {}
        Ok(text) => {
            debug!(lines, bytes = text.len(), "Copying rows to the clipboard");
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        Err(LineCopyError::TooLarge { limit }) => {
            // Refused, and explained to the user.
            info!(lines, limit, "Selection too large to copy");
            window.push_notification(
                Notification::warning(translate!("copy-too-large", {
                    "megabytes" => limit / (1024 * 1024)
                }))
                .title(translate!("copy-too-large-title")),
                cx,
            );
        }
        Err(LineCopyError::Io { source: err }) => {
            warn!(
                lines,
                path = path.map(|path| tracing::field::display(path.display())),
                kind = %err.kind(),
                error = error_field(&err),
                "Couldn't read the rows to copy"
            );
            window.push_notification(
                Notification::error(translate!("copy-failed")).title(translate!("copy-failed-title")),
                cx,
            );
        }
    }
}
