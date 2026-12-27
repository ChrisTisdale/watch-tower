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

use super::SettingsView;
use super::widgets::{PageBuilder, PageGroup, SettingDef, choice_row, setting_row, switch_row};
use crate::session_state::SessionStore;
use crate::state::{AppState, Changed};
use crate::style::CONTROL_WIDTH;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingItem, SettingPage};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Window, div};
use tracing::debug;
use watch_tower_config::{Config, ConfirmClose, MissingRecentFiles, OpenFilesIn, SessionRestore};
use watch_tower_localization::translate;

const SESSION_RESTORE: SettingDef = SettingDef::titled("settings-session-restore");
const RESTORE_SEARCH: SettingDef = SettingDef::new(
    "settings-restore-search",
    "settings-restore-search-description",
);

const REMEMBER_RECENT: SettingDef = SettingDef::new(
    "settings-remember-recent",
    "settings-remember-recent-description",
);

const RECENT_LIMIT: SettingDef = SettingDef::titled("settings-recent-limit");
const MISSING_RECENT: SettingDef = SettingDef::new(
    "settings-missing-recent",
    "settings-missing-recent-description",
);

/// Only on macOS can quitting come from outside, and keep running is set.
const CONFIRM_CLOSE: SettingDef = SettingDef::new(
    "settings-confirm-close",
    if cfg!(target_os = "macos") {
        "settings-confirm-close-description-macos"
    } else {
        "settings-confirm-close-description"
    },
);

const OPEN_FILES_IN: SettingDef = SettingDef::new(
    "settings-open-files-in",
    "settings-open-files-in-description",
);

const KEEP_RUNNING: SettingDef = SettingDef::new("settings-keep-running", "settings-keep-running-description");
const TEXT_EDITOR: SettingDef = SettingDef::new(
    "settings-text-editor",
    if cfg!(target_os = "macos") {
        "settings-text-editor-description-macos"
    } else if cfg!(windows) {
        "settings-text-editor-description-windows"
    } else {
        "settings-text-editor-description-linux"
    },
);

struct TextEditorInputHolder {
    input: Entity<InputState>,
    _subscription: gpui_kit::Subscription,
}

/// The numbers of recent files offered; the one set is added if it isn't one.
const RECENT_LIMITS: [usize; 4] = [5, 10, 20, 50];

