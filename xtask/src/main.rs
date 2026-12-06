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

//! Workspace tasks, run with `cargo xtask <task>`.

mod icons;

use clap::{Parser, Subcommand};
use snafu::{ResultExt, Snafu};

#[derive(Debug, Parser)]
#[command(bin_name = "cargo xtask", about = "Workspace tasks for Watch Tower.")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Render the application icons from resources/icons/watch-tower.svg,
    /// with no external tools.
    Icons,
}

/// Why a task failed.
#[derive(Debug, Snafu)]
enum XtaskError {
    #[snafu(display("Failed to render the icons"))]
    Icons { source: icons::IconError },
}

#[snafu::report]
fn main() -> Result<(), XtaskError> {
    match Cli::parse().task {
        Task::Icons => icons::run().context(IconsSnafu),
    }
}
