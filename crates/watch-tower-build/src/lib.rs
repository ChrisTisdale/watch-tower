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

//! Helpers for the build scripts of the workspace's crates.
//!
//! Resources such as translation catalogs and themes are compiled into the
//! binary: a build script lists the files in a folder and writes a `static`
//! table of each file's stem and contents, read with `include_str!`, into
//! `OUT_DIR`. The crate then `include!`s that file.
//!
//! The build script also prints `cargo:rerun-if-changed` for each folder it
//! reads; Cargo then scans the folder, so added, removed and changed files
//! all rebuild the table.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

/// The path in the environment variable `name`, such as `OUT_DIR` or
/// `CARGO_MANIFEST_DIR`.
///
/// # Errors
///
/// Fails when the variable is not set.
pub fn env_path(name: &str) -> io::Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other(format!("{name} is not set")))
}

/// The files in `source` with `extension`, sorted so the output is stable.
///
/// # Errors
///
/// Fails when the folder or one of its entries can't be read.
pub fn resource_files(source: &Path, extension: &str) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(source)? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|value| value == extension) {
            files.push(path);
        }
    }

    files.sort();
    Ok(files)
}

/// Rust source for a `pub static` slice named `name`, documented with
/// `doc`, of each file's stem and its contents read with `include_str!`.
///
/// # Errors
///
/// Fails when a file's name or path is not UTF-8.
pub fn resource_table(name: &str, doc: &str, files: &[PathBuf]) -> io::Result<String> {
    let mut table = format!("/// {doc}\npub static {name}: &[(&str, &str)] = &[\n");
    for path in files {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| io::Error::other(format!("{} has no UTF-8 name", path.display())))?;

        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other(format!("{} is not UTF-8", path.display())))?;

        writeln!(table, "    ({stem:?}, include_str!({path:?})),").map_err(io::Error::other)?;
    }

    table.push_str("];\n");
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_matching_files_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["b.ftl", "a.ftl", "c.json"] {
            std::fs::write(tmp.path().join(name), "x").unwrap();
        }

        std::fs::create_dir(tmp.path().join("d.ftl")).unwrap();
        let files = resource_files(tmp.path(), "ftl").unwrap();
        assert_eq!(files, [tmp.path().join("a.ftl"), tmp.path().join("b.ftl")]);
    }

    #[test]
    fn missing_folder_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(resource_files(&tmp.path().join("missing"), "ftl").is_err());
    }

    #[test]
    fn writes_a_documented_table_of_stems_and_includes() {
        let files = [PathBuf::from("/res/en-US.ftl"), PathBuf::from("/res/de.ftl")];
        let table = resource_table("CATALOGS", "Catalogs.", &files).unwrap();
        assert_eq!(
            table,
            "/// Catalogs.\npub static CATALOGS: &[(&str, &str)] = &[\n    \
             (\"en-US\", include_str!(\"/res/en-US.ftl\")),\n    \
             (\"de\", include_str!(\"/res/de.ftl\")),\n];\n"
        );
    }

    #[test]
    fn empty_table_is_valid() {
        assert_eq!(
            resource_table("THEMES", "Themes.", &[]).unwrap(),
            "/// Themes.\npub static THEMES: &[(&str, &str)] = &[\n];\n"
        );
    }
}
