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

use crate::app::encoding_menu::encoding_button;
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::pane::mode_text;
use crate::session::file_session_panel::FileSessionPanel;
use crate::style::{STATUS_BAR_HEIGHT, VERY_NARROW_WINDOW_WIDTH};
use crate::theme::desktop::bar_background;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, FocusHandle, Window, div, px, text};
use std::time::{Duration, SystemTime};
use watch_tower_localization::translate;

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

#[must_use]
pub fn updated_label(modified: Option<SystemTime>) -> Option<String> {
    let modified = modified?;
    Some(age_label(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default(),
    ))
}

fn separator(cx: &App) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(12.0))
        .flex_shrink_0()
        .bg(cx.theme().border)
        .into_any_element()
}

fn item(id: ElementId, text: String) -> AnyElement {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(text!(id = id, text))
        .into_any_element()
}

/// What the status bar says: the facts on its left, and those on its right
/// that a very narrow window leaves out.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StatusItems {
    pub left: Vec<String>,
    pub right: Vec<String>,
}

#[must_use]
pub fn status_items(session: Option<&FileSessionPanel>, cx: &App) -> StatusItems {
    let mut items = StatusItems::default();
    let Some(panel) = session else {
        items
            .left
            .push(translate!("status-version", { "version" => env!("CARGO_PKG_VERSION") }));

        return items;
    };

    let facts = panel.file_facts(cx);
    let (indexing, unresponsive) = (panel.is_indexing(cx), panel.is_unresponsive(cx));
    if unresponsive {
        items.left.push(translate!("status-not-responding"));
    } else if indexing {
        items.left.push(facts.size.map_or_else(
            || translate!("status-indexing"),
            |size| translate!("status-indexing-size", { "size" => size_label(size) }),
        ));
    }

    if !indexing {
        items
            .left
            .push(translate!("status-lines", { "count" => panel.line_count(cx) }));
    }

    if let Some(size) = facts.size {
        items.left.push(size_label(size));
    }

    if let Some(options) = panel.search_mode(cx) {
        items
            .right
            .push(translate!("status-search", { "mode" => mode_text(options) }));
    }

    if let Some(updated) = updated_label(facts.modified) {
        items.right.push(updated);
    }

    items
}

fn separated(side: &'static str, texts: Vec<String>, cx: &App) -> Vec<AnyElement> {
    let mut elements = Vec::with_capacity(texts.len() * 2);
    for (ix, text) in texts.into_iter().enumerate() {
        if !elements.is_empty() {
            elements.push(separator(cx));
        }

        elements.push(item((side, ix).into(), text));
    }

    elements
}

pub fn render_status_bar(
    session: Option<&FileSessionPanel>,
    encoding_focus: &FocusHandle,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let background = bar_background(cx);
    let muted = ensure_contrast(theme.muted_foreground, background, MIN_TEXT_CONTRAST);
    let narrow = window.viewport_size().width < VERY_NARROW_WINDOW_WIDTH;
    let items = status_items(session, cx);
    let left = separated("status-left", items.left, cx);
    let right = separated("status-right", items.right, cx);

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
        .bg(background)
        .text_xs()
        .text_color(muted)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .items_center()
                .children(left)
                .when_some(session, |bar, session| {
                    bar.child(separator(cx)).child(encoding_button(
                        session.buffer(),
                        encoding_focus.clone(),
                        muted,
                        cx,
                    ))
                }),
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

    mod window {
        use super::super::*;
        use crate::style::SEARCH_PANE_HEIGHT;
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        use gpui_kit::{Entity, Modifiers, Role, TestAppContext, VisualTestContext};
        use std::path::Path;
        use watch_tower_config::{MatchOptions, Toggle};

        fn open_panel<'a>(
            cx: &'a mut TestAppContext,
            dir: &Path,
            path: &Path,
        ) -> (Entity<FileSessionPanel>, &'a mut VisualTestContext) {
            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_global(crate::test_support::app_state(dir));
            });

            let path = path.to_path_buf();
            let (panel, cx) =
                cx.add_window_view(|window, cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));

            cx.simulate_accessibility_activation();
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            (panel, cx)
        }

        fn items(panel: &Entity<FileSessionPanel>, cx: &VisualTestContext) -> StatusItems {
            panel.read_with(cx, |panel, cx| status_items(Some(panel), cx))
        }

        /// Writes `contents` to a log last changed five minutes ago.
        fn write_log(path: &Path, contents: &str) {
            std::fs::write(path, contents).expect("write the log");
            let modified = SystemTime::now() - Duration::from_mins(5);
            std::fs::File::options()
                .write(true)
                .open(path)
                .and_then(|file| file.set_modified(modified))
                .expect("date the log");
        }

        #[gpui_kit::test]
        fn without_a_file_the_status_bar_shows_the_version(cx: &TestAppContext) {
            cx.update(gpui_kit::init);
            let items = cx.update(|cx| status_items(None, cx));
            assert_eq!(
                items,
                StatusItems {
                    left: vec![format!("v{}", env!("CARGO_PKG_VERSION"))],
                    right: Vec::new(),
                }
            );
        }

        #[gpui_kit::test]
        fn a_file_shows_its_lines_size_and_age(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let path = tmp.path().join("app.log");
            write_log(&path, "one\ntwo\nthree\n");
            let (panel, cx) = open_panel(cx, tmp.path(), &path);
            assert_eq!(
                items(&panel, cx),
                StatusItems {
                    left: vec!["3 lines".to_owned(), "14 B".to_owned()],
                    right: vec!["updated 5 min ago".to_owned()],
                }
            );
        }

        #[gpui_kit::test]
        fn a_search_shows_its_mode(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let path = tmp.path().join("app.log");
            write_log(&path, "one\ntwo\n");
            let (panel, cx) = open_panel(cx, tmp.path(), &path);
            assert_eq!(items(&panel, cx).right.len(), 1, "no search yet");

            let field = cx.update(|window, cx| {
                window.render_frame(cx);
                window.find_all_by_role(Role::TextInput)[0].bounds()
            });

            cx.simulate_click(field.center(), Modifiers::default());
            cx.update(|window, cx| window.input("tw", cx));
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            let literal = mode_text(&MatchOptions::default());
            assert_eq!(
                items(&panel, cx).right,
                [
                    translate!("status-search", { "mode" => literal }),
                    "updated 5 min ago".to_owned()
                ]
            );

            cx.update(|window, cx| window.click("toggle-regex", cx));
            cx.run_until_parked();
            let regex = mode_text(&MatchOptions {
                is_regex: Toggle::On,
                case_sensitive: Toggle::Off,
            });

            assert_eq!(
                items(&panel, cx).right[0],
                translate!("status-search", { "mode" => regex })
            );
        }
    }
}
