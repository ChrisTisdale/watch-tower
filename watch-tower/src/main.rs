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

//! The `watch-tower` executable: parses the command line, then hands the files
//! to the running Watch Tower, becomes it, or opens a window of its own; or
//! writes a completion script.
//!
//! - **From a terminal**, a launch is a client: it connects to the running
//!   process, starting one in the background if there is none, sends the files
//!   and returns once they are open.
//! - **From a desktop, Explorer or Finder**, a launch first tries to become the
//!   running process itself, since desktops may track the process they start.
//! - **If the running process can't be used**, the launch opens the files in a
//!   window of its own, so a file is never dropped.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::OnceLock;
use tracing::{debug, error, info, trace, warn};
use watch_tower_cli::{self as cli, CliError, Command, Role};
use watch_tower_config::error_field;
use watch_tower_config::{AppConfig, LoggingConfig, LoggingError};
use watch_tower_ipc::client::{self, OpenFiles, OpenHere};
use watch_tower_ipc::scope::{self, Scope};
use watch_tower_ipc::server::{self, Bind, Endpoint};
use watch_tower_platform::{ipc, launch};
use watch_tower_ui::Mode;

/// The logging settings the logger started with, before the whole
/// configuration was loaded.
static STARTUP_LOGGING: OnceLock<LoggingConfig> = OnceLock::new();

/// Starts logging from the configuration file's `[logging]` section (or
/// `WATCH_TOWER_LOG`), before anything else runs, in every role.
fn start_logging() {
    let logging = AppConfig::load_logging_config();
    let directories = watch_tower_config::app_dirs();
    match logging.setup_logger(directories.as_ref().ok().copied()) {
        Ok(()) => {}
        Err(
            err @ (LoggingError::SetGlobalDefault { .. }
            | LoggingError::SetLogger { .. }
            | LoggingError::AlreadyInitialized),
        ) => {
            // No logger exists to record this, so report it on stderr.
            eprintln!(
                "Warning: diagnostic logging is unavailable: {}",
                snafu::Report::from_error(err)
            );
        }
        // The logger writes to stderr instead.
        Err(err) => warn!(
            error = error_field(&err),
            "Can't open the log file; logging to stderr"
        ),
    }
    let _ = STARTUP_LOGGING.set(logging);
    install_panic_hook();
    if let Err(err) = directories {
        error!(
            error = error_field(&err),
            "Can't find the application's folders; settings and session state won't be saved"
        );
    }
}

/// Logs a panic, with its thread, place and backtrace, before the default
/// hook prints it to stderr, which a desktop launch doesn't have.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("a value that isn't text");
        error!(
            thread = std::thread::current().name().unwrap_or("unnamed"),
            location = info.location().map(tracing::field::display),
            payload,
            backtrace = %std::backtrace::Backtrace::force_capture(),
            "Panicked"
        );
        previous(info);
    }));
}

/// The name of `role` in the log.
const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Client | Role::WaitingClient => "client",
        Role::Desktop => "desktop",
        Role::Server => "server",
        Role::Standalone => "standalone",
    }
}

