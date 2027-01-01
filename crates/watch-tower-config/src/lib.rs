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

//! The configuration file: loading, defaults, validation and saving;
//! and diagnostic logging.

mod appearance_config;
mod config_enum;
mod config_file_version;
mod editor_config;
mod error;
mod highlight_rule_config;
mod locale_config;
mod log_view_config;
mod logging_config;
mod logging_error;
mod recent_files_config;
mod recovery;
#[cfg(feature = "schema")]
mod schema;
mod search_config;
mod shortcuts_config;
mod startup_config;
mod toggle;
mod visitor;
mod windows_config;

use crate::error::{NotBackedUpSnafu, ParseSnafu, ReadSnafu, ResolveSnafu, SerializeSnafu, WriteSnafu};
pub use appearance_config::{AppearanceConfig, ThemeConfig, ThemeSource};
pub use editor_config::EditorConfig;
pub use error::{ConfigError, InvalidValue};

pub use config_file_version::ConfigFileVersion;
pub use highlight_rule_config::{
    HighlightRuleConfig, HighlightScope, MatchOptions, default_highlight_rules, next_highlight_rule_number,
};
pub use locale_config::{LocaleConfig, NumberFormat, SYSTEM_NUMBER_FORMAT};
pub use log_view_config::{
    AnsiMode, DEFAULT_CONTENT_FONT_SIZE, LogViewConfig, MAX_CONTENT_FONT_SIZE, MIN_CONTENT_FONT_SIZE, RowDensity,
};
pub use logging_config::{
    LOG_ENV_VAR, LogSizeLimit, LoggingConfig, LoggingFormat, LoggingLevel, RotationType, TimestampFormat, TracingSpan,
    error_field, finish_logging,
};
pub use logging_error::LoggingError;
pub use recent_files_config::{
    DEFAULT_RECENT_FILES_LIMIT, MAX_RECENT_FILES_LIMIT, MissingRecentFiles, RecentFilesConfig,
};
pub use recovery::UnreadableSetting;
#[cfg(feature = "schema")]
pub use schema::config_schema;
pub use search_config::SearchConfig;
use serde::{Deserialize, Serialize};
pub use shortcuts_config::{ShortcutDisplay, ShortcutsConfig};
use snafu::ResultExt;
pub use startup_config::{SessionRestore, StartupConfig};
use std::path::{Path, PathBuf};
use std::{env, fs};
pub use toggle::Toggle;
use toml::Table;
use tracing::{debug, info, trace, warn};
pub use visitor::StringOrI64Visitor;
use watch_tower_directories::{AppDirectories, app_dirs};
pub use watch_tower_log::set_process_role;
pub use watch_tower_paths::ResolveError;
pub use windows_config::{ConfirmClose, OpenFilesIn, WindowsConfig};

/// The name of the global configuration file in the configuration folder.
pub const GLOBAL_CONFIG_FILE: &str = "config.toml";

/// The name of the alternative configuration file, used when the folder has no `config.toml`.
pub const DEFAULT_CONFIG_FILE: &str = ".watch-tower.toml";

/// The most links followed from the configuration file, as on Linux.
const MAX_LINKS: usize = 40;

/// The contents of a configuration file.
#[derive(Debug, Serialize, Deserialize, Eq, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Config {
    /// The file format version.
    #[serde(default)]
    pub version: ConfigFileVersion,
    /// The display language and number formatting.
    #[serde(flatten, default)]
    pub locale: LocaleConfig,
    /// Diagnostic logging.
    #[serde(default)]
    pub logging: LoggingConfig,
    /// How the window looks.
    #[serde(default)]
    pub appearance: AppearanceConfig,
    /// What the application opens when it starts.
    #[serde(default)]
    pub startup: StartupConfig,
    /// The list of recently opened files.
    #[serde(default)]
    pub recent_files: RecentFilesConfig,
    /// How the main windows behave.
    #[serde(default)]
    pub windows: WindowsConfig,
    /// The text editor files open in.
    #[serde(default)]
    pub editor: EditorConfig,
    /// How file content is shown and followed.
    #[serde(default)]
    pub log_view: LogViewConfig,
    /// How a new tab's search starts.
    #[serde(default)]
    pub search: SearchConfig,
    /// Keyboard shortcuts: how keys are written, and the ones the user changed.
    #[serde(default)]
    pub shortcuts: ShortcutsConfig,
    /// The rules that style matching log rows, in order: the first rule
    /// that matches a row styles it.
    #[serde(default = "default_highlight_rules")]
    pub highlight_rules: Vec<HighlightRuleConfig>,
}

