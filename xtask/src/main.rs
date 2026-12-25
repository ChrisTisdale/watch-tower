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

mod dev_profile;
mod icons;
mod licenses;
mod man;
mod schema;

use clap::{Parser, Subcommand};
use snafu::{ResultExt, Snafu};

const WORKSPACE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

#[derive(Debug, Parser)]
#[command(bin_name = "cargo xtask", about = "Workspace tasks for Watch Tower.")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Delete the config and state folders of the editors' run and debug commands.
    ClearDevProfile,
    /// Render the application icons.
    Icons,
    /// Collect the licenses of the dependencies.
    Licenses {
        /// Fail if the collected licenses are out of date, without writing.
        #[arg(long)]
        check: bool,
    },
    /// Generate the man page.
    Man {
        /// Fail if the man page is out of date, without writing.
        #[arg(long)]
        check: bool,
    },
    /// Generate the JSON schema of the configuration file.
    Schema {
        /// Fail if the schema is out of date, without writing.
        #[arg(long)]
        check: bool,
    },
}

#[derive(Debug, Snafu)]
enum XtaskError {
    #[snafu(display("Failed to clear the dev profile"))]
    ClearDevProfile {
        source: dev_profile::DevProfileError,
    },
    #[snafu(display("Failed to render the icons"))]
    Icons { source: icons::IconError },
    #[snafu(display("Failed to collect the licenses"))]
    Licenses { source: licenses::LicenseError },
    #[snafu(display("Failed to generate the man page"))]
    Man { source: man::ManError },
    #[snafu(display("Failed to generate the configuration schema"))]
    Schema { source: schema::SchemaError },
}

#[snafu::report]
fn main() -> Result<(), XtaskError> {
    match Cli::parse().task {
        Task::ClearDevProfile => dev_profile::clear().context(ClearDevProfileSnafu),
        Task::Icons => icons::run().context(IconsSnafu),
        Task::Licenses { check } => licenses::run(check).context(LicensesSnafu),
        Task::Man { check } => man::run(check).context(ManSnafu),
        Task::Schema { check } => schema::run(check).context(SchemaSnafu),
    }
}
