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

use crate::logging;
use tracing::{info, warn};
use watch_tower_cli as cli;
use watch_tower_config::{AppConfig, error_field};
use watch_tower_ipc::client::OpenFiles;
use watch_tower_platform::launch;
use watch_tower_ui::Mode;

/// Loads the configuration and runs the application until it quits.
pub fn open_window(mode: Mode) {
    let role = match mode {
        Mode::Server(..) => "server",
        Mode::Standalone(_) => "standalone",
    };

    watch_tower_config::set_process_role(role);
    let config = AppConfig::load_config_or_default();
    if logging::startup_logging() != Some(&config.config().logging)
        && let Err(err) = config.reconfigure_logging()
    {
        warn!(
            error = error_field(&err),
            "Couldn't apply the logging settings"
        );
    }

    info!(role, "Opening the application");
    watch_tower_ui::run(config, mode);
}

/// Opens `files` in a window that no client finds. From a terminal that
/// is a detached child, so the terminal is free again; with `--wait` and from
/// a desktop it is this process, so that waiting still works. Too many files
/// open no window, as the terminal already has the message.
pub fn open_standalone(files: OpenFiles, detach: bool, reason: &str) {
    if files.too_many_files.is_some() {
        warn!(reason, "No window to show that there are too many files");
        return;
    }

    let files = files.paths;
    warn!(
        reason,
        files = files.len(),
        detach,
        "Opening the files in a window of its own"
    );

    if detach {
        match launch::spawn_detached(cli::standalone_args(&files)) {
            Ok(()) => return,
            Err(err) => {
                warn!(
                    error = error_field(&err),
                    "Couldn't detach from the terminal; opening the window here"
                );

                eprintln!("Warning: couldn't detach from the terminal: {err}");
            }
        }
    }

    open_window(Mode::Standalone(files));
}