/// Why the configuration file couldn't be used at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoadProblem {
    /// The error, including its causes.
    pub error: String,
    /// The settings that use their default because they couldn't be read. If
    /// there are none, all of them do.
    pub unreadable: Vec<UnreadableSetting>,
    /// The backup of the file, which saving the settings overwrites.
    pub backup: Option<PathBuf>,
}

/// What a configuration file holds.
#[derive(Debug, Default)]
struct LoadedConfig {
    config: Config,
    unreadable: Vec<UnreadableSetting>,
    unknown: Table,
}

/// The loaded configuration, and why the file couldn't be used, if it couldn't.
#[derive(Debug, Default)]
pub struct AppConfig {
    config: Config,
    /// Settings in the file that this version doesn't know, such as those of a
    /// later one. They are saved again.
    unknown: Table,
    load_problem: Option<ConfigLoadProblem>,
    /// Whether the file is still the one that `load_problem` is about, without a
    /// backup, so saving must not replace it.
    only_copy: bool,
}

impl AppConfig {
    /// Loads the configuration, falling back to defaults if it can't be used,
    /// so a bad file never stops the application from starting.
    ///
    /// A setting that can't be read uses its default, and the file is copied to
    /// `<name>.bak`. A file that isn't UTF-8 or valid TOML, or has an unknown
    /// version, is renamed to that. Either replaces an earlier backup. A file
    /// without a backup isn't replaced by saving.
    /// [`Self::load_problem`] reports what happened so it can be shown to the user.
    #[must_use]
    pub fn load_config_or_default() -> Self {
        match app_dirs() {
            Ok(app_directories) => Self::load_or_default_in(app_directories),
            Err(err) => Self {
                load_problem: Some(ConfigLoadProblem {
                    error: snafu::Report::from_error(&err).to_string(),
                    unreadable: Vec::new(),
                    backup: None,
                }),
                only_copy: true,
                ..Self::default()
            },
        }
    }

    fn load_or_default_in(app_directories: &AppDirectories) -> Self {
        let back_up_file = |back_up: fn(&Path, &Path) -> std::io::Result<()>| {
            Config::get_global_config_file(app_directories)
                .ok()
                .flatten()
                .and_then(|file| watch_tower_paths::resolve_path(&file).ok())
                .and_then(|file| Self::back_up(&file, back_up))
        };

        match Config::load(app_directories) {
            Ok(LoadedConfig {
                config,
                unreadable,
                unknown,
            }) => {
                let load_problem = (!unreadable.is_empty()).then(|| {
                    let error = unreadable
                        .iter()
                        .map(|setting| format!("{}: {}", setting.name, setting.error))
                        .collect::<Vec<_>>()
                        .join("\n");

                    warn!(%error, "Couldn't read some settings; using their defaults");
                    ConfigLoadProblem {
                        error,
                        unreadable,
                        backup: back_up_file(|from, to| fs::copy(from, to).map(|_| ())),
                    }
                });

                Self {
                    config,
                    unknown,
                    only_copy: load_problem
                        .as_ref()
                        .is_some_and(|problem| problem.backup.is_none()),
                    load_problem,
                }
            }
            Err(err) => {
                let error = snafu::Report::from_error(&err).to_string();
                let unusable = match &err {
                    ConfigError::Parse { .. } => true,
                    ConfigError::Read { source, .. } => source.kind() == std::io::ErrorKind::InvalidData,
                    _ => false,
                };

                let backup = if unusable {
                    back_up_file(|from, to| fs::rename(from, to))
                } else {
                    None
                };

                warn!(
                    error = error_field(&err),
                    backup = backup
                        .as_ref()
                        .map(|path| tracing::field::display(path.display())),
                    "Couldn't load the configuration; using the defaults"
                );

                Self {
                    only_copy: backup.is_none(),
                    load_problem: Some(ConfigLoadProblem {
                        error,
                        unreadable: Vec::new(),
                        backup,
                    }),
                    ..Self::default()
                }
            }
        }
    }

