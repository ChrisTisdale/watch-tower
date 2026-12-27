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

//! The folders the application keeps its configuration, logs and session state
//! in, from the environment or the platform's defaults.

mod error;

pub use error::DirectoriesError;
use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::LazyLock;
use watch_tower_paths::ResolveError;

const APP_NAME: &str = "watch-tower";

const LOG_SUBDIRECTORY: &str = "logs";

const APP_CONFIG_ENV_VAR: &str = "WATCH_TOWER_CONFIG_DIR";

const APP_STATE_ENV_VAR: &str = "WATCH_TOWER_STATE_DIR";

#[cfg(unix)]
const SYSTEM_CONFIG_ENV_VAR: &str = "XDG_CONFIG_HOME";

#[cfg(target_os = "windows")]
const SYSTEM_CONFIG_ENV_VAR: &str = "APPDATA";

#[cfg(target_os = "macos")]
const DEFAULT_CONFIG_PATH: &str = "~/Library/Application Support/";

#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_CONFIG_PATH: &str = "~/.config/";

#[cfg(target_os = "windows")]
const DEFAULT_CONFIG_PATH: &str = "~\\AppData\\Roaming";

#[cfg(unix)]
const STATE_PATH_ENV_VAR: &str = "XDG_STATE_HOME";

#[cfg(target_os = "windows")]
const STATE_PATH_ENV_VAR: &str = "LOCALAPPDATA";

#[cfg(target_os = "macos")]
const DEFAULT_STATE_PATH: &str = "~/Library/Application Support/";

#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_STATE_PATH: &str = "~/.local/state";

#[cfg(target_os = "windows")]
const DEFAULT_STATE_PATH: &str = "~\\AppData\\Local";

/// The folders the application keeps its files in.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct AppDirectories {
    /// Where the configuration file is read from and saved to.
    pub config_dir: PathBuf,
    /// Where diagnostic log files are written unless the configuration names another folder.
    pub log_dir: PathBuf,
    /// Where session state, such as the window's size and position, is saved.
    pub state_dir: PathBuf,
}

static APP_DIRS: LazyLock<Option<AppDirectories>> = LazyLock::new(|| AppDirectories::load().ok());

/// The application's directories.
///
/// # Errors
/// Returns [`DirectoriesError::HomeDirectory`] when they can't be
/// resolved because the home directory can't be found.
pub fn app_dirs() -> Result<&'static AppDirectories, DirectoriesError> {
    APP_DIRS.as_ref().ok_or(DirectoriesError::HomeDirectory)
}

impl AppDirectories {
    fn load() -> Result<Self, ResolveError> {
        Self::from_env(|var| env::var_os(var))
    }

    fn from_env(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, ResolveError> {
        let system_directory =
            |var: &str, default: &str| absolute_dir(get(var)).unwrap_or_else(|| PathBuf::from(default));

        let app_directory = |app_var: &str, system_var: &str, default: &str| {
            get(app_var).map_or_else(
                || system_directory(system_var, default).join(APP_NAME),
                |dir| override_directory(PathBuf::from(dir)),
            )
        };

        let config_dir = app_directory(
            APP_CONFIG_ENV_VAR,
            SYSTEM_CONFIG_ENV_VAR,
            DEFAULT_CONFIG_PATH,
        );

        let state_dir = app_directory(APP_STATE_ENV_VAR, STATE_PATH_ENV_VAR, DEFAULT_STATE_PATH);
        // Logs go in a `logs` folder the application owns, apart from the
        // configuration, because old logs in it are deleted.
        let log_dir = state_dir.join(LOG_SUBDIRECTORY);
        Ok(Self {
            config_dir: watch_tower_paths::resolve_home_path(&config_dir)?,
            log_dir: watch_tower_paths::resolve_home_path(&log_dir)?,
            state_dir: watch_tower_paths::resolve_home_path(&state_dir)?,
        })
    }
}

fn override_directory(path: PathBuf) -> PathBuf {
    if path.is_absolute() || path.starts_with("~") {
        path
    } else {
        std::path::absolute(&path).unwrap_or(path)
    }
}

/// `value` as a path if it is absolute. The XDG Base Directory specification
/// says relative values must be ignored.
fn absolute_dir(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_directory_override_is_made_absolute() {
        let cwd = env::current_dir().unwrap();
        assert_eq!(override_directory(PathBuf::from("conf")), cwd.join("conf"));
        assert_eq!(
            override_directory(PathBuf::from("~/conf")),
            PathBuf::from("~/conf")
        );

        let absolute = env::temp_dir().join("conf");
        assert_eq!(override_directory(absolute.clone()), absolute);
    }

    #[test]
    fn the_environment_decides_the_directories_in_order() {
        let base = env::temp_dir().join("watch-tower-env");
        let home = env::home_dir().unwrap();
        let lookup = |vars: Vec<(&'static str, OsString)>| {
            move |var: &str| {
                vars.iter()
                    .find(|(name, _)| *name == var)
                    .map(|(_, value)| value.clone())
            }
        };

        let defaults = AppDirectories::from_env(|_| None).unwrap();
        assert!(defaults.config_dir.starts_with(&home), "{defaults:?}");
        assert!(defaults.config_dir.ends_with(APP_NAME));
        assert!(
            defaults
                .log_dir
                .ends_with(PathBuf::from(APP_NAME).join(LOG_SUBDIRECTORY))
        );

        let system = AppDirectories::from_env(lookup(vec![
            (SYSTEM_CONFIG_ENV_VAR, base.join("config").into_os_string()),
            (STATE_PATH_ENV_VAR, base.join("state").into_os_string()),
        ]))
        .unwrap();

        assert_eq!(system.config_dir, base.join("config").join(APP_NAME));
        assert_eq!(system.state_dir, base.join("state").join(APP_NAME));
        assert_eq!(
            system.log_dir,
            base.join("state").join(APP_NAME).join(LOG_SUBDIRECTORY)
        );

        let overridden = AppDirectories::from_env(lookup(vec![
            (APP_CONFIG_ENV_VAR, base.join("mine").into_os_string()),
            (SYSTEM_CONFIG_ENV_VAR, base.join("config").into_os_string()),
            (APP_STATE_ENV_VAR, base.join("my-state").into_os_string()),
            (STATE_PATH_ENV_VAR, base.join("state").into_os_string()),
        ]))
        .unwrap();

        assert_eq!(overridden.config_dir, base.join("mine"));
        assert_eq!(overridden.state_dir, base.join("my-state"));
        assert_eq!(
            overridden.log_dir,
            base.join("my-state").join(LOG_SUBDIRECTORY)
        );

        let relative = AppDirectories::from_env(lookup(vec![(
            SYSTEM_CONFIG_ENV_VAR,
            OsString::from("relative"),
        )]))
        .unwrap();

        assert_eq!(relative.config_dir, defaults.config_dir);

        let home_relative =
            AppDirectories::from_env(lookup(vec![(APP_CONFIG_ENV_VAR, OsString::from("~/wt"))])).unwrap();

        assert_eq!(home_relative.config_dir, home.join("wt"));
    }

    #[test]
    fn relative_base_directories_are_ignored() {
        assert_eq!(absolute_dir(None), None);
        assert_eq!(absolute_dir(Some(OsString::from("relative/state"))), None);
        assert_eq!(absolute_dir(Some(OsString::from("~/state"))), None);
        let absolute = env::temp_dir().join("state");
        assert_eq!(
            absolute_dir(Some(absolute.clone().into_os_string())),
            Some(absolute)
        );
    }
}
