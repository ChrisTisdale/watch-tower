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

//! The man page: flags and commands come from the command line's definition,
//! everything else from the tables below.

use crate::WORKSPACE_ROOT;
use clap::{Arg, ArgAction, Command};
use clap_mangen::Man;
use roff::{Inline, Roff, bold, italic, roman};
use snafu::{ResultExt, Snafu, ensure};
use std::fs;
use std::path::{Path, PathBuf};
use watch_tower_cli::APP_NAME;

const OUTPUT: &str = "resources/man/watch-tower.1";

/// Shown at the bottom of the page. Change it when the text changes.
const DATE: &str = "2026-12-28";

const SUMMARY: &str = "view, tail and search log files";

// In the text below, `backticks` are bold and *asterisks* are italic.

const DESCRIPTION: &[&str] = &[
    "`watch-tower` opens each *FILE* in a tab of the current window, starting Watch Tower in the background if it is \
     not already running. It returns once the files are open, unless `--wait` is given.",
    "A folder given as *FILE* opens the files directly in it, except hidden ones. `--filter` and `--filter-regex` choose \
     among them by name, ignoring case. If the folders have more than 100 files, none are opened.",
    "Standard input is not read. Output from another program must be saved to a file before it can be opened.",
    "A *FILE* with the same name as a command can be opened with `open`, as in `watch-tower open completions`.",
];

const ENVIRONMENT: &[(&str, &str)] = &[
    (
        "`WATCH_TOWER_CONFIG_DIR`",
        "Directory containing *config.toml*.",
    ),
    (
        "`WATCH_TOWER_STATE_DIR`",
        "Directory for logs and the saved session.",
    ),
    (
        "`WATCH_TOWER_LOG`",
        "Level of Watch Tower's own logging, such as `debug`, or a list of directives, such as \
         `watch_tower_ipc=trace,debug`. Overrides the level in *config.toml*. Has no effect on an instance that is \
         already running.",
    ),
    (
        "`XDG_CONFIG_HOME`, `XDG_STATE_HOME`",
        "Base directories for configuration and state, used when the variables above are not set. Also respected on \
         macOS.",
    ),
    (
        "`SHELL`",
        "Shell to generate completions for when `completions` is given no *SHELL*.",
    ),
    (
        "`WAYLAND_DISPLAY`, `DISPLAY`",
        "Display to open windows on. One of them must be set on Linux.",
    ),
];

const FILES: &[(&str, &str)] = &[
    (
        "*~/.config/watch-tower/config.toml*",
        "Configuration file. Optional; defaults are used for anything not set.",
    ),
    (
        "*~/.local/state/watch-tower/*",
        "Saved session, with Watch Tower's own logs in *logs*. The logs may contain the paths of opened files.",
    ),
    (
        "*~/Library/Application Support/watch-tower/*",
        "Location of both on macOS.",
    ),
];

const EXIT_STATUS: &[(&str, &str)] = &[
    ("`0`", "Success."),
    (
        "`1`",
        "An error occurred, such as no display being available, no matching files or too many in a folder, or Watch \
         Tower exiting unexpectedly during `--wait`.",
    ),
    ("`2`", "Invalid arguments."),
];

const EXAMPLES: &[(&str, &str)] = &[
    (
        "Open two logs in the current window:",
        "watch-tower app.log /var/log/syslog",
    ),
    (
        "Open the logs in a folder:",
        "watch-tower /var/log/my-app --filter '*.log'",
    ),
    (
        "View a build log and delete it when its tab is closed:",
        "watch-tower --wait build.log && rm build.log",
    ),
    (
        "Install completions for fish:",
        "watch-tower completions fish -o ~/.config/fish/completions/watch-tower.fish",
    ),
    (
        "Run with debug logging:",
        "WATCH_TOWER_LOG=debug watch-tower app.log",
    ),
];

const SEE_ALSO: &[&str] = &[
    "`less`(1), `tail`(1)",
    "Configuration and keyboard shortcuts: https://github.com/ChrisTisdale/watch-tower/tree/main/docs",
];

const BUGS: &[&str] = &["Report bugs at https://github.com/ChrisTisdale/watch-tower/issues"];

