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

//! The command line: what to run, parsed without side effects, and shell
//! completion scripts.
//!
//! This crate knows nothing about the window. [`parse`] turns the arguments
//! into a [`Command`] of plain data, and the executable decides what to do
//! with it, so the command line can later become a launcher that hands files
//! to a running instance.

pub mod completions;
mod error;

use clap::builder::Styles;
use clap::{Args, Parser, Subcommand};
use clap_complete::Shell;
pub use error::CliError;
use error::ParseSnafu;
use snafu::ResultExt;
use std::ffi::OsString;
use std::path::PathBuf;
use tracing::trace;

/// The program name, used in help and completion scripts: the executable's
/// name, not this crate's.
pub const APP_NAME: &str = "watch-tower";
const OPEN_COMMAND: &str = "open";
const DETACHED_FLAG: &str = "--detached";
const ABOUT: &str = "A desktop viewer for tailing and searching log files.";
const STYLES: Styles = Styles::styled();
const HELP_TEMPLATE: &str = r"
{before-help}{name} {version}: {author-with-newline}
{about-with-newline}
{usage-heading} {usage}

{all-args}{after-help}
";

/// How the window relates to whatever started it, such as a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// Open the window in a process of its own and return at once.
    Detach,
    /// Open the window in this process and return when it is closed.
    Wait,
    /// This is the process started for [`Launch::Detach`].
    Detached,
}

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Open the window, then these files (made absolute) in tabs.
    Open {
        /// The files to open, in order.
        files: Vec<PathBuf>,
        /// Whether to return before the window is closed.
        launch: Launch,
    },
    /// Write a completion script for `shell` to `output`, or to stdout.
    Completions {
        /// The shell to write the completion script for.
        shell: Shell,
        /// The file to write to; `None` writes to stdout.
        output: Option<PathBuf>,
    },
}

/// Parses `args`, the program name first. Nothing is loaded or set up; a
/// missing shell for `completions` is taken from the environment.
///
/// # Errors
/// Returns [`CliError::Parse`] for invalid
/// arguments (and for `--help` and `--version`, whose output it holds), or
/// [`CliError::InvalidShell`] if no shell is given or detected.
pub fn parse<I, T>(args: I) -> Result<Command, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    trace!("Parsing command-line arguments");
    let cli = Cli::try_parse_from(args).context(ParseSnafu)?;
    match cli.command.unwrap_or(Subcommands::Open(cli.open_args)) {
        Subcommands::Open(args) => Ok(Command::Open {
            launch: args.launch(),
            files: args
                .files
                .into_iter()
                .map(|path| std::path::absolute(&path).unwrap_or(path))
                .collect(),
        }),
        Subcommands::Completions(args) => {
            let shell = args
                .shell
                .or_else(Shell::from_env)
                .ok_or(CliError::InvalidShell)?;
            Ok(Command::Completions {
                shell,
                output: args.output,
            })
        }
    }
}

/// The arguments that open `files` in the process started for
/// [`Launch::Detach`], without the program name.
#[must_use]
pub fn detached_args(files: &[PathBuf]) -> Vec<OsString> {
    [OPEN_COMMAND, DETACHED_FLAG, "--"]
        .into_iter()
        .map(OsString::from)
        .chain(files.iter().map(OsString::from))
        .collect()
}

#[derive(Args, Debug, Default, Clone, PartialEq, Eq)]
struct CompletionArgs {
    #[arg(
        value_enum,
        help = "The shell for which completions should be generated.",
        value_name = "SHELL",
        ignore_case = true,
        required = false
    )]
    shell: Option<Shell>,
    #[arg(
        short = 'o',
        long = "output",
        help = "Specify the output file for the completion script. If not provided, the script will be printed to stdout.",
        value_name = "FILE",
        required = false
    )]
    output: Option<PathBuf>,
}

#[derive(Args, Debug, Default, Clone, PartialEq, Eq)]
struct OpenArgs {
    #[arg(
        help = "Files to open in tabs when the window opens.",
        value_name = "FILE"
    )]
    files: Vec<PathBuf>,
    #[arg(
        short = 'w',
        long = "wait",
        help = "Wait until the window is closed, instead of returning at once."
    )]
    wait: bool,
    #[arg(long = "detached", hide = true, conflicts_with = "wait")]
    detached: bool,
}