    fn back_up(file: &Path, back_up: impl FnOnce(&Path, &Path) -> std::io::Result<()>) -> Option<PathBuf> {
        let mut name = file.file_name()?.to_os_string();
        name.push(".bak");
        let target = file.with_file_name(name);
        match back_up(file, &target) {
            Ok(()) => {
                debug!(from = %file.display(), to = %target.display(), "Backed up the configuration file");
                Some(target)
            }
            Err(err) => {
                warn!(
                    path = %file.display(),
                    error = error_field(&err),
                    "Couldn't back up the configuration file; saving settings won't replace it"
                );

                None
            }
        }
    }

    /// Why the configuration file couldn't be used at startup, if it couldn't.
    #[must_use]
    pub const fn load_problem(&self) -> Option<&ConfigLoadProblem> {
        self.load_problem.as_ref()
    }

    /// The configuration.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The appearance settings.
    #[must_use]
    pub const fn appearance(&self) -> &AppearanceConfig {
        &self.config.appearance
    }

    /// The configuration, to change it; [`Self::save_config`] keeps the changes.
    pub const fn config_mut(&mut self) -> &mut Config {
        &mut self.config
    }

    /// Saves the current configuration to the global `config.toml` file.
    ///
    /// # Errors
    /// Returns [`ConfigError`] if the directory cannot be created, serialized, or written,
    /// or the file couldn't be read at startup and has no backup.
    pub fn save_config(&mut self) -> Result<(), ConfigError> {
        self.save_config_in(app_dirs().map_err(|_| ConfigError::HomeDirectory)?)
    }

    /// Saves the configuration in `app_directories`; see [`Self::save_config`].
    ///
    /// # Errors
    /// As [`Self::save_config`].
    pub fn save_config_in(&mut self, app_directories: &AppDirectories) -> Result<(), ConfigError> {
        let resolved_dir =
            watch_tower_paths::resolve_home_path(&app_directories.config_dir).with_context(|_| ResolveSnafu {
                path: &app_directories.config_dir,
            })?;

        watch_tower_paths::create_private_dir_all(&resolved_dir).with_context(|_| WriteSnafu {
            path: &resolved_dir,
        })?;

        let target = Self::resolve_save_target(&resolved_dir).with_context(|_| WriteSnafu {
            path: &resolved_dir,
        })?;

        if self.only_copy && fs::exists(&target).with_context(|_| WriteSnafu { path: &target })? {
            return NotBackedUpSnafu { path: target }.fail();
        }

        self.config.save_with(&self.unknown, &target)?;
        self.only_copy = false;
        Ok(())
    }

    fn resolve_save_target(config_dir: &Path) -> std::io::Result<PathBuf> {
        let global_path = config_dir.join(GLOBAL_CONFIG_FILE);
        if fs::exists(&global_path)? {
            return Ok(global_path);
        }

        let dot_path = config_dir.join(DEFAULT_CONFIG_FILE);
        if fs::exists(&dot_path)? {
            return Ok(dot_path);
        }

        Ok(global_path)
    }

    /// Installs the global logger from the configuration.
    ///
    /// # Errors
    /// Returns [`LoggingError`] if the logger can't be installed, or its log
    /// file can't be opened. In the second case the logger is still installed,
    /// discarding output, so later settings can be applied.
    pub fn setup_logging(&self) -> Result<(), LoggingError> {
        self.config.logging.setup_logger(app_dirs().ok())
    }

    /// The `[logging]` section of the configuration file, or its defaults.
    #[must_use]
    pub fn load_logging_config() -> LoggingConfig {
        app_dirs()
            .ok()
            .and_then(|app_directories| {
                Config::get_global_config_file(app_directories)
                    .ok()
                    .flatten()
            })
            .and_then(|file| watch_tower_paths::resolve_path(&file).ok())
            .and_then(|file| Config::read_config_file(&file).ok())
            .map_or_else(LoggingConfig::default, |loaded| loaded.config.logging)
    }