impl SettingsView {
    pub(super) fn general_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, flat: bool) -> SettingPage {
        let item = |def: &SettingDef, group: &str, render: fn(&App) -> AnyElement| {
            SettingItem::render(move |_, _, cx| render(cx)).keywords(keywords(
                def.terms(&[translate!("settings-general"), translate!(group)]),
            ))
        };

        let mut windows = PageGroup::new(translate!("settings-windows"))
            .with_item(item(
                &CONFIRM_CLOSE,
                "settings-windows",
                Self::render_confirm_close,
            ))
            .with_item(item(
                &OPEN_FILES_IN,
                "settings-windows",
                Self::render_open_files_in,
            ));

        // Only macOS applications stay open without windows.
        if cfg!(target_os = "macos") {
            windows = windows.with_item(item(
                &KEEP_RUNNING,
                "settings-windows",
                Self::render_keep_running,
            ));
        }

        PageBuilder::new(translate!("settings-general"), flat)
            .with_group(
                PageGroup::new(translate!("settings-startup"))
                    .with_item(item(
                        &SESSION_RESTORE,
                        "settings-startup",
                        Self::render_session_restore,
                    ))
                    .with_item(item(
                        &RESTORE_SEARCH,
                        "settings-startup",
                        Self::render_restore_search,
                    )),
            )
            .with_group(
                PageGroup::new(translate!("settings-recent-files"))
                    .with_item(item(
                        &REMEMBER_RECENT,
                        "settings-recent-files",
                        Self::render_remember_recent,
                    ))
                    .with_item(item(
                        &RECENT_LIMIT,
                        "settings-recent-files",
                        Self::render_recent_limit,
                    ))
                    .with_item(item(
                        &MISSING_RECENT,
                        "settings-recent-files",
                        Self::render_missing_recent,
                    )),
            )
            .with_group(windows)
            .with_group(PageGroup::new(translate!("settings-files")).with_item(
                SettingItem::render(|_, window, cx| Self::render_text_editor(window, cx)).keywords(keywords(
                    TEXT_EDITOR.terms(&[translate!("settings-general"), translate!("settings-files")]),
                )),
            ))
            .build()
    }

    fn render_session_restore(cx: &App) -> AnyElement {
        choice_row(
            "session-restore",
            SESSION_RESTORE.title(),
            SESSION_RESTORE.description(),
            AppState::config(cx).startup.session_restore,
            SessionRestore::ALL.to_vec(),
            |restore, _, cx| {
                debug!(%restore, "Updating the session restore setting");
                update(cx, |config| config.startup.session_restore = restore);
            },
        )
    }

    fn render_restore_search(cx: &App) -> AnyElement {
        switch_row(
            "switch-restore-search",
            &RESTORE_SEARCH,
            AppState::config(cx).startup.restore_search.is_on(),
            |restore, cx| {
                debug!(restore, "Updating whether tabs restore their search");
                update(cx, |config| config.startup.restore_search = restore.into());
            },
        )
    }

    fn render_remember_recent(cx: &App) -> AnyElement {
        switch_row(
            "switch-remember-recent",
            &REMEMBER_RECENT,
            AppState::config(cx).recent_files.remember.is_on(),
            |remember, cx| {
                debug!(remember, "Updating whether recent files are remembered");
                update(cx, |config| config.recent_files.remember = remember.into());
                SessionStore::global(cx).update(cx, SessionStore::apply_recent_limit);
            },
        )
    }

    fn render_recent_limit(cx: &App) -> AnyElement {
        let current = AppState::config(cx).recent_files.limit;
        let mut options = RECENT_LIMITS.to_vec();
        if !options.contains(&current) {
            options.push(current);
            options.sort_unstable();
        }

        choice_row(
            "recent-limit",
            RECENT_LIMIT.title(),
            RECENT_LIMIT.description(),
            current,
            options,
            |limit, _: &mut Window, cx| {
                debug!(limit, "Updating how many recent files are remembered");
                update(cx, |config| config.recent_files.limit = limit);
                SessionStore::global(cx).update(cx, SessionStore::apply_recent_limit);
            },
        )
    }

    fn render_missing_recent(cx: &App) -> AnyElement {
        choice_row(
            "missing-recent",
            MISSING_RECENT.title(),
            MISSING_RECENT.description(),
            AppState::config(cx).recent_files.missing,
            MissingRecentFiles::ALL.to_vec(),
            |missing, _, cx| {
                debug!(%missing, "Updating what happens to missing recent files");
                update(cx, |config| config.recent_files.missing = missing);
            },
        )
    }

    fn render_confirm_close(cx: &App) -> AnyElement {
        choice_row(
            "confirm-close",
            CONFIRM_CLOSE.title(),
            CONFIRM_CLOSE.description(),
            AppState::config(cx).windows.confirm_close,
            ConfirmClose::ALL.to_vec(),
            |confirm, _, cx| {
                debug!(%confirm, "Updating when closing several tabs asks first");
                update(cx, |config| config.windows.confirm_close = confirm);
            },
        )
    }

    fn render_open_files_in(cx: &App) -> AnyElement {
        choice_row(
            "open-files-in",
            OPEN_FILES_IN.title(),
            OPEN_FILES_IN.description(),
            AppState::config(cx).windows.open_files_in,
            OpenFilesIn::ALL.to_vec(),
            |open_in, _, cx| {
                debug!(%open_in, "Updating where files open");
                update(cx, |config| config.windows.open_files_in = open_in);
            },
        )
    }

    fn render_text_editor(window: &mut Window, cx: &mut App) -> AnyElement {
        let configured = AppState::config(cx).editor.program.clone();
        let holder = window.use_keyed_state("text-editor", cx, move |window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(configured)
                    .placeholder(translate!("settings-text-editor-default"))
            });

            let subscription = cx.subscribe(&input, |_, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let program = input.read(cx).value().trim().to_owned();
                    if AppState::config(cx).editor.program != program {
                        debug!(program, "Updating the text editor");
                        update(cx, |config| config.editor.program = program);
                    }
                }
            });

            TextEditorInputHolder {
                input,
                _subscription: subscription,
            }
        });

        let input = holder.read(cx).input.clone();
        setting_row(
            TEXT_EDITOR.title(),
            TEXT_EDITOR.description(),
            div()
                .w(CONTROL_WIDTH)
                .child(Input::new(&input).aria_label(TEXT_EDITOR.title())),
        )
    }

    fn render_keep_running(cx: &App) -> AnyElement {
        switch_row(
            "switch-keep-running",
            &KEEP_RUNNING,
            AppState::config(cx).windows.keep_running.is_on(),
            |keep_running, cx| {
                debug!(
                    keep_running,
                    "Updating whether the application keeps running"
                );

                update(cx, |config| {
                    config.windows.keep_running = keep_running.into();
                });
            },
        )
    }
}

