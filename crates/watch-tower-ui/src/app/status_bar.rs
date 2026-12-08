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

//! The status bar at the bottom of the window: facts about the active file.

use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::session::file_session_panel::FileSessionPanel;
use crate::style::{STATUS_BAR_HEIGHT, VERY_NARROW_WINDOW_WIDTH};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{AnyElement, App, IntoElement, ParentElement as _, Styled as _, Window, div, prelude::*, px};
use std::time::{Duration, SystemTime};
use watch_tower_localization::translate;

/// A file size in the largest unit that keeps it at least 1.
#[must_use]
pub fn size_label(bytes: u64) -> String {
    const KB: u64 = 1024;
    if bytes < KB {
        translate!("status-size-bytes", { "size" => bytes })
    } else if bytes < KB * KB {
        translate!("status-size-kb", { "size" => bytes.div_ceil(KB) })
    } else if bytes < KB * KB * KB {
        translate!("status-size-mb", { "size" => (bytes + KB * KB / 2) / (KB * KB) })
    } else {
        translate!("status-size-gb", { "size" => (bytes + KB * KB * KB / 2) / (KB * KB * KB) })
    }
}

/// How long ago the file changed, in words.
#[must_use]
pub fn age_label(age: Duration) -> String {
    let seconds = age.as_secs();
    if seconds < 2 {
        translate!("status-updated-now")
    } else if seconds < 60 {
        translate!("status-updated-seconds", { "count" => seconds })
    } else if seconds < 3600 {
        translate!("status-updated-minutes", { "count" => seconds / 60 })
    } else if seconds < 86_400 {
        translate!("status-updated-hours", { "count" => seconds / 3600 })
    } else {
        translate!("status-updated-days", { "count" => seconds / 86_400 })
    }
}

/// The "updated … ago" text for a modification time, if it is known.
#[must_use]
pub fn updated_label(modified: Option<SystemTime>) -> Option<String> {
    let modified = modified?;
    Some(age_label(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default(),
    ))
}

/// A 1 × 12 px rule between status items.
fn separator(cx: &App) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(12.0))
        .flex_shrink_0()
        .bg(cx.theme().border)
        .into_any_element()
}

fn item(text: String) -> AnyElement {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(text)
        .into_any_element()
}

/// The status bar for `session`: its line count (or "Indexing…" while the
/// file is first read), its size and when it last changed. With no file
/// open it shows the version.
pub fn render_status_bar(session: Option<&FileSessionPanel>, window: &Window, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
    let narrow = window.viewport_size().width < VERY_NARROW_WINDOW_WIDTH;
    let mut left: Vec<AnyElement> = Vec::new();
    let mut right: Vec<AnyElement> = Vec::new();

    match session {
        None => left.push(item(
            translate!("status-version", { "version" => env!("CARGO_PKG_VERSION") }),
        )),
        Some(panel) => {
            let (size, modified) = panel.file_facts(cx);
            if panel.is_indexing(cx) {
                let text = size.map_or_else(
                    || translate!("status-indexing"),
                    |size| translate!("status-indexing-size", { "size" => size_label(size) }),
                );
                left.push(item(text));
            } else {
                left.push(item(
                    translate!("status-lines", { "count" => panel.line_count(cx) }),
                ));
            }
            if let Some(size) = size {
                left.push(separator(cx));
                left.push(item(size_label(size)));
            }
            if let Some(updated) = updated_label(modified) {
                right.push(item(updated));
            }
        }
    }

    h_flex()
        .w_full()
        .h(STATUS_BAR_HEIGHT)
        .flex_shrink_0()
        .px_4()
        .gap_3()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(muted)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .items_center()
                .children(left),
        )
        .when(!narrow && !right.is_empty(), |bar| {
            bar.child(
                h_flex()
                    .flex_shrink_0()
                    .gap_3()
                    .items_center()
                    .children(right),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case(820, "820 B")]
    #[case(396 * 1024, "396 KB")]
    #[case(3 * 1024 * 1024 + 10, "3 MB")]
    #[case(5 * 1024 * 1024 * 1024, "5 GB")]
    fn sizes_use_the_largest_whole_unit(#[case] bytes: u64, #[case] expected: &str) {
        assert_eq!(size_label(bytes), expected);
    }

    #[rstest]
    #[case(Duration::from_millis(400), "updated just now")]
    #[case(Duration::from_secs(5), "updated 5 s ago")]
    #[case(Duration::from_secs(150), "updated 2 min ago")]
    #[case(Duration::from_secs(7200), "updated 2 h ago")]
    #[case(Duration::from_hours(24), "updated 1 day ago")]
    #[case(Duration::from_hours(72), "updated 3 days ago")]
    fn ages_read_naturally(#[case] age: Duration, #[case] expected: &str) {
        assert_eq!(age_label(age), expected);
    }

    #[test]
    fn an_unknown_modification_time_has_no_age() {
        assert_eq!(updated_label(None), None);
    }
}
