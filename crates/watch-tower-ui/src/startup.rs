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
use crate::app::{main_windows, requests};
use crate::commands::actions::register_global_actions;
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::shortcuts;
use crate::natural_sort;
use crate::session_state::SessionStore;
use crate::state::AppState;
use crate::theme;
use gpui_kit::{App, QuitMode};
use std::path::PathBuf;
use tracing::{debug, trace};
use watch_tower_config::{AppConfig, finish_logging};
use watch_tower_ipc::server::{Requests, Server};
use watch_tower_localization as localization;
use watch_tower_platform as app_icon;

/// How this process gets the files for its windows.
#[derive(Debug)]
pub enum Mode {
    /// This process is the server: clients send it their files, and its own
    /// arrive the same way.
    Server(Server, Requests),
    /// A window of its own for these files, which no client finds.
    Standalone(Vec<PathBuf>),
}

fn on_run(config: AppConfig, mode: Mode, cx: &mut App) {
    debug!("Starting the user interface");
    theme::init_gpui_kit(cx);
    cx.set_global(AppState::new(config));
    AppState::flush_on_quit(cx);
    // On macOS, quitting doesn't return to `main`. The future runs after every
    // quit handler is called, so what those log is still written.
    cx.on_app_quit(|_| async { finish_logging() }).detach();

    theme::init_and_watch(cx);

    app_icon::install();
    cx.activate(true);
    trace!("Registering global action handlers");
    register_global_actions(cx);
    shortcuts::apply(cx);
    ShortcutRecorder::init(cx);

    SessionStore::init(cx);
    main_windows::init(cx);
    match mode {
        Mode::Server(server, requests) => requests::init(server, requests, cx),
        Mode::Standalone(mut files) => {
            files.sort_by(|a, b| natural_sort::natural_path_cmp(a, b));
            let files = StartupFiles::new(files, cx);
            debug!(%files, "Opening a window of its own");
            main_windows::open_standalone(files, cx);
        }
    }
}

/// Starts the application and opens its windows. Returns when the
/// application quits.
pub fn run(app_config: AppConfig, mode: Mode) {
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
    application.run(|cx: &mut App| on_run(app_config, mode, cx));
}
