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
//! with it: usually hand the files to the Watch Tower that is already
//! running.

pub mod completions;
mod error;
mod name_filter;

use clap::builder::Styles;
use clap::error::ErrorKind;
use clap::{Args, CommandFactory as _, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
pub use error::CliError;
use error::ParseSnafu;
pub use name_filter::NameFilter;
use snafu::ResultExt;
use std::ffi::OsString;
use std::path::PathBuf;
use tracing::trace;
use watch_tower_paths::resolve_home_path;

/// The program name, used in help and completion scripts: the executable's
/// name, not this crate's.
pub const APP_NAME: &str = "watch-tower";
const OPEN_COMMAND: &str = "open";
/// The hidden option that a desktop entry and Watch Tower's own child
/// processes use to give the [`Role`].
const ROLE_OPTION: &str = "--role";
const ABOUT: &str = "A desktop viewer for tailing and searching log files.";
const AFTER_HELP: &str = "Set WATCH_TOWER_LOG to a level such as debug, or to target=level directives such as \
                          watch_tower_ipc=trace,debug, to log from the start of a run whatever level is configured. \
                          Settings > Diagnostics shows where the log is written.";

const STYLES: Styles = Styles::styled();
const HELP_TEMPLATE: &str = r"
{before-help}{name} {version}: {author-with-newline}
{about-with-newline}
{usage-heading} {usage}

{all-args}{after-help}
";

/// The role of this process, and how it relates to whatever started it.
///
/// The hidden `--role` option gives the roles that a desktop entry or a parent
/// process chooses. The two client roles come from `--wait` and its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Role {
    /// A client: hand the files to the server, starting one if there is none,
    /// and return once they are open.
    #[value(skip)]
    Client,
    /// A client that returns when the files' tabs are closed. Without files,
    /// when the new window is closed.
    #[value(skip)]
    WaitingClient,
    /// Started by the desktop entry: like [`Role::Client`], but if no server
    /// is running, this process becomes the server, since desktops may track
    /// the process they start.
    Desktop,
    /// The server, started by a client in the background. It gets its files
    /// from clients.
    Server,
    /// A window of its own that no client finds, for when the server can't be
    /// used.
    Standalone,
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Client => "client",
            Self::WaitingClient => "waiting client",
            Self::Desktop => "desktop",
            Self::Server => "server",
            Self::Standalone => "standalone",
        })
    }
}

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Open these files (made absolute) in tabs. A folder stands for the
    /// files directly in it.
    Open {
        /// The files and folders to open, in order.
        files: Vec<PathBuf>,
        /// Patterns for the names of the files to open from folders. A file
        /// matches if any of them does; none opens every file.
        filters: Vec<NameFilter>,
        /// The role of this process.
        role: Role,
        /// Open a new window instead of using the current one.
        new_window: bool,
    },
    /// Write a completion script for `shell` to `output`, or to stdout.
    Completions {
        /// The shell to write the completion script for.
        shell: Shell,
        /// The file to write to; `None` writes to stdout.
        output: Option<PathBuf>,
    },
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open {
                files,
                filters,
                role,
                new_window,
            } => {
                write!(f, "open {} files as {role}", files.len())?;
                if *new_window {
                    f.write_str(" in a new window")?;
                }

                for filter in filters {
                    write!(f, " matching {filter}")?;
                }

                for file in files {
                    write!(f, "; {}", file.display())?;
                }

                Ok(())
            }
            Self::Completions { shell, output } => match output {
                Some(output) => write!(f, "write {shell} completions to {}", output.display()),
                None => write!(f, "write {shell} completions to stdout"),
            },
        }
    }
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
        Subcommands::Open(args) => {
            let role = match (args.role, args.wait) {
                (Some(role), _) => role,
                (None, true) => Role::WaitingClient,
                (None, false) => Role::Client,
            };

            if role == Role::Server && (!args.files.is_empty() || args.new_window) {
                return Err(Cli::command().error(
                    ErrorKind::ArgumentConflict,
                    "the server role takes no files and no --new-window",
                ))
                .context(ParseSnafu);
            }

            Ok(Command::Open {
                role,
                new_window: args.new_window,
                filters: [args.filters, args.regex_filters].concat(),
                files: args.files.into_iter().map(absolute).collect(),
            })
        }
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