/// Loads the configuration and runs the application until it quits.
fn open_window(mode: Mode) {
    let role = match mode {
        Mode::Server(..) => "server",
        Mode::Standalone(_) => "standalone",
    };
    watch_tower_config::set_process_role(role);
    let config = AppConfig::load_config_or_default();
    if STARTUP_LOGGING.get() != Some(&config.config().logging)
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
/// a desktop it is this process, so that waiting still works. `reason` is why
/// the running Watch Tower isn't used.
fn open_standalone(files: Vec<PathBuf>, detach: bool, reason: &str) {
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

/// Runs this process as the server. Its own files, if it has any, take the
/// same way as those of clients.
fn run_server(endpoint: Endpoint, own: Option<(Vec<PathBuf>, bool)>) {
    match endpoint.start() {
        Ok((server, requests)) => {
            if let Some((files, new_window)) = own {
                server.open_own_files(files, new_window);
            }
            open_window(Mode::Server(server, requests));
        }
        Err(err) => {
            let files = own.map_or_default(|(files, _)| files);
            open_standalone(
                files,
                false,
                &format!(
                    "couldn't serve the endpoint: {}",
                    snafu::Report::from_error(&err)
                ),
            );
        }
    }
}

/// `--role server`: started by a client that found no server. If another process
/// got there first, this one ends before it loads anything.
fn serve(scope: &Scope) {
    match server::bind(scope) {
        Ok(Bind::Bound(endpoint)) => run_server(*endpoint, None),
        Ok(Bind::AlreadyRunning) => info!("Another server is already running; ending"),
        Err(err) => {
            error!(error = error_field(&err), "Couldn't create the endpoint");
            eprintln!("Watch Tower couldn't create its endpoint: {err}");
            std::process::exit(1);
        }
    }
}

fn current_scope() -> Result<Scope, String> {
    watch_tower_config::app_dirs()
        .map(|dirs| scope::current(&dirs.config_dir))
        .map_err(|err| err.to_string())
}

/// The token that lets the server bring its window to the front on Wayland,
/// which the launcher of this process passed in its environment.
fn activation_token() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}

/// Sends `files` to the server, or becomes it, or opens a window of its own.
fn hand_on(files: Vec<PathBuf>, role: Role, new_window: bool, connected: bool) {
    let wait_until_closed = role == Role::WaitingClient;
    let from_desktop = role == Role::Desktop || (role == Role::Client && !connected);
    // From a terminal, a window of its own is a detached child.
    let detach = role == Role::Client && connected;
    debug!(from_desktop, connected, "Handing the files on");
    let scope = match current_scope() {
        Ok(scope) => scope,
        Err(err) => {
            open_standalone(files, detach, &format!("no scope: {err}"));
            return;
        }
    };
    if from_desktop {
        match server::bind(&scope) {
            Ok(Bind::Bound(endpoint)) => {
                run_server(*endpoint, Some((files, new_window)));
                return;
            }
            Ok(Bind::AlreadyRunning) => {}
            Err(err) => {
                open_standalone(
                    files,
                    false,
                    &format!(
                        "couldn't create the endpoint: {}",
                        snafu::Report::from_error(&err)
                    ),
                );
                return;
            }
        }
    }
    let request = OpenFiles {
        paths: files,
        new_window,
        wait_until_closed,
        activation_token: activation_token(),
    };
    let mut start_server = || launch::spawn_detached(cli::server_args());
    match client::open_in_server(&scope, &request, &mut start_server) {
        Ok(client::Opened::Done) => {}
        Ok(client::Opened::Waiting(waiting)) => {
            debug!("Waiting for the files' tabs to close");
            if let Err(err) = waiting.wait() {
                error!(error = error_field(&err), "Stopped waiting for the files");
                eprintln!("{err}");
                std::process::exit(1);
            }
            info!("The files' tabs closed");
        }
        Err(OpenHere::CantStartServer(err)) if wait_until_closed => {
            open_standalone(
                request.paths,
                false,
                &format!("couldn't start Watch Tower: {err}"),
            );
        }
        Err(OpenHere::CantStartServer(err)) => {
            debug!(
                error = error_field(&err),
                "Couldn't start a server; becoming it"
            );
            if detach {
                eprintln!(
                    "Warning: couldn't start Watch Tower in the background ({err}); it runs in this terminal until it quits"
                );
            }
            match server::bind(&scope) {
                Ok(Bind::Bound(endpoint)) => run_server(*endpoint, Some((request.paths, new_window))),
                _ => open_standalone(
                    request.paths,
                    false,
                    &format!("couldn't start Watch Tower: {err}"),
                ),
            }
        }
        Err(open_here) => {
            let warning = open_here.warning();
            eprintln!("Warning: {warning}");
            open_standalone(request.paths, detach, &warning);
        }
    }
}

/// Reports a problem that ends the process, on stderr and in the log.
fn exit_with(message: &str) -> ! {
    error!(message, "Can't run");
    eprintln!("{message}");
    std::process::exit(1);
}

fn process_command_line_args() -> Result<(), CliError> {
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

#[snafu::report]
fn main() -> Result<(), CliError> {
    start_logging();
    match process_command_line_args() {
        Ok(()) => Ok(()),
        Err(CliError::Parse { source }) => {
            debug!(kind = %source.kind(), "Exiting with the command line's help or error");
            source.exit()
        }
        Err(e) => {
            // `snafu::report` prints it on stderr.
            error!(error = error_field(&e), "Watch Tower stopped with an error");
            Err(e)
        }
    }
}