#[derive(Debug, Snafu)]
pub enum ManError {
    #[snafu(display("Failed to render the man page"))]
    Render { source: std::io::Error },
    #[snafu(display("Failed to read {}", path.display()))]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("Failed to write {}", path.display()))]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("{OUTPUT} is out of date; run `cargo xtask man`"))]
    OutOfDate,
}

type Result<T, E = ManError> = std::result::Result<T, E>;

pub fn run(check: bool) -> Result<()> {
    write_page(Path::new(WORKSPACE_ROOT), check)
}

fn write_page(root: &Path, check: bool) -> Result<()> {
    let path = root.join(OUTPUT);
    let page = render(&watch_tower_cli::command()).context(RenderSnafu)?;
    if check {
        let written = fs::read(&path).with_context(|_| ReadSnafu { path: &path })?;
        ensure!(written == page, OutOfDateSnafu);
        return Ok(());
    }

    fs::write(&path, page).with_context(|_| WriteSnafu { path })
}

fn render(command: &Command) -> std::io::Result<Vec<u8>> {
    let mut page = b".\\\" Generated by `cargo xtask man`; edit xtask/src/man.rs instead.\n".to_vec();
    let man = Man::new(for_mangen(command.clone()))
        .title(APP_NAME.to_uppercase())
        .date(DATE)
        .source("Watch Tower")
        .manual("General Commands Manual");

    man.render_title(&mut page)?;
    man.render_name_section(&mut page)?;
    synopsis(command).to_writer(&mut page)?;
    paragraphs("DESCRIPTION", DESCRIPTION).to_writer(&mut page)?;
    man.render_options_section(&mut page)?;
    commands(command).to_writer(&mut page)?;
    definitions("ENVIRONMENT", ENVIRONMENT).to_writer(&mut page)?;
    definitions("FILES", FILES).to_writer(&mut page)?;
    definitions("EXIT STATUS", EXIT_STATUS).to_writer(&mut page)?;
    examples().to_writer(&mut page)?;
    paragraphs("SEE ALSO", SEE_ALSO).to_writer(&mut page)?;
    paragraphs("BUGS", BUGS).to_writer(&mut page)?;
    Ok(page)
}

/// The one-line summary replaces the sentence `--help` shows, and the
/// description covers the files.
fn for_mangen(command: Command) -> Command {
    command.about(SUMMARY).mut_args(|argument| {
        let hidden = argument.is_hide_set() || argument.is_positional();
        argument.hide(hidden)
    })
}

fn inline(text: &str) -> Vec<Inline> {
    text.split_inclusive(['`', '*'])
        .scan(None, |open, part| {
            let content = part.trim_end_matches(['`', '*']);
            let styled = match *open {
                Some('`') => bold(content),
                Some(_) => italic(content),
                None => roman(content),
            };

            *open = match *open {
                Some(_) => None,
                None => part.chars().last().filter(|end| matches!(end, '`' | '*')),
            };

            Some(styled)
        })
        .collect()
}

fn section(title: &str) -> Roff {
    let mut section = Roff::new();
    section.control("SH", [title]);
    section
}

fn paragraphs(title: &str, paragraphs: &[&str]) -> Roff {
    let mut section = section(title);
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if index > 0 {
            section.control("PP", []);
        }

        section.text(inline(paragraph));
    }

    section
}

fn definitions(title: &str, definitions: &[(&str, &str)]) -> Roff {
    let mut section = section(title);
    for (term, meaning) in definitions {
        section
            .control("TP", [])
            .text(inline(term))
            .text(inline(meaning));
    }

    section
}

fn examples() -> Roff {
    let mut section = section("EXAMPLES");
    for (index, (purpose, command)) in EXAMPLES.iter().enumerate() {
        if index > 0 {
            section.control("PP", []);
        }

        section
            .text([roman(*purpose)])
            .control("RS", ["4"])
            .text([bold(*command)])
            .control("RE", []);
    }

    section
}

fn synopsis(command: &Command) -> Roff {
    let mut section = section("SYNOPSIS");
    section.text(usage(APP_NAME, command));
    for subcommand in command.get_subcommands() {
        section.control("br", []).text(usage(
            &format!("{APP_NAME} {}", subcommand.get_name()),
            subcommand,
        ));
    }

    section
}

