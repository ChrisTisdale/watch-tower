/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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

//! Paths given by the user, in the configuration or on the command line:
//! expanding `~` and making them absolute, creating private directories, and replacing files safely.

mod error;
pub mod folders;

pub use error::ResolveError;
use error::{CanonicalizeSnafu, HomeDirectorySnafu, StripPrefixSnafu};
use snafu::ResultExt;
use std::env;
use std::path::{Path, PathBuf};
use tracing::{trace, warn};

/// Expands a leading `~` to the home directory and canonicalizes the result.
///
/// # Errors
/// Fails when the home directory is unknown or the path can't be canonicalized.
pub fn resolve_path(path: &Path) -> Result<PathBuf, ResolveError> {
    trace!(path = %path.display(), "Resolving filesystem path");
    if !path.starts_with("~") {
        let path = path
            .canonicalize()
            .with_context(|_| CanonicalizeSnafu { path })?;

        trace!(path = %path.display(), "Canonicalized the path");
        return Ok(path);
    }

    let home_dir = env::home_dir().ok_or_else(|| HomeDirectorySnafu { path }.build())?;

    let path = path
        .strip_prefix("~")
        .with_context(|_| StripPrefixSnafu { prefix: "~", path })?;

    let resolved_path = home_dir.join(path);
    let canonical = resolved_path
        .canonicalize()
        .with_context(|_| CanonicalizeSnafu {
            path: &resolved_path,
        })?;

    trace!(path = %canonical.display(), "Canonicalized the home-relative path");
    Ok(canonical)
}

/// Expands a leading `~` to the home directory, without canonicalizing.
///
/// # Errors
/// Fails when the home directory is unknown.
pub fn resolve_home_path(path: &Path) -> Result<PathBuf, ResolveError> {
    trace!(path = %path.display(), "Resolving home path without canonicalization");
    if !path.starts_with("~") {
        return Ok(path.to_path_buf());
    }

    let home_dir = env::home_dir().ok_or_else(|| HomeDirectorySnafu { path }.build())?;

    let path = path
        .strip_prefix("~")
        .with_context(|_| StripPrefixSnafu { prefix: "~", path })?;

    let resolved_path = home_dir.join(path);
    trace!(path = %resolved_path.display(), "Expanded the home-relative path");
    Ok(resolved_path)
}

/// Creates `dir` and any missing parents.
///
/// On Unix, directories it creates are readable only by the user (mode `0700`), because the configuration and
/// logs can contain file paths and patterns other local users shouldn't see.
/// Existing directories keep their permissions.
///
/// # Errors
/// Returns the I/O error if a directory can't be created.
pub fn create_private_dir_all(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Writes `content` to a temporary file beside `path`, flushes it to disk, then
/// renames it over `path`.
///
/// An interrupted save, also by a power cut, leaves either the old file or the
/// new one, never a partial file. On Unix the new file gets the permissions of
/// the old one.
///
/// # Errors
/// Returns the I/O error if the file can't be written or replaced.
pub fn write_atomically(path: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);
    let result = (|| {
        let mut file = std::fs::File::create(&tmp_path)?;
        #[cfg(unix)]
        if let Ok(replaced) = std::fs::metadata(path) {
            file.set_permissions(replaced.permissions())?;
        }

        file.write_all(content)?;
        file.sync_all()?;
        std::fs::rename(&tmp_path, path)
    })();

    if result.is_err()
        && let Err(err) = std::fs::remove_file(&tmp_path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        warn!(path = %tmp_path.display(), error = %err, "Couldn't remove a temporary file");
    }

    result
}

/// The path a `file:` URL stands for, or `None` if it is another kind of URL or
/// names another computer.
#[must_use]
pub fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let url = url::Url::parse(url).ok()?;
    if url.scheme() == "file" {
        url.to_file_path().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_replaced_without_leaving_a_temporary_one() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let file = tmp.path().join("state.toml");
        for content in ["first, and longer", "second"] {
            write_atomically(&file, content.as_bytes()).expect("write the file");
            assert_eq!(
                std::fs::read_to_string(&file).expect("read the file"),
                content
            );
        }

        assert_eq!(std::fs::read_dir(tmp.path()).expect("list").count(), 1);
    }

    #[test]
    fn a_failed_save_leaves_no_temporary_file() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let missing = tmp.path().join("missing/state.toml");
        assert!(write_atomically(&missing, b"x").is_err());
        assert!(!tmp.path().join("missing").exists());
    }

    #[cfg(unix)]
    #[test]
    fn file_urls_become_paths() {
        assert_eq!(
            path_from_file_url("file:///var/log/app%20%C3%A9%231.log"),
            Some(PathBuf::from("/var/log/app é#1.log"))
        );
        assert_eq!(path_from_file_url("https://example.com/app.log"), None);
        assert_eq!(path_from_file_url("/var/log/app.log"), None);
    }

    #[test]
    fn private_directories_are_created_with_their_parents() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().join("root");
        let dir = root.join("nested/logs");
        create_private_dir_all(&dir).unwrap();
        assert!(dir.is_dir());
        create_private_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn home_paths_expand_and_other_paths_are_kept() {
        let home = env::home_dir().unwrap();
        assert_eq!(
            resolve_home_path(Path::new("~/logs/app")).unwrap(),
            home.join("logs/app")
        );
        assert_eq!(resolve_home_path(Path::new("~")).unwrap(), home);
        assert_eq!(
            resolve_home_path(Path::new("rel/~/x")).unwrap(),
            PathBuf::from("rel/~/x")
        );
    }

    #[test]
    fn resolving_canonicalizes_and_fails_for_missing_paths() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let dir = tmp.path().join("dir");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(
            resolve_path(&dir.join("../dir")).unwrap(),
            dir.canonicalize().unwrap()
        );
        assert!(resolve_path(&tmp.path().join("missing")).is_err());
    }
}