/// The definition of the command line, for generating documentation.
#[must_use]
pub fn command() -> clap::Command {
    let mut command = Cli::command();
    command.build();
    command
}

/// Expands a leading `~` the shell left alone, as in a quoted `"~/app.log"`,
/// and makes the path absolute, as the server has another working directory.
fn absolute(path: PathBuf) -> PathBuf {
    let path = resolve_home_path(&path).unwrap_or(path);
    std::path::absolute(&path).unwrap_or(path)
}

/// The arguments that start [`Role::Server`], without the program name.
#[must_use]
pub fn server_args() -> Vec<OsString> {
    role_args(Role::Server).collect()
}

/// The arguments that open `files` in [`Role::Standalone`], without the
/// program name.
#[must_use]
pub fn standalone_args(files: &[PathBuf]) -> Vec<OsString> {
    role_args(Role::Standalone)
        .chain(std::iter::once(OsString::from("--")))
        .chain(files.iter().map(OsString::from))
        .collect()
}

/// `open --role <role>`, with the role's name as clap knows it.
fn role_args(role: Role) -> impl Iterator<Item = OsString> {
    let name = role
        .to_possible_value()
        .map_or_default(|value| OsString::from(value.get_name()));

    [OsString::from(OPEN_COMMAND), OsString::from(ROLE_OPTION), name].into_iter()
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

#[derive(Args, Debug, Clone, PartialEq, Eq)]
struct OpenArgs {
    #[arg(
        help = "Files to open in tabs, in the current window of the running Watch Tower. A folder opens the files directly in it.",
        value_name = "FILE"
    )]
    files: Vec<PathBuf>,
    #[arg(
        short = 'n',
        long = "new-window",
        help = "Open the files in a new window instead."
    )]
    new_window: bool,
    #[arg(
        short = 'f',
        long = "filter",
        value_name = "PATTERN",
        value_parser = NameFilter::glob,
        help = "Open only the files in folders whose names match, as in '*.log'. Can be given more than once."
    )]
    filters: Vec<NameFilter>,
    #[arg(
        long = "filter-regex",
        value_name = "REGEX",
        value_parser = NameFilter::regex,
        help = "Like --filter, with a regular expression that matches anywhere in the name, as in '\\.log(\\.\\d+)?$'."
    )]
    regex_filters: Vec<NameFilter>,
    #[arg(
        short = 'w',
        long = "wait",
        conflicts_with = "role",
        help = "Wait until the files' tabs are closed instead of returning at once. Without files, wait for the new window."
    )]
    wait: bool,
    #[arg(long = "role", value_enum, hide = true)]
    role: Option<Role>,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
enum Subcommands {
    #[command(
        name = OPEN_COMMAND,
        long_flag = "open",
        about = "Open files in Watch Tower, in the current window if it is running."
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
    after_help = AFTER_HELP,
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
    use std::collections::BTreeSet;

    const COMMAND_LINE_DOC: &str = include_str!("../../../docs/command-line.md");

    fn visible_flags() -> BTreeSet<String> {
        let cli = command();
        let mut flags = BTreeSet::new();
        for command in std::iter::once(&cli).chain(cli.get_subcommands()) {
            flags.extend(command.get_long_flag().map(|long| format!("--{long}")));
            for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
                flags.extend(arg.get_short().map(|short| format!("-{short}")));
                flags.extend(arg.get_long().map(|long| format!("--{long}")));
            }
        }

