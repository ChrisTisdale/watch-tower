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

use super::widgets::{SettingDef, choice_row, switch_row};
use super::{SettingsView, page_header_style};
use crate::session_state::SessionStore;
use crate::state::{AppState, Changed};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::{AnyElement, App, Window};
use tracing::debug;
use watch_tower_config::{Config, ConfirmClose, MissingRecentFiles, OpenFilesIn, SessionRestore};
use watch_tower_localization::translate;

const SESSION_RESTORE: SettingDef = SettingDef::new(
    "settings-session-restore",
    "settings-session-restore-description",
);
const RESTORE_SEARCH: SettingDef = SettingDef::new(
    "settings-restore-search",
    "settings-restore-search-description",
);
const REMEMBER_RECENT: SettingDef = SettingDef::new(
    "settings-remember-recent",
    "settings-remember-recent-description",
);
const RECENT_LIMIT: SettingDef = SettingDef::new("settings-recent-limit", "settings-recent-limit-description");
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

/// The numbers of recent files offered; the one set is added if it isn't one.
const RECENT_LIMITS: [usize; 4] = [5, 10, 20, 50];

impl SettingsView {
    pub(super) fn general_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingPage {
        let item = |def: &SettingDef, group: &str, render: fn(&App) -> AnyElement| {
            SettingItem::render(move |_, _, cx| render(cx)).keywords(keywords(
                def.terms(&[translate!("settings-general"), translate!(group)]),
            ))
        };
        let mut windows = SettingGroup::new()
            .title(translate!("settings-windows"))
            .item(item(
                &CONFIRM_CLOSE,
                "settings-windows",
                Self::render_confirm_close,
            ))
            .item(item(
                &OPEN_FILES_IN,
                "settings-windows",
                Self::render_open_files_in,
            ));
        // Only macOS applications stay open without windows.
        if cfg!(target_os = "macos") {
            windows = windows.item(item(
                &KEEP_RUNNING,
                "settings-windows",
                Self::render_keep_running,
            ));
        }
        SettingPage::new(translate!("settings-general"))
            .header_style(&page_header_style())
            .group(
                SettingGroup::new()
                    .title(translate!("settings-startup"))
                    .item(item(
                        &SESSION_RESTORE,
                        "settings-startup",
                        Self::render_session_restore,
                    ))
                    .item(item(
                        &RESTORE_SEARCH,
                        "settings-startup",
                        Self::render_restore_search,
                    )),
            )
            .group(
                SettingGroup::new()
                    .title(translate!("settings-recent-files"))
                    .item(item(
                        &REMEMBER_RECENT,
                        "settings-recent-files",
                        Self::render_remember_recent,
                    ))
                    .item(item(
                        &RECENT_LIMIT,
                        "settings-recent-files",
                        Self::render_recent_limit,
                    ))
                    .item(item(
                        &MISSING_RECENT,
                        "settings-recent-files",
                        Self::render_missing_recent,
                    )),
            )
            .group(windows)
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
            AppState::config(cx).startup.restore_search,
            |restore, cx| {
                debug!(restore, "Updating whether tabs restore their search");
                update(cx, |config| config.startup.restore_search = restore);
            },
        )
    }

    fn render_remember_recent(cx: &App) -> AnyElement {
        switch_row(
            "switch-remember-recent",
            &REMEMBER_RECENT,
            AppState::config(cx).recent_files.remember,
            |remember, cx| {
                debug!(remember, "Updating whether recent files are remembered");
                update(cx, |config| config.recent_files.remember = remember);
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

    fn render_keep_running(cx: &App) -> AnyElement {
        switch_row(
            "switch-keep-running",
            &KEEP_RUNNING,
            AppState::config(cx).windows.keep_running,
            |keep_running, cx| {
                debug!(
                    keep_running,
                    "Updating whether the application keeps running"
                );
                update(cx, |config| config.windows.keep_running = keep_running);
            },
        )
    }
}

fn update(cx: &mut App, change: impl FnOnce(&mut Config)) {
    AppState::update(cx, Changed::empty(), change);
}
