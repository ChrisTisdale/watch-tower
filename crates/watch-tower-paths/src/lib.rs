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

//! Paths given by the user, in the configuration or on the command line:
//! expanding `~` and making them absolute, and creating private directories.

mod error;

pub use error::ResolveError;
use error::{CanonicalizeSnafu, HomeDirectorySnafu, StripPrefixSnafu};
use snafu::ResultExt;
use std::env;
use std::path::{Path, PathBuf};
use tracing::{debug, trace, warn};

/// Expands a leading `~` to the home directory and canonicalizes the result.
///
/// # Errors
/// Fails when the home directory is unknown or the path can't be canonicalized.
pub fn resolve_path(path: &Path) -> Result<PathBuf, ResolveError> {
    trace!(path = %path.display(), "Resolving filesystem path");
    if !path.starts_with("~") {
        let path = path
            .canonicalize()
            .inspect_err(|err| warn!(path = %path.display(), error = %err, "Failed to canonicalize path"))
            .with_context(|_| CanonicalizeSnafu { path })?;

        debug!(path = %path.display(), "Direct path canonicalized successfully");
        return Ok(path);
    }

    let home_dir = env::home_dir().ok_or_else(|| {
        warn!(path = %path.display(), "Unable to determine user home directory");
        HomeDirectorySnafu { path }.build()
    })?;

    let path = path
        .strip_prefix("~")
        .with_context(|_| StripPrefixSnafu { prefix: "~", path })?;

    let resolved_path = home_dir.join(path);
    let canonical = resolved_path
        .canonicalize()
        .inspect_err(
            |err| warn!(path = %resolved_path.display(), error = %err, "Failed to canonicalize home-relative path"),
        )
        .with_context(|_| CanonicalizeSnafu {
            path: &resolved_path,
        })?;

    debug!(path = %canonical.display(), "Home-relative path canonicalized successfully");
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

    let home_dir = env::home_dir().ok_or_else(|| {
        warn!(path = %path.display(), "Unable to determine user home directory");
        HomeDirectorySnafu { path }.build()
    })?;

    let path = path
        .strip_prefix("~")
        .with_context(|_| StripPrefixSnafu { prefix: "~", path })?;

    let resolved_path = home_dir.join(path);
    debug!(path = %resolved_path.display(), "Resolved home-relative path");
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

#[cfg(test)]
mod tests {
    use super::*;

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
