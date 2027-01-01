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

use crate::current_scope::current_scope;
use crate::exit::exit_with;
use crate::hand_on::hand_on;
use crate::serve::serve;
use crate::window::open_window;
use std::ffi::OsStr;
use std::path::PathBuf;
use tracing::{debug, info, trace, warn};
use watch_tower_cli::{self as cli, CliError, Command, NameFilter, Role};
use watch_tower_config::finish_logging;
use watch_tower_ipc::MAX_FOLDER_FILES;
use watch_tower_ipc::client::OpenFiles;
use watch_tower_paths::folders;
use watch_tower_platform::{ipc, launch};
use watch_tower_ui::Mode;

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Client | Role::WaitingClient => "client",
        Role::Desktop => "desktop",
        Role::Server => "server",
        Role::Standalone => "standalone",
    }
}

/// What to open, with folders replaced by their files. Exits if that leaves
/// nothing to open, as opening no files means opening an empty window.
///
/// The launch replaces folders itself, not the server, so that a slow folder
/// holds up only the launch, and a problem is reported in its terminal.
fn request(paths: Vec<PathBuf>, filters: &[NameFilter], role: Role, new_window: bool) -> OpenFiles {
    let matches = |name: &OsStr| filters.iter().any(|filter| filter.is_match(name));
    let filter: Option<&dyn Fn(&OsStr) -> bool> = if filters.is_empty() {
        None
    } else {
        Some(&matches)
    };
    let expanded = match folders::expand(paths, MAX_FOLDER_FILES, filter) {
        Ok(expanded) => expanded,
        Err(err) => {
            warn!(count = err.count, "The folders have too many files");
            eprintln!("{err}");
            return OpenFiles {
                too_many_files: Some(err.count),
                ..OpenFiles::default()
            };
        }
    };

    for problem in &expanded.problems {
        warn!(%problem, "Skipped a folder");
        eprintln!("Warning: {problem}");
    }

    if expanded.files.is_empty() && !expanded.problems.is_empty() {
        exit_with("Nothing to open");
    }

    OpenFiles {
        paths: expanded.files,
        new_window,
        wait_until_closed: role == Role::WaitingClient,
        ..OpenFiles::default()
    }
}

pub fn run() -> Result<(), CliError> {
    trace!("Processing command-line arguments");
    let command = cli::parse(std::env::args_os());
    let background = matches!(
        command,
        Ok(Command::Open {
            role: Role::Server | Role::Standalone,
            ..
        })
    );

    // Before anything is printed, including the parser's errors.
    let connected = !background && launch::connect();
    let command = command?;
    let role = match &command {
        Command::Open { role, .. } => role_name(*role),
        Command::Completions { .. } => "completions",
    };

    watch_tower_config::set_process_role(role);
    info!(
        role,
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "Watch Tower started"
    );

    debug!(%command, "Running command");
    match command {
        Command::Open {
            files,
            role: Role::Standalone,
            ..
        } => {
            open_window(Mode::Standalone(files));
        }
        Command::Open {
            role: Role::Server, ..
        } => match current_scope() {
            Ok(scope) => serve(&scope),
            Err(err) => exit_with(&format!("Watch Tower couldn't find its directories: {err}")),
        },
        Command::Open {
            files,
            filters,
            role,
            new_window,
        } => {
            if !ipc::has_display() {
                exit_with("Watch Tower needs a display: neither WAYLAND_DISPLAY nor DISPLAY is set");
            }

            let request = request(files, &filters, role, new_window);
            let too_many_files = request.too_many_files.is_some();
            hand_on(request, role, connected);
            if too_many_files {
                finish_logging();
                std::process::exit(1);
            }
        }
        Command::Completions { shell, output } => cli::completions::write(shell, output.as_deref())?,
    }

    info!(role, "Finished");
    Ok(())
}