fn usage(name: &str, command: &Command) -> Vec<Inline> {
    let mut usage = vec![bold(name)];
    if command.get_arguments().any(|argument| {
        !argument.is_positional()
            && !argument.is_hide_set()
            && !matches!(argument.get_id().as_str(), "help" | "version")
    }) {
        usage.push(roman(" [OPTIONS]"));
    }

    for positional in command.get_positionals() {
        let end = if matches!(positional.get_action(), ArgAction::Append) {
            "]..."
        } else {
            "]"
        };

        usage.extend([roman(" ["), italic(value_name(positional)), roman(end)]);
    }

    usage
}

fn commands(command: &Command) -> Roff {
    let mut section = section("COMMANDS");
    for subcommand in command.get_subcommands() {
        let mut names = vec![bold(subcommand.get_name())];
        if let Some(long) = subcommand.get_long_flag() {
            names.extend([roman(", "), bold(format!("--{long}"))]);
        }

        section.control("TP", []).text(names);
        if let Some(about) = subcommand.get_about() {
            section.text([roman(about.to_string())]);
        }

        let own_arguments: Vec<_> = subcommand
            .get_arguments()
            .filter(|argument| !argument.is_hide_set() && !is_shared(command, argument))
            .collect();

        if own_arguments.is_empty() {
            continue;
        }

        section.control("RS", []);
        for argument in own_arguments {
            section
                .control("TP", [])
                .text(argument_name(argument))
                .text([roman(argument_help(argument))]);
        }

        section.control("RE", []);
    }

    section
}

fn is_shared(command: &Command, argument: &Arg) -> bool {
    command
        .get_arguments()
        .any(|shared| shared.get_id() == argument.get_id())
}

fn argument_name(argument: &Arg) -> Vec<Inline> {
    if argument.is_positional() {
        return vec![italic(value_name(argument))];
    }

    let mut name = Vec::new();
    if let Some(short) = argument.get_short() {
        name.extend([bold(format!("-{short}")), roman(", ")]);
    }

    if let Some(long) = argument.get_long() {
        name.push(bold(format!("--{long}")));
    }

    if argument.get_action().takes_values() {
        name.extend([roman(" "), italic(value_name(argument))]);
    }

    name
}

fn value_name(argument: &Arg) -> String {
    argument
        .get_value_names()
        .and_then(|names| names.first())
        .map_or_default(ToString::to_string)
}

fn argument_help(argument: &Arg) -> String {
    let help = argument.get_help().map_or_default(ToString::to_string);
    let values: Vec<_> = argument
        .get_possible_values()
        .iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| value.get_name().to_owned())
        .collect();

    if values.is_empty() {
        help
    } else {
        format!("{help} One of {}.", values.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_page_is_up_to_date_until_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(OUTPUT);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_page(tmp.path(), false).unwrap();
        write_page(tmp.path(), true).unwrap();
        fs::write(path, "").unwrap();
        assert!(matches!(
            write_page(tmp.path(), true),
            Err(ManError::OutOfDate)
        ));
    }

    #[test]
    fn hidden_options_are_left_out() {
        let page = String::from_utf8(render(&watch_tower_cli::command()).unwrap()).unwrap();
        assert!(page.contains("wait"), "{page}");
        assert!(!page.contains("role"), "{page}");
    }

    #[test]
    fn the_synopsis_shows_which_commands_take_options() {
        let command = watch_tower_cli::command();
        let takes_options = |command: &Command| usage(APP_NAME, command).contains(&roman(" [OPTIONS]"));
        assert!(takes_options(&command));
        let commands: Vec<_> = command
            .get_subcommands()
            .filter(|command| takes_options(command))
            .map(Command::get_name)
            .collect();

        assert_eq!(commands, ["open", "completions"]);
    }

    #[test]
    fn marked_text_is_bold_or_italic() {
        assert_eq!(
            inline("`--wait` for *FILE* to close"),
            [
                roman(""),
                bold("--wait"),
                roman(" for "),
                italic("FILE"),
                roman(" to close")
            ]
        );
    }
}