impl OpenArgs {
    const fn launch(&self) -> Launch {
        if self.detached {
            Launch::Detached
        } else if self.wait {
            Launch::Wait
        } else {
            Launch::Detach
        }
    }
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
enum Subcommands {
    #[command(
        name = OPEN_COMMAND,
        long_flag = "open",
        about = "Open the Watch Tower window."
    )]
    Open(#[clap(flatten)] OpenArgs),
    #[command(
        name = "completions",
        long_flag = "completions",
        flatten_help = true,
        about = "Generate shell completions for the watch-tower command."
    )]
    Completions(#[clap(flatten)] CompletionArgs),
}

#[derive(Parser)]
#[command(
    rename_all = "snake_case",
    max_term_width = 120,
    version,
    name = APP_NAME,
    about = ABOUT,
    author,
    propagate_version = true,
    styles = STYLES,
    help_template = HELP_TEMPLATE
)]
#[clap(args_conflicts_with_subcommands = true)]
#[derive(Debug)]
pub(crate) struct Cli {
    #[clap(subcommand)]
    command: Option<Subcommands>,
    #[clap(flatten)]
    open_args: OpenArgs,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn files_open_by_default_and_with_the_open_command() {
        let expected = Command::Open {
            files: vec![
                std::path::absolute("app.log").unwrap(),
                std::path::absolute("/var/log/b.log").unwrap(),
            ],
            launch: Launch::Detach,
        };
        assert_eq!(
            parse(["watch-tower", "app.log", "/var/log/b.log"]).unwrap(),
            expected
        );
        assert_eq!(
            parse(["watch-tower", "open", "app.log", "/var/log/b.log"]).unwrap(),
            expected
        );
        assert_eq!(
            parse(["watch-tower"]).unwrap(),
            Command::Open {
                files: Vec::new(),
                launch: Launch::Detach,
            }
        );
    }

    #[rstest]
    #[case(&["watch-tower", "--wait", "app.log"])]
    #[case(&["watch-tower", "-w", "app.log"])]
    #[case(&["watch-tower", "app.log", "--wait"])]
    #[case(&["watch-tower", "open", "--wait", "app.log"])]
    fn the_window_is_waited_for_when_asked(#[case] args: &[&str]) {
        assert_eq!(
            parse(args).unwrap(),
            Command::Open {
                files: vec![std::path::absolute("app.log").unwrap()],
                launch: Launch::Wait,
            }
        );
    }

    #[test]
    fn detached_arguments_open_the_same_files() {
        let files = vec![std::path::absolute("app.log").unwrap(), PathBuf::from("--wait")];
        let args = std::iter::once(OsString::from(APP_NAME)).chain(detached_args(&files[..1]));
        assert_eq!(
            parse(args).unwrap(),
            Command::Open {
                files: files[..1].to_vec(),
                launch: Launch::Detached,
            }
        );
        let args = std::iter::once(OsString::from(APP_NAME)).chain(detached_args(&files));
        assert!(
            matches!(parse(args), Ok(Command::Open { files, launch: Launch::Detached }) if files.len() == 2),
            "a file named like a flag is still a file"
        );
    }

    #[test]
    fn completions_take_a_shell_and_an_output_file() {
        assert_eq!(
            parse(["watch-tower", "completions", "ZSH", "-o", "out.zsh"]).unwrap(),
            Command::Completions {
                shell: Shell::Zsh,
                output: Some(PathBuf::from("out.zsh")),
            }
        );
        assert!(matches!(
            parse(["watch-tower", "completions", "not-a-shell"]),
            Err(CliError::Parse { .. })
        ));
    }

    #[rstest]
    #[case("--help")]
    #[case("--bogus")]
    fn help_and_unknown_flags_are_parse_errors(#[case] flag: &str) {
        assert!(matches!(
            parse(["watch-tower", flag]),
            Err(CliError::Parse { .. })
        ));
    }
}