fn update(cx: &mut App, change: impl FnOnce(&mut Config)) {
    AppState::update(cx, Changed::empty(), change);
}

#[cfg(test)]
mod tests {
    use super::super::choice::Choice;
    use super::*;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, div};
    use std::path::Path;
    use watch_tower_config::AppConfig;

    /// Every row of the General page, without the page around them.
    struct Rows;

    impl Render for Rows {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(SettingsView::render_session_restore(cx))
                .child(SettingsView::render_restore_search(cx))
                .child(SettingsView::render_remember_recent(cx))
                .child(SettingsView::render_recent_limit(cx))
                .child(SettingsView::render_missing_recent(cx))
                .child(SettingsView::render_confirm_close(cx))
                .child(SettingsView::render_open_files_in(cx))
                .child(SettingsView::render_keep_running(cx))
                .child(SettingsView::render_text_editor(window, cx))
        }
    }

    fn open_rows<'a>(cx: &'a mut TestAppContext, state_dir: &Path) -> &'a mut VisualTestContext {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(state_dir));
            SessionStore::init_in(state_dir.to_path_buf(), cx);
        });

        let (_, cx) = cx.add_window_view(|_, _| Rows);
        cx.simulate_accessibility_activation();
        cx
    }

    fn config<T>(cx: &mut VisualTestContext, read: impl Fn(&Config) -> T) -> T {
        cx.update(|_, cx| read(AppState::config(cx)))
    }

    fn choose<T: Choice>(cx: &mut VisualTestContext, id: &'static str, value: T) {
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
        let item = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find_by_label(&value.label())
        });

        cx.simulate_click(item.bounds().center(), Modifiers::default());
        cx.run_until_parked();
        let shown = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id).label().map(str::to_owned)
        });

        assert!(
            shown.is_some_and(|label| label.ends_with(&format!(": {}", value.label()))),
            "{id} shows its new choice"
        );
    }

    fn checks_every_choice<T: Choice>(
        cx: &mut VisualTestContext,
        id: &'static str,
        values: &[T],
        read: impl Fn(&Config) -> T,
    ) {
        let first = config(cx, &read);
        // Ends back on the first, so every choice is picked from another.
        for &value in values
            .iter()
            .filter(|&&value| value != first)
            .chain([&first])
        {
            choose(cx, id, value);
            assert!(config(cx, &read) == value, "{id} wrote {}", value.label());
        }
    }

    fn flip(cx: &mut VisualTestContext, id: &'static str, read: impl Fn(&Config) -> bool) {
        let before = config(cx, &read);
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
        assert_eq!(config(cx, &read), !before, "{id} flips its setting");
        let checked = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id).checked()
        });

        assert_eq!(checked, Some(!before), "{id} shows the new setting");
    }

    #[gpui_kit::test]
    fn each_choice_writes_its_own_setting(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        checks_every_choice(cx, "session-restore", SessionRestore::ALL, |c| {
            c.startup.session_restore
        });

        checks_every_choice(cx, "missing-recent", MissingRecentFiles::ALL, |c| {
            c.recent_files.missing
        });

        checks_every_choice(cx, "confirm-close", ConfirmClose::ALL, |c| {
            c.windows.confirm_close
        });

        checks_every_choice(cx, "open-files-in", OpenFilesIn::ALL, |c| {
            c.windows.open_files_in
        });

        checks_every_choice(cx, "recent-limit", &RECENT_LIMITS, |c| c.recent_files.limit);

        let untouched = AppConfig::default();
        assert!(
            config(cx, |c| c == untouched.config()),
            "each choice ends where it began, and nothing else changed"
        );
    }

    #[gpui_kit::test]
    fn every_setting_control_has_an_accessible_name(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        let checked = cx.update(crate::test_support::assert_controls_are_named);
        assert!(checked >= 8, "checked {checked} controls");
        cx.update(|window, cx| window.click("confirm-close", cx));
        cx.run_until_parked();
        cx.update(crate::test_support::assert_controls_are_named);
    }

    #[gpui_kit::test]
    fn each_switch_flips_its_own_setting(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        for _ in 0..2 {
            flip(cx, "switch-restore-search", |c| {
                c.startup.restore_search.is_on()
            });

            flip(cx, "switch-remember-recent", |c| {
                c.recent_files.remember.is_on()
            });

            flip(cx, "switch-keep-running", |c| {
                c.windows.keep_running.is_on()
            });
        }

        let untouched = AppConfig::default();
        assert!(config(cx, |c| c == untouched.config()));
    }

    #[gpui_kit::test]
    fn the_text_editor_typed_is_stored_without_spaces_around_it(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        let input = cx.update(|window, cx| {
            window.render_frame(cx);
            let inputs = window.find_all_by_role(gpui_kit::Role::TextInput);
            assert_eq!(inputs.len(), 1);
            inputs[0].bounds().center()
        });

        cx.simulate_click(input, Modifiers::default());
        cx.update(|window, cx| window.input(" Visual Studio Code ", cx));
        cx.run_until_parked();
        assert_eq!(
            config(cx, |c| c.editor.program.clone()),
            "Visual Studio Code"
        );
    }

    #[gpui_kit::test]
    fn fewer_recent_files_drops_the_oldest_and_forgetting_drops_them_all(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        let recent = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                SessionStore::global(cx)
                    .read(cx)
                    .state()
                    .recent_files
                    .clone()
            })
        };

        cx.update(|_, cx| {
            choose_limit(cx, 10);
            let store = SessionStore::global(cx);
            for index in (0..8).rev() {
                let path = tmp.path().join(format!("{index}.log"));
                store.update(cx, |store, cx| store.add_recent(&path, cx));
            }
        });

        assert_eq!(recent(cx).len(), 8);

        choose(cx, "recent-limit", 5);
        let kept = recent(cx);
        assert_eq!(
            kept,
            (0..5)
                .map(|index| tmp.path().join(format!("{index}.log")))
                .collect::<Vec<_>>(),
            "the newest are kept"
        );

        cx.update(|window, cx| window.click("switch-remember-recent", cx));
        cx.run_until_parked();
        assert_eq!(recent(cx), Vec::<std::path::PathBuf>::new());
    }

    fn choose_limit(cx: &mut App, limit: usize) {
        update(cx, |config| config.recent_files.limit = limit);
    }

    #[gpui_kit::test]
    fn a_limit_set_elsewhere_is_offered_with_the_others(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let cx = open_rows(cx, tmp.path());
        cx.update(|_, cx| choose_limit(cx, 7));
        cx.update(|window, cx| window.click("recent-limit", cx));
        cx.run_until_parked();
        let offered: Vec<String> = cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(gpui_kit::Role::MenuItem)
                .iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect()
        });

        assert_eq!(offered, ["5", "7", "10", "20", "50"]);
    }
}
