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

//! Compiles the bundled themes in `themes/` at the workspace root into the
//! crate.

use watch_tower_build::{env_path, resource_files, resource_table};

fn main() -> std::io::Result<()> {
    let themes = env_path("CARGO_MANIFEST_DIR")?.join("../../themes");
    println!("cargo:rerun-if-changed={}", themes.display());
    let table = resource_table(
        "THEMES",
        "Theme files: file stem and gpui-kit theme JSON.",
        &resource_files(&themes, "json")?,
    )?;

    std::fs::write(env_path("OUT_DIR")?.join("resources.rs"), table)
}
