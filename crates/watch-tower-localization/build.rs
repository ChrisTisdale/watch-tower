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

//! Compiles the translation catalogs in `locales/` into the crate.

use watch_tower_build::{env_path, resource_files, resource_table};

fn main() -> std::io::Result<()> {
    let locales = env_path("CARGO_MANIFEST_DIR")?.join("locales");
    println!("cargo:rerun-if-changed={}", locales.display());
    let table = resource_table(
        "CATALOGS",
        "Translation catalogs: locale ID and Fluent source.",
        &resource_files(&locales, "ftl")?,
    )?;

    std::fs::write(env_path("OUT_DIR")?.join("catalogs.rs"), table)
}
