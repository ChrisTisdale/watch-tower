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

//! How names and paths are shown in the interface, and small control styles
//! shared by the toolbars.

use crate::style::TOOLBAR_CONTROL_HEIGHT;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{App, Styled as _, prelude::*};
use watch_tower_text::escape_controls;

/// A toolbar toggle: ghost when off, and a subtle primary tint with a
/// primary border and text when on, never a solid fill.
#[must_use]
pub fn toggle_button(button: Button, on: bool, cx: &App) -> Button {
    let primary = cx.theme().primary;
    button
        .small()
        .ghost()
        .h(TOOLBAR_CONTROL_HEIGHT)
        .rounded_md()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .toggled(on)
        .when(on, |button| {
            button
                .bg(primary.opacity(0.15))
                .text_color(primary)
                .border_color(primary.opacity(0.4))
        })
}

/// A plain toolbar button at the shared control height.
#[must_use]
pub fn toolbar_button(button: Button) -> Button {
    button
        .small()
        .ghost()
        .h(TOOLBAR_CONTROL_HEIGHT)
        .rounded_md()
}

/// A 1 px ring-coloured outline over a focused list, so it's clear what the
/// keyboard drives. It draws over the content and takes no mouse events.
#[must_use]
pub fn focus_outline(focused: bool, cx: &App) -> Option<gpui_kit::Div> {
    focused.then(|| {
        gpui_kit::div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .border_1()
            .border_color(cx.theme().ring.opacity(0.7))
    })
}

/// Shortens `text` to at most `max_chars` characters by replacing its middle
/// with an ellipsis, so both the start and the end (often a number or an
/// extension) stay readable.
#[must_use]
pub fn middle_ellipsis(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars || max_chars < 3 {
        return text.to_string();
    }
    let keep = max_chars - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// `path` as shown in the interface. Control and bidirectional formatting
/// characters are escaped, so a crafted name can't hide or reorder text.
#[must_use]
pub fn display_path(path: &std::path::Path) -> String {
    escape_controls(&path.to_string_lossy()).into_owned()
}

/// The file name of `path` as shown in the interface (the whole path if it
/// has none), escaped like [`display_path`].
#[must_use]
pub fn display_file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || display_path(path),
        |name| escape_controls(&name.to_string_lossy()).into_owned(),
    )
}

/// A short form of `path` for the toolbar: the file and its two parent
/// folders, with `…/` in front when folders were left out. Escaped like
/// [`display_path`].
#[must_use]
pub fn short_path(path: &std::path::Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .map(|c| escape_controls(&c.as_os_str().to_string_lossy()).into_owned())
        .collect();
    if parts.len() <= 3 {
        return display_path(path);
    }
    format!("…/{}", parts[parts.len() - 3..].join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn middle_ellipsis_keeps_both_ends() {
        assert_eq!(middle_ellipsis("short.log", 20), "short.log");
        assert_eq!(
            middle_ellipsis("application-server-2026-12-04.log", 15),
            "applica…-04.log"
        );
        assert_eq!(
            middle_ellipsis("application-server-2026-12-04.log", 15)
                .chars()
                .count(),
            15
        );
    }

    #[test]
    fn names_and_paths_escape_bidi_and_control_characters() {
        let path = Path::new("/var/log/inv\u{202e}gol.exe\n.log");
        assert_eq!(display_file_name(path), "inv\\u{202E}gol.exe\\u{000A}.log");
        assert_eq!(
            display_path(path),
            "/var/log/inv\\u{202E}gol.exe\\u{000A}.log"
        );
        assert_eq!(
            display_file_name(Path::new("/var/log/plain.log")),
            "plain.log"
        );
        assert_eq!(display_file_name(Path::new("/")), "/");
        assert_eq!(
            short_path(Path::new("/a/b/c\u{2066}/d.log")),
            "…/b/c\\u{2066}/d.log"
        );
    }

    #[test]
    fn short_path_keeps_two_parent_folders() {
        assert_eq!(
            short_path(Path::new("/private/tmp/scratchpad/logs/app-server.log")),
            "…/scratchpad/logs/app-server.log"
        );
        assert_eq!(
            short_path(Path::new("/var/log/system.log")),
            "/var/log/system.log"
        );
    }
}
