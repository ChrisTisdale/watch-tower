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
#[cfg(feature = "schema")]
mod schema;
mod search_config;
mod shortcuts_config;
mod startup_config;
mod toggle;
mod visitor;
mod windows_config;

use crate::error::{ParseSnafu, ReadSnafu, ResolveSnafu, SerializeSnafu, WriteSnafu};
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
#[cfg(feature = "schema")]
pub use schema::config_schema;
pub use search_config::SearchConfig;
use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};
pub use shortcuts_config::{ShortcutDisplay, ShortcutsConfig};
use snafu::ResultExt;
pub use startup_config::{SessionRestore, StartupConfig};
use std::path::{Path, PathBuf};
use std::{env, fs};
pub use toggle::Toggle;
use toml::de::DeTable;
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
    /// Where an unparsable file was moved, so defaults can be saved in its place.
    pub moved_to: Option<PathBuf>,
}

/// The loaded configuration, and why the file couldn't be used, if it couldn't.
#[derive(Debug, Default)]
pub struct AppConfig {
    config: Config,
    load_problem: Option<ConfigLoadProblem>,
}

impl AppConfig {
    /// Loads the configuration, falling back to defaults if it can't be used,
    /// so a bad file never stops the application from starting.
    ///
    /// A file that fails to parse is renamed to `<name>.bak`, replacing an earlier
    /// one, so saving the defaults doesn't overwrite it. [`Self::load_problem`] reports
    /// what happened so it can be shown to the user.
    #[must_use]
    pub fn load_config_or_default() -> Self {
        match app_dirs() {
            Ok(app_directories) => Self::load_or_default_in(app_directories),
            Err(err) => Self {
                config: Config::default(),
                load_problem: Some(ConfigLoadProblem {
                    error: snafu::Report::from_error(&err).to_string(),
                    moved_to: None,
                }),
            },
        }
    }

    fn load_or_default_in(app_directories: &AppDirectories) -> Self {
        match Config::from_file(None, app_directories) {
            Ok(config) => Self {
                config,
                load_problem: None,
            },
            Err(err) => {
                let error = snafu::Report::from_error(&err).to_string();
                let moved_to = if matches!(err, ConfigError::Parse { .. }) {
                    Config::get_global_config_file(app_directories)
                        .ok()
                        .flatten()
                        .and_then(|file| watch_tower_paths::resolve_path(&file).ok())
                        .and_then(|file| Self::move_aside(&file))
                } else {
                    None
                };

                warn!(
                    error = error_field(&err),
                    moved_to = moved_to
                        .as_ref()
                        .map(|path| tracing::field::display(path.display())),
                    "Couldn't load the configuration; using the defaults"
                );

                Self {
                    config: Config::default(),
                    load_problem: Some(ConfigLoadProblem { error, moved_to }),
                }
            }
        }
    }

