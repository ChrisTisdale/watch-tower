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

use crate::app::application::StartupFiles;
use crate::app::main_windows;
use crate::commands::actions::register_global_actions;
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::shortcuts;
use crate::natural_sort;
use crate::session_state::SessionStore;
use crate::state::AppState;
use crate::theme;
use gpui_kit::{App, QuitMode};
use std::path::PathBuf;
use tracing::{debug, info, trace};
use watch_tower_config::AppConfig;
use watch_tower_localization as localization;
use watch_tower_platform as app_icon;

fn on_run(config: AppConfig, mut files: Vec<PathBuf>, cx: &mut App) {
    info!("Starting Watch Tower application runtime");
    files.sort_by(|a, b| natural_sort::natural_path_cmp(a, b));
    let files = StartupFiles::new(files, cx);
    debug!(%files, "Initializing gpui-kit runtime subsystem");
    theme::init_gpui_kit(cx);
    cx.set_global(AppState::new(config));
    AppState::flush_on_quit(cx);

    theme::init_and_watch(cx);

    app_icon::install();
    cx.activate(true);
    trace!("Registering global action handlers");
    register_global_actions(cx);
    shortcuts::apply(cx);
    ShortcutRecorder::init(cx);

    SessionStore::init(cx);
    main_windows::init(cx);
    main_windows::open_first(files, cx);
}

/// Starts the application and opens `files` in tabs. Returns when the
/// application quits.
pub fn run(app_config: AppConfig, files: Vec<PathBuf>) {
    let locale = &app_config.config().locale;
    localization::configure(
        locale.locale.as_deref(),
        &locale.number_format(),
        locale.group_line_numbers,
    );
    let application = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        // `main_windows` quits when the last window closes.
        .with_quit_mode(QuitMode::Explicit);
    // Clicking the Dock icon of an application kept running without windows.
    application.on_reopen(main_windows::reopen);
    application.run(|cx: &mut App| on_run(app_config, files, cx));
}
