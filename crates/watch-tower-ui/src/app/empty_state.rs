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

use crate::commands::actions::{ClearRecentFiles, OpenRecentFile, RemoveRecentFile};
use crate::commands::registry::SHORTCUTS;
use crate::controls::middle_ellipsis;
use crate::controls::{display_file_name, display_path};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::session_state::RecentFile;
use crate::style::EMPTY_STATE_WIDTH;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Action, App, FontWeight, Window, div, px, text};
use watch_tower_localization::translate;

const ICON_COLUMN_WIDTH: f32 = 20.0;

struct EmptyStateAction {
    id: &'static str,
    icon: IconName,
    label: String,
    action: Box<dyn Action>,
}

#[derive(Debug)]
pub struct EmptyStateView;

impl EmptyStateView {
    #[must_use]
    pub fn render(recent: &[RecentFile], window: &Window, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        let actions = SHORTCUTS.iter().filter_map(|def| {
            def.empty_state.as_ref().map(|slot| EmptyStateAction {
                id: slot.label_key,
                icon: slot.icon.clone(),
                label: translate!(slot.label_key),
                action: (def.action)(),
            })
        });

        v_flex()
            .id("empty-state")
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .bg(theme.background)
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::FileText)
                            .size(px(48.0))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text!(translate!("empty-title"))),
                    )
                    .child(
                        div()
                            .max_w(px(460.0))
                            .text_center()
                            .text_sm()
                            .text_color(muted)
                            .child(text!(translate!("empty-description"))),
                    ),
            )
            .child(
                v_flex()
                    .w(EMPTY_STATE_WIDTH)
                    .p_1()
                    .gap_1()
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .children(actions.map(|action| Self::action_row(action, muted, window))),
            )
            .when(!recent.is_empty(), |state| {
                state.child(Self::recent_list(recent, muted, cx))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(text!(translate!("empty-drop-hint"))),
            )
    }

    fn recent_list(recent: &[RecentFile], muted: gpui_kit::Hsla, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w(EMPTY_STATE_WIDTH)
            .min_h_0()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(text!(translate!("empty-recent"))),
            )
            .child(
                // Shows every recent file, scrolling when the window is too
                // short for them all.
                v_flex()
                    .min_h_0()
                    .p_1()
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .child(
                        div()
                            .id("empty-recent-list")
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(
                                // Leaves room for the scrollbar, which draws over the right edge.
                                v_flex().gap_1().pr_4().children(
                                    recent
                                        .iter()
                                        .enumerate()
                                        .map(|(ix, entry)| Self::recent_row(ix, recent.len(), entry, muted, cx)),
                                ),
                            ),
                    ),
            )
            .child(
                h_flex().mt_2().justify_center().child(
                    Button::new("clear-recent")
                        .accessibility_label(translate!("clear-recent-files"))
                        .label(translate!("clear-recent-files"))
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(ClearRecentFiles), cx);
                        }),
                ),
            )
    }

    fn recent_row(ix: usize, count: usize, entry: &RecentFile, muted: gpui_kit::Hsla, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let name = display_file_name(&entry.path);
        let folder = entry
            .path
            .parent()
            .map_or_else(String::new, |p| middle_ellipsis(&display_path(p), 36));

        let path = entry.path.clone();
        let warning = ensure_contrast(theme.warning, theme.background, MIN_TEXT_CONTRAST);
        let (icon, icon_color, detail, detail_color, label) = if entry.exists {
            (
                IconName::File,
                muted,
                folder,
                muted,
                format!("{name} — {}", display_path(&path)),
            )
        } else {
            (
                IconName::TriangleAlert,
                warning,
                translate!("empty-recent-missing"),
                warning,
                format!(
                    "{name} — {} — {}",
                    translate!("empty-recent-missing"),
                    display_path(&path)
                ),
            )
        };

        let open_path = path.clone();
        let row = Button::new(("empty-recent", ix))
            .accessibility_label(label)
            .ghost()
            .flex_1()
            .min_w_0()
            .justify_start()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .w(px(ICON_COLUMN_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .text_color(icon_color)
                            .child(Icon::new(icon).small()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(180.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(!entry.exists, |name| name.text_color(muted).line_through())
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_right()
                            .text_xs()
                            .text_color(detail_color)
                            .child(detail),
                    ),
            )
            .on_click(move |_, window, cx| {
                window.dispatch_action(
                    Box::new(OpenRecentFile {
                        path: open_path.clone(),
                    }),
                    cx,
                );
            });

        h_flex().w_full().items_center().gap_1().child(row).child(
            Button::new(("empty-recent-remove", ix))
                .ghost()
                .small()
                .icon(IconName::Close)
                .accessibility_label(translate!("empty-recent-remove", { "name" => name }))
                .on_click(move |event, window, cx| {
                    // Every row below moves up into this one's place. The last
                    // has none, so the focus goes to what stays.
                    if event.is_keyboard() && count == 1 {
                        window.focus_prev(cx);
                        window.focus_prev(cx);
                    } else if event.is_keyboard() && ix + 1 == count {
                        window.focus_next(cx);
                    }

                    window.dispatch_action(Box::new(RemoveRecentFile { path: path.clone() }), cx);
                }),
        )
    }

    fn action_row(action: EmptyStateAction, muted: gpui_kit::Hsla, window: &Window) -> impl IntoElement {
        let shortcut = Kbd::binding_for_action(action.action.as_ref(), None, window);
        Button::new(action.id)
            .accessibility_label(action.label.clone())
            .ghost()
            .w_full()
            .justify_start()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .w(px(ICON_COLUMN_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .text_color(muted)
                            .child(Icon::new(action.icon).small()),
                    )
                    .child(div().flex_1().min_w_0().text_left().child(action.label))
                    .child(div().flex_shrink_0().children(shortcut)),
            )
            .on_click(move |_, window, cx| {
                window.dispatch_action(action.action.boxed_clone(), cx);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::actions::{About, OpenFile, OpenSettings};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};
    use std::path::{Path, PathBuf};

    #[derive(Debug, Default, PartialEq, Eq)]
    enum Asked {
        #[default]
        Nothing,
        Open(PathBuf),
        Remove(PathBuf),
        ClearAll,
        /// A command, by its action's name.
        Command(&'static str),
    }

    struct Host {
        recent: Vec<RecentFile>,
        asked: Asked,
        focus: gpui_kit::FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .on_action(cx.listener(|host, action: &OpenRecentFile, _, _| {
                    host.asked = Asked::Open(action.path.clone());
                }))
                .on_action(cx.listener(|host, action: &RemoveRecentFile, _, _| {
                    host.asked = Asked::Remove(action.path.clone());
                }))
                .on_action(cx.listener(|host, _: &ClearRecentFiles, _, _| host.asked = Asked::ClearAll))
                .on_action(cx.listener(|host, action: &OpenFile, _, _| {
                    host.asked = Asked::Command(action.name());
                }))
                .on_action(cx.listener(|host, action: &OpenSettings, _, _| {
                    host.asked = Asked::Command(action.name());
                }))
                .on_action(cx.listener(|host, action: &About, _, _| {
                    host.asked = Asked::Command(action.name());
                }))
                .child(EmptyStateView::render(&self.recent, window, cx))
        }
    }

    /// Opens the empty state listing `recent`. Settings save under `dir`.
    fn open<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        recent: Vec<RecentFile>,
    ) -> (Entity<Host>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(dir));
        });

        let (host, cx) = cx.add_window_view(|_, cx| Host {
            recent,
            asked: Asked::Nothing,
            focus: cx.focus_handle(),
        });

        cx.simulate_accessibility_activation();
        host.update_in(cx, |host, window, cx| host.focus.focus(window, cx));
        (host, cx)
    }

    fn recent_files() -> Vec<RecentFile> {
        vec![
            RecentFile {
                path: PathBuf::from("/var/log/app.log"),
                exists: true,
            },
            RecentFile {
                path: PathBuf::from("/var/log/gone.log"),
                exists: false,
            },
        ]
    }

    fn click(host: &Entity<Host>, cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> Asked {
        let id = id.into();
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
        host.update(cx, |host, _| std::mem::take(&mut host.asked))
    }

    #[gpui_kit::test]
    fn each_command_button_runs_its_command(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (host, cx) = open(cx, tmp.path(), Vec::new());
        for (id, action) in [
            ("empty-open-file", OpenFile.name()),
            ("empty-settings", OpenSettings.name()),
            ("empty-about", About.name()),
        ] {
            assert_eq!(click(&host, cx, id), Asked::Command(action), "{id}");
        }
    }

    #[gpui_kit::test]
    fn recent_rows_open_remove_and_clear_their_files(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (host, cx) = open(cx, tmp.path(), recent_files());
        assert_eq!(
            click(&host, cx, ("empty-recent", 0_usize)),
            Asked::Open(PathBuf::from("/var/log/app.log"))
        );
        assert_eq!(
            click(&host, cx, ("empty-recent", 1_usize)),
            Asked::Open(PathBuf::from("/var/log/gone.log")),
            "a missing file is still offered, to say it's gone"
        );
        assert_eq!(
            click(&host, cx, ("empty-recent-remove", 1_usize)),
            Asked::Remove(PathBuf::from("/var/log/gone.log"))
        );
        assert_eq!(click(&host, cx, "clear-recent"), Asked::ClearAll);
    }

    #[gpui_kit::test]
    fn a_missing_recent_file_says_so_to_a_screen_reader(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_host, cx) = open(cx, tmp.path(), recent_files());
        let labels = cx.update(|window, cx| {
            window.render_frame(cx);
            [0_usize, 1].map(|ix| {
                window
                    .find(("empty-recent", ix))
                    .label()
                    .unwrap_or_default()
                    .to_owned()
            })
        });

        let missing = translate!("empty-recent-missing");
        assert!(!labels[0].contains(&missing), "{labels:?}");
        assert!(labels[1].contains(&missing), "{labels:?}");
        assert!(
            labels.iter().all(|label| label.contains(".log")),
            "{labels:?}"
        );
    }

    #[gpui_kit::test]
    fn without_recent_files_there_is_no_list(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_host, cx) = open(cx, tmp.path(), Vec::new());
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("clear-recent").is_none());
            assert!(window.try_find(("empty-recent", 0_usize)).is_none());
        });
    }

    #[gpui_kit::test]
    fn every_empty_state_control_has_an_accessible_name(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_host, cx) = open(cx, tmp.path(), recent_files());
        let checked = cx.update(crate::test_support::assert_controls_are_named);
        assert!(checked >= 5, "checked {checked} controls");
    }
}