    fn move_aside(file: &Path) -> Option<PathBuf> {
        let mut name = file.file_name()?.to_os_string();
        name.push(".bak");
        let target = file.with_file_name(name);
        match fs::rename(file, &target) {
            Ok(()) => {
                debug!(from = %file.display(), to = %target.display(), "Moved the unreadable configuration file aside");
                Some(target)
            }
            Err(err) => {
                warn!(
                    path = %file.display(),
                    error = error_field(&err),
                    "Couldn't move the unreadable configuration file aside; saving settings will replace it"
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
    /// Returns [`ConfigError`] if the directory cannot be created, serialized, or written.
    pub fn save_config(&self) -> Result<(), ConfigError> {
        self.save_config_in(app_dirs().map_err(|_| ConfigError::HomeDirectory)?)
    }

    /// Saves the configuration in `app_directories`; see [`Self::save_config`].
    ///
    /// # Errors
    /// As [`Self::save_config`].
    pub fn save_config_in(&self, app_directories: &AppDirectories) -> Result<(), ConfigError> {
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

        self.config.save_to_path(&target)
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
            .and_then(|file| Config::read_logging_config(&file).ok())
            .unwrap_or_default()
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
    fn from_file(file_path: Option<&Path>, app_directories: &AppDirectories) -> Result<Self, ConfigError> {
        if let Some(file_path) = file_path {
            info!(path = %file_path.display(), "Loading the configuration");
            return Self::read_config_file(file_path);
        }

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

        Ok(Self::default())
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

    fn get_version(content: &DeTable) -> ConfigFileVersion {
        content
            .get_key_value("version")
            .and_then(|v| ConfigFileVersion::deserialize(v.1.to_owned().into_deserializer()).ok())
            .unwrap_or(ConfigFileVersion::V1)
    }

    fn read_config_file(file_path: &Path) -> Result<Self, ConfigError> {
        trace!(path = %file_path.display(), "Reading the configuration file");
        let content = fs::read_to_string(file_path).with_context(|_| ReadSnafu { path: file_path })?;

        let table = DeTable::parse(&content).context(ParseSnafu { path: file_path })?;

        let version = Self::get_version(table.as_ref());
        debug!(path = %file_path.display(), %version, "Parsed the configuration file");
        let mut config = match version {
            ConfigFileVersion::V1 => {
                Self::deserialize(table.into_deserializer()).with_context(|_| ParseSnafu { path: file_path })?
            }
        };

        Self::resolve_logging_path(&mut config.logging, file_path)?;
        Ok(config)
    }

    fn read_logging_config(file_path: &Path) -> Result<LoggingConfig, ConfigError> {
        let content = fs::read_to_string(file_path).with_context(|_| ReadSnafu { path: file_path })?;
        let table = DeTable::parse(&content).context(ParseSnafu { path: file_path })?;
        let mut logging = match table.get_ref().get("logging") {
            Some(section) => LoggingConfig::deserialize(section.to_owned().into_deserializer())
                .with_context(|_| ParseSnafu { path: file_path })?,
            None => LoggingConfig::default(),
        };

        Self::resolve_logging_path(&mut logging, file_path)?;
        Ok(logging)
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
        let settings = toml::to_string_pretty(self).context(SerializeSnafu)?;
        let content = format!("#:schema {}\n\n{settings}", self.version.schema_url());
        Self::write_atomically(file_path, content.as_bytes()).with_context(|_| WriteSnafu { path: file_path })?;
        debug!(path = %file_path.display(), bytes = content.len(), "Saved the configuration");
        Ok(())
    }
}

impl Config {
    /// Writes `content` to a temporary file beside `file_path`, flushes it to
    /// disk, then renames it over `file_path`, so an interrupted save leaves
    /// either the old file or the new one, never a partial file.
    fn write_atomically(file_path: &Path, content: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut tmp_name = file_path.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(format!(".tmp-{}", std::process::id()));
        let tmp_path = file_path.with_file_name(tmp_name);
        let result = (|| {
            let mut file = fs::File::create(&tmp_path)?;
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

    #[test]
    fn the_logging_section_is_read_even_when_the_rest_is_invalid() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let file = tmp.path().join(GLOBAL_CONFIG_FILE);
        fs::write(
            &file,
            "[logging]\nlevel = 'debug'\nlogging_path = 'diagnostics'\n[log_view]\nfont_size = 'huge'\n",
        )
        .unwrap();

        assert!(Config::read_config_file(&file).is_err());
        let logging = Config::read_logging_config(&file).unwrap();
        assert_eq!(logging.level, LoggingLevel::Debug);
        assert_eq!(logging.logging_path, Some(tmp.path().join("diagnostics")));

        fs::write(&file, "version = 1\n").unwrap();
        assert_eq!(
            Config::read_logging_config(&file).unwrap(),
            LoggingConfig::default()
        );

        fs::write(&file, "[logging\n").unwrap();
        assert!(Config::read_logging_config(&file).is_err());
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
        let reloaded = Config::from_file(Some(&file), &test_directories(&root)).unwrap();
        assert_eq!(reloaded.logging.logging_path, None);
        reloaded.save_to_path(&file).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("logging_path"));

        fs::write(&file, "[logging]\nlogging_path = \"diagnostics\"\n").unwrap();
        let reloaded = Config::from_file(Some(&file), &test_directories(&root)).unwrap();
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

        let reloaded = Config::from_file(None, &directories).expect("reload saved configuration");
        assert_eq!(reloaded.locale.locale.as_deref(), Some("de"));
        assert_eq!(reloaded.logging.level, LoggingLevel::Debug);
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

        let app = AppConfig::load_or_default_in(&directories);
        assert_eq!(app.config(), &Config::default());
        let problem = app.load_problem().expect("problem is reported");
        assert!(problem.error.contains("TOML"), "{}", problem.error);
        let moved_to = problem.moved_to.clone().expect("file moved aside");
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

        let reloaded = Config::from_file(Some(&cfg_path), &test_directories(&temp_dir)).expect("reload config");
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
            Config::from_file(Some(&path), &test_directories(tmp.path()))
                .unwrap()
                .save_to_path(&path)
                .unwrap();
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
