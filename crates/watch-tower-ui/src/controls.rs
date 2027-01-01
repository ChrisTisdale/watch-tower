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
use crate::style::TOOLBAR_CONTROL_HEIGHT;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Global, Hsla, SharedString, Window};
use watch_tower_text::escape_controls;

const MIN_OUTLINE_CONTRAST: f32 = 3.0;

#[must_use]
pub fn toggle_button(button: Button, on: bool, cx: &App) -> Button {
    highlighted_button(button, on, cx).toggled(on)
}

#[must_use]
pub fn highlighted_button(button: Button, on: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let primary = theme.primary;
    let fill = primary.opacity(0.15);
    button
        .small()
        .ghost()
        .h(TOOLBAR_CONTROL_HEIGHT)
        .rounded_md()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        // Without this the hover style hides the fill below for as long as the
        // pointer stays on the button, as it does after the click.
        .selected(on)
        .when(on, |button| {
            button
                .bg(fill)
                .text_color(ensure_contrast(
                    primary,
                    theme.tab_bar.blend(fill),
                    MIN_TEXT_CONTRAST,
                ))
                .border_color(primary.opacity(0.4))
        })
}

#[must_use]
pub fn toolbar_button(button: Button) -> Button {
    button
        .small()
        .ghost()
        .h(TOOLBAR_CONTROL_HEIGHT)
        .rounded_md()
}

#[derive(Default)]
struct KeyboardNavigation {
    active: bool,
}

impl Global for KeyboardNavigation {}

/// Lets [`focus_outline`] tell moving around with the keyboard from other keys.
pub fn watch_keyboard_navigation(cx: &mut App) {
    cx.set_global(KeyboardNavigation::default());
    cx.intercept_keystrokes(|event, window, cx| {
        let active = matches!(
            event.keystroke.key.as_str(),
            "tab" | "up" | "down" | "left" | "right" | "pageup" | "pagedown" | "home" | "end"
        );

        if cx.global::<KeyboardNavigation>().active != active {
            cx.set_global(KeyboardNavigation { active });
            window.refresh();
        }
    })
    .detach();
}

/// Marks the pane the keyboard controls, while the keyboard is used to move
/// around. Shortcuts, even ones that do nothing, don't show it.
#[must_use]
pub fn focus_outline(focused: bool, window: &Window, cx: &App) -> Option<gpui_kit::Div> {
    let navigating = cx
        .try_global::<KeyboardNavigation>()
        .is_some_and(|navigation| navigation.active);

    (focused && navigating && window.last_input_was_keyboard()).then(|| {
        gpui_kit::div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .border_2()
            .border_color(ensure_contrast(
                cx.theme().ring,
                cx.theme().background,
                MIN_OUTLINE_CONTRAST,
            ))
    })
}

pub fn announcement(id: impl Into<ElementId>, text: impl Into<SharedString>) -> LiveRegion {
    LiveRegion::new(id, text)
        .absolute()
        .size_0()
        .overflow_hidden()
}

#[must_use]
pub fn readable(color: Hsla, cx: &App) -> Hsla {
    ensure_contrast(color, cx.theme().background, MIN_TEXT_CONTRAST)
}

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

    #[gpui_kit::test]
    fn a_pane_is_outlined_only_while_moving_with_the_keyboard(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Modifiers, point, px};

        cx.update(|cx| {
            gpui_kit::init(cx);
            watch_keyboard_navigation(cx);
        });

        let cx = cx.add_empty_window();
        let outlined = |focused, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| focus_outline(focused, window, cx).is_some())
        };

        for key in ["secondary-g", "secondary-j", "x", "enter", "escape"] {
            cx.simulate_keystrokes("down");
            assert!(outlined(true, cx));
            assert!(!outlined(false, cx));

            cx.simulate_keystrokes(key);
            assert!(!outlined(true, cx), "{key}");
        }

        cx.simulate_keystrokes("tab");
        assert!(outlined(true, cx));

        cx.simulate_click(point(px(5.0), px(5.0)), Modifiers::default());
        assert!(!outlined(true, cx));
    }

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