        flags
    }

    #[test]
    fn the_command_line_doc_lists_every_flag() {
        let flags: BTreeSet<_> = COMMAND_LINE_DOC
            .split('`')
            .skip(1)
            .step_by(2)
            .flat_map(str::split_whitespace)
            .filter(|word| word.starts_with('-'))
            .map(str::to_owned)
            .collect();

        assert_eq!(flags, visible_flags());
    }

    fn open(files: &[&str], role: Role, new_window: bool) -> Command {
        Command::Open {
            files: files
                .iter()
                .map(|file| std::path::absolute(file).unwrap())
                .collect(),
            filters: Vec::new(),
            role,
            new_window,
        }
    }

    #[test]
    fn a_leading_tilde_is_the_home_directory() {
        let home = std::env::home_dir().unwrap();
        let Command::Open { files, .. } = parse(["watch-tower", "~/app.log", "a/~/b.log"]).unwrap() else {
            panic!("not open");
        };

        assert_eq!(
            files,
            vec![home.join("app.log"), std::path::absolute("a/~/b.log").unwrap()]
        );
    }

    #[test]
    fn files_are_handed_on_by_default_and_with_the_open_command() {
        let expected = open(&["app.log", "/var/log/b.log"], Role::Client, false);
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
            open(&[], Role::Client, false)
        );
    }

    #[rstest]
    #[case(&["watch-tower", "--new-window", "app.log"])]
    #[case(&["watch-tower", "-n", "app.log"])]
    #[case(&["watch-tower", "open", "app.log", "-n"])]
    fn a_new_window_is_opened_when_asked(#[case] args: &[&str]) {
        assert_eq!(parse(args).unwrap(), open(&["app.log"], Role::Client, true));
    }

    #[rstest]
    #[case(&["watch-tower", "--wait", "app.log"])]
    #[case(&["watch-tower", "-w", "app.log"])]
    #[case(&["watch-tower", "app.log", "--wait"])]
    #[case(&["watch-tower", "open", "--wait", "app.log"])]
    fn the_window_is_waited_for_when_asked(#[case] args: &[&str]) {
        assert_eq!(
            parse(args).unwrap(),
            open(&["app.log"], Role::WaitingClient, false)
        );
    }

    #[test]
    fn filters_are_kept_apart_from_the_files() {
        let args = [
            "watch-tower",
            "logs",
            "--filter",
            "*.log",
            "-f",
            "*.{txt,out}",
            "--filter-regex",
            r"\d$",
        ];

        let Command::Open { files, filters, .. } = parse(args).unwrap() else {
            panic!("not open");
        };

        assert_eq!(files, [std::path::absolute("logs").unwrap()]);
        assert_eq!(
            filters,
            [
                NameFilter::glob("*.log").unwrap(),
                NameFilter::glob("*.{txt,out}").unwrap(),
                NameFilter::regex(r"\d$").unwrap(),
            ]
        );
    }

    #[rstest]
    #[case("--filter", "[a")]
    #[case("--filter-regex", "(a")]
    fn an_invalid_filter_is_an_error(#[case] option: &str, #[case] pattern: &str) {
        assert!(matches!(
            parse(["watch-tower", "logs", option, pattern]),
            Err(CliError::Parse { .. })
        ));
    }

    #[test]
    fn the_hidden_roles_parse() {
        assert_eq!(
            parse(["watch-tower", "--role", "desktop", "app.log"]).unwrap(),
            open(&["app.log"], Role::Desktop, false)
        );

        let args = std::iter::once(OsString::from(APP_NAME)).chain(server_args());
        assert_eq!(parse(args).unwrap(), open(&[], Role::Server, false));
    }

    #[rstest]
    #[case(&["watch-tower", "--wait", "--role", "server"])]
    #[case(&["watch-tower", "--wait", "--role", "desktop", "a.log"])]
    #[case(&["watch-tower", "--role", "standalone", "--role", "server"])]
    #[case(&["watch-tower", "--role", "client", "a.log"])]
    #[case(&["watch-tower", "--role", "waiting-client", "a.log"])]
    #[case(&["watch-tower", "--role", "server", "a.log"])]
    #[case(&["watch-tower", "--role", "server", "-n"])]
    fn two_roles_are_an_error(#[case] args: &[&str]) {
        assert!(matches!(parse(args), Err(CliError::Parse { .. })));
    }

    #[test]
    fn standalone_arguments_open_the_same_files() {
        let files = vec![std::path::absolute("app.log").unwrap(), PathBuf::from("--wait")];
        let args = std::iter::once(OsString::from(APP_NAME)).chain(standalone_args(&files[..1]));
        assert_eq!(
            parse(args).unwrap(),
            Command::Open {
                files: files[..1].to_vec(),
                filters: Vec::new(),
                role: Role::Standalone,
                new_window: false,
            }
        );

        let args = std::iter::once(OsString::from(APP_NAME)).chain(standalone_args(&files));
        assert!(
            matches!(parse(args), Ok(Command::Open { files, role: Role::Standalone, .. }) if files.len() == 2),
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