    /// Applies the current logging settings to the running logger, without
    /// saving them.
    ///
    /// # Errors
    /// Returns [`LoggingError`] if the logger can't be changed.
    pub fn reconfigure_logging(&self) -> Result<(), LoggingError> {
        let app_directories = app_dirs().map_err(|_| LoggingError::NoLogDirectory)?;
        self.config.logging.reconfigure(app_directories)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: ConfigFileVersion::V1,
            locale: LocaleConfig::default(),
            logging: LoggingConfig::default(),
            appearance: AppearanceConfig::default(),
            startup: StartupConfig::default(),
            recent_files: RecentFilesConfig::default(),
            windows: WindowsConfig::default(),
            editor: EditorConfig::default(),
            log_view: LogViewConfig::default(),
            search: SearchConfig::default(),
            shortcuts: ShortcutsConfig::default(),
            highlight_rules: default_highlight_rules(),
        }
    }
}

impl Config {
    fn load(app_directories: &AppDirectories) -> Result<LoadedConfig, ConfigError> {
        let config_file = Self::get_global_config_file(app_directories)?;
        if let Some(config_file) = config_file
            && let Ok(config_file) = watch_tower_paths::resolve_path(&config_file)
        {
            info!(path = %config_file.display(), "Loading the configuration");
            return Self::read_config_file(&config_file);
        }

        info!(
            path = %app_directories.config_dir.display(),
            "No configuration file; using the defaults"
        );

        Ok(LoadedConfig::default())
    }

    /// The settings file in the configuration folder, if there is one. An
    /// error checking for it (such as a folder that can't be read) is
    /// returned, rather than treated as no file, so settings aren't silently
    /// replaced by defaults.
    fn get_global_config_file(app_directories: &AppDirectories) -> Result<Option<PathBuf>, ConfigError> {
        let resolved = match watch_tower_paths::resolve_path(&app_directories.config_dir) {
            Ok(resolved) => resolved,
            Err(err) => {
                if !err.is_not_found() {
                    warn!(
                        path = %app_directories.config_dir.display(),
                        error = error_field(&err),
                        "Can't use the configuration folder; using the default settings"
                    );
                }

                return Ok(None);
            }
        };

        let exists = |path: &Path| fs::exists(path).with_context(|_| ReadSnafu { path });
        if !exists(&resolved)? {
            return Ok(None);
        }

        for name in [GLOBAL_CONFIG_FILE, DEFAULT_CONFIG_FILE] {
            let config_file = resolved.join(name);
            if exists(&config_file)? {
                return Ok(Some(config_file));
            }
        }

        Ok(None)
    }

    fn read_config_file(file_path: &Path) -> Result<LoadedConfig, ConfigError> {
        trace!(path = %file_path.display(), "Reading the configuration file");
        let content = fs::read_to_string(file_path).with_context(|_| ReadSnafu { path: file_path })?;
        let parse_error = || ParseSnafu { path: file_path };
        let mut file: Table = content.parse().with_context(|_| parse_error())?;
        let version = file
            .get("version")
            .cloned()
            .map_or_else(
                || Ok(ConfigFileVersion::default()),
                ConfigFileVersion::deserialize,
            )
            .with_context(|_| parse_error())?;

        debug!(path = %file_path.display(), %version, "Parsed the configuration file");
        let (mut config, unreadable) = match version {
            ConfigFileVersion::V1 => {
                if let Ok(config) = toml::from_str::<Self>(&content) {
                    (config, Vec::new())
                } else {
                    let unreadable = recovery::take_unreadable(&mut file);
                    let config = Self::deserialize(file.clone()).with_context(|_| parse_error())?;
                    (config, unreadable)
                }
            }
        };

        let known = Table::try_from(&config).context(SerializeSnafu)?;
        let unknown = recovery::unknown_settings(&file, &known);
        if !unknown.is_empty() {
            debug!(path = %file_path.display(), "The configuration has settings this version doesn't know");
        }

        Self::resolve_logging_path(&mut config.logging, file_path)?;
        Ok(LoadedConfig {
            config,
            unreadable,
            unknown,
        })
    }

