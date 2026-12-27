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

//! On Windows, embeds the application icon in the executable. Also makes the
//! linker's output reproducible in release builds.

use std::path::Path;
use watch_tower_build::env_path;

fn main() -> std::io::Result<()> {
    link_reproducibly();
    embed_windows_icon(&env_path("CARGO_MANIFEST_DIR")?)
}

fn link_reproducibly() {
    if !std::env::var("PROFILE").is_ok_and(|profile| profile == "release") {
        return;
    }

    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        // The debug map holds the build folder's path, which would change the
        // executable's UUID.
        println!("cargo:rustc-link-arg-bins=-Wl,-S");
    } else if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        // Replaces the timestamps in the executable with a hash of its contents.
        println!("cargo:rustc-link-arg-bins=/Brepro");
    }
}

fn embed_windows_icon(manifest: &Path) -> std::io::Result<()> {
    let icons = manifest.join("../resources/icons");
    println!(
        "cargo:rerun-if-changed={}",
        icons.join("watch-tower.ico").display()
    );

    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_resource::compile(icons.join("watch-tower.rc"), embed_resource::NONE)
            .manifest_optional()
            .map_err(|err| std::io::Error::other(format!("Windows icon resource: {err}")))?;
    }

    Ok(())
}
