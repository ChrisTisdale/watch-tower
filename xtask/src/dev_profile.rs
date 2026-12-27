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

use crate::WORKSPACE_ROOT;
use snafu::{ResultExt, Snafu};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Snafu)]
pub enum DevProfileError {
    #[snafu(display("Failed to delete {}", path.display()))]
    Delete {
        path: PathBuf,
        source: std::io::Error,
    },
}

type Result<T, E = DevProfileError> = std::result::Result<T, E>;

const DEV_PROFILE: &str = "target/dev-profile";

pub fn clear() -> Result<()> {
    clear_in(&Path::new(WORKSPACE_ROOT).join(DEV_PROFILE))
}

fn clear_in(profile: &Path) -> Result<()> {
    for name in ["config", "state"] {
        let path = profile.join(name);
        match fs::remove_dir_all(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            result => result.with_context(|_| DeleteSnafu { path: &path })?,
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_config_and_state_and_accepts_missing_folders() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let other = dir.path().join("other");
        fs::create_dir_all(state.join("nested")).unwrap();
        fs::create_dir(&other).unwrap();

        clear_in(dir.path()).unwrap();

        assert!(!state.exists());
        assert!(other.exists());
    }
}
