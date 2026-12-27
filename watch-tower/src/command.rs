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
use tracing::{debug, info, trace};
use watch_tower_cli::{self as cli, CliError, Command, Role};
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
            role,
            new_window,
        } => {
            if !ipc::has_display() {
                exit_with("Watch Tower needs a display: neither WAYLAND_DISPLAY nor DISPLAY is set");
            }

            hand_on(files, role, new_window, connected);
        }
        Command::Completions { shell, output } => cli::completions::write(shell, output.as_deref())?,
    }

    info!(role, "Finished");
    Ok(())
}