    fn resolve_logging_path(logging: &mut LoggingConfig, file_path: &Path) -> Result<(), ConfigError> {
        if let Some(path) = logging.logging_path.take() {
            let path = watch_tower_paths::resolve_home_path(&path).with_context(|_| ResolveSnafu { path: &path })?;
            logging.logging_path = Some(if path.is_relative() {
                let home_dir = env::home_dir().ok_or(ConfigError::HomeDirectory)?;
                file_path.parent().unwrap_or(home_dir.as_path()).join(path)
            } else {
                path
            });
        }

        Ok(())
    }

    /// Writes the configuration as pretty TOML to `file_path`, after a line
    /// that tells editors where its schema is.
    ///
    /// # Errors
    /// Returns [`ConfigError`] if serialization or writing fails.
    pub fn save_to_path(&self, file_path: &Path) -> Result<(), ConfigError> {
        self.save_with(&Table::new(), file_path)
    }

    fn save_with(&self, unknown: &Table, file_path: &Path) -> Result<(), ConfigError> {
        let settings = if unknown.is_empty() {
            toml::to_string_pretty(self)
        } else {
            Table::try_from(self).and_then(|mut settings| {
                recovery::add_unknown(&mut settings, unknown);
                toml::to_string_pretty(&settings)
            })
        }
        .context(SerializeSnafu)?;

        let content = format!("#:schema {}\n\n{settings}", self.version.schema_url());
        follow_links(file_path)
            .and_then(|target| Self::write_atomically(&target, content.as_bytes()))
            .with_context(|_| WriteSnafu { path: file_path })?;
        debug!(path = %file_path.display(), bytes = content.len(), "Saved the configuration");
        Ok(())
    }
}

/// The file that `path` leads to if it is a link, even if nothing is there, so
/// that saving replaces that file and not the link.
fn follow_links(path: &Path) -> std::io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        let Ok(next) = fs::read_link(&target) else {
            return Ok(target);
        };

        target = target
            .parent()
            .map_or_else(|| next.clone(), |parent| parent.join(&next));
    }

    Err(std::io::Error::other("too many links"))
}

impl Config {
    /// Writes `content` to a temporary file beside `file_path`, flushes it to
    /// disk, then renames it over `file_path`, so an interrupted save leaves
    /// either the old file or the new one, never a partial file. On Unix the new
    /// file gets the permissions of the old one.
    fn write_atomically(file_path: &Path, content: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut tmp_name = file_path.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(format!(".tmp-{}", std::process::id()));
        let tmp_path = file_path.with_file_name(tmp_name);
        let result = (|| {
            let mut file = fs::File::create(&tmp_path)?;
            #[cfg(unix)]
            if let Ok(replaced) = fs::metadata(file_path) {
                file.set_permissions(replaced.permissions())?;
            }

            file.write_all(content)?;
            file.sync_all()?;
            fs::rename(&tmp_path, file_path)
        })();

        if result.is_err()
            && let Err(err) = fs::remove_file(&tmp_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            warn!(
                path = %tmp_path.display(),
                error = error_field(&err),
                "Couldn't remove the temporary settings file"
            );
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_directories(root: &Path) -> AppDirectories {
        AppDirectories {
            config_dir: root.join("config"),
            log_dir: root.join("logs"),
            state_dir: root.join("state"),
        }
    }

    fn read(file: &Path) -> Config {
        Config::read_config_file(file)
            .expect("read the configuration")
            .config
    }

    fn write_config(directories: &AppDirectories, text: &str) -> PathBuf {
        fs::create_dir_all(&directories.config_dir).unwrap();
        let file = directories.config_dir.join(GLOBAL_CONFIG_FILE);
        fs::write(&file, text).unwrap();
        file
    }

    #[test]
    fn one_unreadable_setting_leaves_the_others() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let text = "[logging]\nlevel = 'debug'\nlogging_path = 'diagnostics'\n\
                    [log_view]\nfont_size = 'huge'\ntab_width = 8\n";

        let file = write_config(&directories, text);
        let app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.config().logging.level, LoggingLevel::Debug);
        assert!(
            app.config()
                .logging
                .logging_path
                .as_ref()
                .is_some_and(|path| path.is_absolute() && path.ends_with("config/diagnostics"))
        );
        assert_eq!(app.config().log_view.tab_width, 8);
        assert_eq!(app.config().log_view.font_size, DEFAULT_CONTENT_FONT_SIZE);

        let problem = app.load_problem().expect("problem is reported");
        assert_eq!(problem.unreadable.len(), 1);
        assert_eq!(problem.unreadable[0].name, "log_view.font_size");
        assert!(problem.error.contains("log_view.font_size"));
        let backup = problem.backup.as_ref().expect("a backup was made");
        assert_eq!(fs::read_to_string(backup).unwrap(), text);
        assert_eq!(fs::read_to_string(&file).unwrap(), text, "still in place");
    }

