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

//! Shell completion scripts.

use crate::error::{CreateOutputSnafu, WriteCompletionsSnafu};
use crate::{APP_NAME, Cli, CliError};
use clap::CommandFactory as _;
use clap_complete::{Generator as _, Shell};
use snafu::ResultExt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use tracing::{debug, error, info};

/// Writes the completion script for `shell` to `output`, or to stdout.
///
/// # Errors
/// Returns an [`CliError`] if the output file cannot be created or
/// the script cannot be written.
pub fn write(shell: Shell, output: Option<&Path>) -> Result<(), CliError> {
    debug!(?output, %shell, "Generating shell completion script");
    if let Some(path) = output {
        let mut file = File::create(path)
            .inspect_err(
                |err| error!(output = %path.display(), error = %err, "Failed to create completion output file"),
            )
            .with_context(|_| CreateOutputSnafu {
                path: path.display().to_string(),
            })?;
        generate(shell, &mut file)?;
    } else {
        generate(shell, &mut std::io::stdout())?;
    }
    info!(%shell, "Shell completions generated successfully");
    Ok(())
}

fn generate(shell: Shell, writer: &mut impl Write) -> Result<(), CliError> {
    let mut command = Cli::command();
    command.set_bin_name(APP_NAME);
    command.build();
    shell
        .try_generate(&command, writer)
        .context(WriteCompletionsSnafu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_script_naming_the_program() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("watchtower.bash");
        write(Shell::Bash, Some(&path)).unwrap();
        let script = std::fs::read_to_string(&path).unwrap();
        assert!(script.contains(APP_NAME), "{script}");
        assert!(script.contains("completions"), "{script}");
        assert!(matches!(
            write(Shell::Bash, Some(&tmp.path().join("missing/dir/out"))),
            Err(CliError::CreateOutput { .. })
        ));
    }
}