    #[test]
    fn settings_of_a_later_version_survive_saving() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let file = write_config(
            &directories,
            "minimap = true\n[log_view]\nwrap = 'words'\ntab_width = 8\n[bookmarks]\nlimit = 3\n",
        );

        let mut app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.load_problem(), None);
        app.config_mut().log_view.tab_width = 2;
        app.save_config_in(&directories).expect("save");

        let text = fs::read_to_string(&file).unwrap();
        let saved: Table = text.parse().expect("valid TOML");
        assert_eq!(saved["minimap"].as_bool(), Some(true));
        assert_eq!(saved["log_view"]["wrap"].as_str(), Some("words"));
        assert_eq!(saved["log_view"]["tab_width"].as_integer(), Some(2));
        assert_eq!(saved["bookmarks"]["limit"].as_integer(), Some(3));
        assert_eq!(read(&file), *app.config());
    }

    #[test]
    fn a_file_of_an_unknown_version_is_moved_aside() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let file = write_config(&directories, "version = 2\n[log_view]\ntab_width = 8\n");
        let app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.config(), &Config::default());
        let problem = app.load_problem().expect("problem is reported");
        assert!(problem.unreadable.is_empty() && problem.backup.is_some());
        assert!(!file.exists());
    }

    #[test]
    fn a_failed_save_leaves_no_temporary_file() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let missing = tmp.path().join("missing/config.toml");
        assert!(Config::write_atomically(&missing, b"x").is_err());
        assert!(!tmp.path().join("missing").exists());
    }

    #[test]
    fn default_log_directory_is_not_written_into_the_config() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let file = root.join(GLOBAL_CONFIG_FILE);
        Config::default().save_to_path(&file).unwrap();
        let reloaded = read(&file);
        assert_eq!(reloaded.logging.logging_path, None);
        reloaded.save_to_path(&file).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("logging_path"));

        fs::write(&file, "[logging]\nlogging_path = \"diagnostics\"\n").unwrap();
        let reloaded = read(&file);
        assert_eq!(
            reloaded.logging.logging_path,
            Some(root.join("diagnostics"))
        );
    }

    #[test]
    fn save_creates_config_directory_and_reloads_settings() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().join("root");
        let directories = AppDirectories {
            config_dir: root.join("nested/config"),
            log_dir: root.join("logs"),
            state_dir: root.join("state"),
        };

        let mut app = AppConfig::default();
        app.config_mut().locale.locale = Some("de".to_string());
        app.config_mut().logging.level = LoggingLevel::Debug;
        app.save_config_in(&directories)
            .expect("save into missing directory");

        let reloaded = Config::load(&directories)
            .expect("reload saved configuration")
            .config;
        assert_eq!(reloaded.locale.locale.as_deref(), Some("de"));
        assert_eq!(reloaded.logging.level, LoggingLevel::Debug);
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_links_and_permissions() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let link = write_config(&directories, "");
        let dotfiles = tmp.path().join("dotfiles");
        let real = dotfiles.join("real.toml");
        fs::create_dir(&dotfiles).unwrap();
        fs::write(&real, "[log_view]\ntab_width = 8\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        fs::remove_file(&link).unwrap();
        symlink("real.toml", dotfiles.join("config.toml")).unwrap();
        symlink("../dotfiles/config.toml", &link).unwrap();

        let mut app = AppConfig::load_or_default_in(&directories);
        app.config_mut().log_view.tab_width = 2;
        app.save_config_in(&directories).expect("save");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(!fs::symlink_metadata(&real).unwrap().is_symlink());
        assert_eq!(read(&real).log_view.tab_width, 2);
        let mode = fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        fs::remove_file(&real).unwrap();
        app.save_config_in(&directories)
            .expect("save through a link to nothing");

        assert_eq!(read(&real).log_view.tab_width, 2);
        let names: Vec<_> = fs::read_dir(&dotfiles)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();

        assert_eq!(names.len(), 2, "no temporary file is left: {names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn links_that_lead_in_a_circle_are_an_error() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let file = tmp.path().join("config.toml");
        std::os::unix::fs::symlink("config.toml", &file).unwrap();
        assert!(Config::default().save_to_path(&file).is_err());
    }

    #[test]
    fn a_file_in_another_encoding_is_backed_up() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let file = write_config(&directories, "");
        let raw = b"[log_view]\ntab_width = 8 # \xe9\n";
        fs::write(&file, raw).unwrap();
        let mut app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.config(), &Config::default());
        let problem = app.load_problem().expect("problem is reported");
        let backup = problem.backup.clone().expect("a backup was made");
        app.save_config_in(&directories).expect("save defaults");
        assert_eq!(fs::read(backup).unwrap(), raw);
        assert_eq!(read(&file), Config::default());
    }

    #[test]
    fn a_file_that_could_not_be_backed_up_is_not_replaced() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        for text in ["[appearance", "[log_view]\ntab_width = 'wide'\n"] {
            let file = write_config(&directories, text);
            let blocker = directories.config_dir.join("config.toml.bak");
            fs::create_dir_all(blocker.join("inside")).unwrap();
            let mut app = AppConfig::load_or_default_in(&directories);
            assert!(
                app.load_problem()
                    .is_some_and(|problem| problem.backup.is_none())
            );
            assert!(matches!(
                app.save_config_in(&directories),
                Err(ConfigError::NotBackedUp { .. })
            ));
            assert_eq!(fs::read_to_string(&file).unwrap(), text);

            fs::remove_file(&file).unwrap();
            app.save_config_in(&directories)
                .expect("save once the file is gone");

            app.save_config_in(&directories)
                .expect("save over its own file");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_without_read_access_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let directories = test_directories(tmp.path());
        let file = write_config(&directories, "[log_view]\ntab_width = 8\n");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_ok() {
            return;
        }

        let mut app = AppConfig::load_or_default_in(&directories);
        assert!(matches!(
            app.save_config_in(&directories),
            Err(ConfigError::NotBackedUp { .. })
        ));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read(&file).log_view.tab_width, 8);
    }

    #[test]
    fn unparsable_config_is_moved_aside_and_defaults_are_used() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let directories = AppDirectories {
            config_dir: root.clone(),
            log_dir: root.join("logs"),
            state_dir: root.join("state"),
        };

        let file = root.join(GLOBAL_CONFIG_FILE);
        fs::write(&file, "[appearance").unwrap();

        let mut app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.config(), &Config::default());
        let problem = app.load_problem().expect("problem is reported");
        assert!(problem.error.contains("TOML"), "{}", problem.error);
        let moved_to = problem.backup.clone().expect("file moved aside");
        assert_eq!(moved_to.file_name(), Some("config.toml.bak".as_ref()));
        assert_eq!(fs::read_to_string(&moved_to).unwrap(), "[appearance");
        assert!(!fs::exists(&file).unwrap());

        fs::write(&file, "[search").unwrap();
        AppConfig::load_or_default_in(&directories);
        assert_eq!(fs::read_to_string(&moved_to).unwrap(), "[search");

        app.save_config_in(&directories).expect("save defaults");
        let names: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();

        assert!(
            !names.iter().any(|name| name.contains(".tmp-")),
            "{names:?}"
        );
        assert!(
            AppConfig::load_or_default_in(&directories)
                .load_problem()
                .is_none()
        );
    }

    #[test]
    fn config_save_and_reload_roundtrip() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let temp_dir = tmp.path().join("root");
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let cfg_path = temp_dir.join("config.toml");

        let mut cfg = Config::default();
        cfg.appearance.theme.mode = ThemeSource::Fixed;
        cfg.appearance.theme.theme = "Tokyo Night".to_string();
        cfg.locale.locale = Some("de-DE".to_string());
        cfg.locale.number_format = Some("de-CH".to_string());
        cfg.logging.level = LoggingLevel::Trace;
        cfg.logging.format = LoggingFormat::Json;
        cfg.logging.tracing_span = TracingSpan::NEW | TracingSpan::CLOSE;
        cfg.logging.rotation = RotationType::Size;
        cfg.logging.max_log_size = LogSizeLimit::TwentyFiveMegabytes;
        cfg.logging.max_log_files = 7;
        cfg.log_view.follow_tail = Toggle::Off;
        cfg.log_view.font_size = 16;
        cfg.log_view.font_family = Some("Menlo".to_string());
        cfg.log_view.row_density = RowDensity::Relaxed;
        cfg.log_view.tab_width = 8;
        cfg.log_view.ansi = AnsiMode::Strip;
        cfg.log_view.show_whitespace = Toggle::On;
        cfg.search.live = Toggle::On;
        cfg.search.regex = Toggle::On;
        cfg.search.all_files = Toggle::On;
        cfg.locale.group_line_numbers = Toggle::On;
        cfg.shortcuts.display = ShortcutDisplay::Text;
        cfg.shortcuts
            .set("view.zoom_in", vec!["Mod+K".to_string()], false);

        cfg.shortcuts.set("go.top", Vec::new(), false);
        cfg.highlight_rules[0].enabled = Toggle::Off;
        cfg.highlight_rules.push(HighlightRuleConfig {
            id: "rule-3".to_string(),
            name: "Timeouts".to_string(),
            name_key: None,
            pattern: "timeout".to_string(),
            match_options: MatchOptions::default(),
            enabled: Toggle::On,
            foreground: None,
            background: Some("#ff000020".to_string()),
            bold: Toggle::On,
            scope: HighlightScope::Match,
        });

        cfg.save_to_path(&cfg_path).expect("save config");

        let reloaded = read(&cfg_path);
        assert_eq!(reloaded.locale.locale.as_deref(), Some("de-DE"));
        assert_eq!(
            reloaded.locale.number_format(),
            NumberFormat::Locale("de-CH")
        );
        assert_eq!(reloaded.logging.level, LoggingLevel::Trace);
        assert_eq!(reloaded.logging.format, LoggingFormat::Json);
        assert_eq!(
            reloaded.logging.tracing_span,
            TracingSpan::NEW | TracingSpan::CLOSE
        );
        assert_eq!(reloaded.logging.max_log_files, 7);
        assert_eq!(reloaded, cfg);
    }

    #[test]
    fn a_saved_file_starts_with_its_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        Config::default().save_to_path(&path).unwrap();
        let first = format!("#:schema {}", ConfigFileVersion::V1.schema_url());
        for _ in 0..2 {
            let text = fs::read_to_string(&path).unwrap();
            assert_eq!(text.lines().next(), Some(first.as_str()));
            assert_eq!(text.matches("#:schema").count(), 1);
            read(&path).save_to_path(&path).unwrap();
        }
    }

    #[test]
    fn settings_are_written_in_their_own_tables() {
        let mut cfg = Config::default();
        cfg.shortcuts
            .set("view.zoom_in", vec!["Mod+K".to_string()], false);

        let text = toml::to_string_pretty(&cfg).unwrap();
        for table in [
            "[startup]",
            "[recent_files]",
            "[windows]",
            "[log_view]",
            "[search]",
            "[shortcuts]",
            "[shortcuts.keys]",
            "[[highlight_rules]]",
        ] {
            assert!(text.contains(table), "missing {table} in {text}");
        }
    }

    #[test]
    fn missing_highlight_rules_start_with_the_defaults_and_an_empty_list_stays_empty() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.highlight_rules, default_highlight_rules());
        let config: Config = toml::from_str("highlight_rules = []").unwrap();
        assert_eq!(config.highlight_rules, Vec::new());
    }

    #[test]
    fn missing_locale_defaults_to_system() {
        let config: Config = toml::from_str("").expect("valid empty configuration");
        assert_eq!(config.locale.locale, None);
        assert!(!toml::to_string(&config).unwrap().contains("locale"));
    }

    #[test]
    fn invalid_locale_is_a_config_parse_error() {
        assert!(toml::from_str::<Config>("locale = 42").is_err());
    }
}
