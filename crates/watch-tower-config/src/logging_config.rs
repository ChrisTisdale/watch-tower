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

use crate::config_enum::config_enum;
use crate::logging_error::{
    CreateAppenderSnafu, CreateLogDirectorySnafu, ResolveLogDirectorySnafu, SetGlobalDefaultSnafu, SetLoggerSnafu,
};
use crate::{InvalidValue, LoggingError, StringOrI64Visitor};
use bitflags::bitflags;
use jiff::ZonedDateTime;
use jiff::fmt::strtime;
use serde::{Deserialize, Deserializer, Serialize};
use snafu::ResultExt;
use std::env;
use std::fmt::{self, Display};
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tracing::level_filters::LevelFilter;
use tracing::{debug, subscriber, warn};
use tracing_log::{LogTracer, log};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::format::{FmtSpan, Writer};
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{FormatEvent, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, Registry, reload};
use watch_tower_directories::AppDirectories;
use watch_tower_log::{
    CompactLine, JsonLine, NoFieldText, NonBlocking, PrettyLines, ProcessTimer, RollingLogFile, Rotation, SpanFields,
    WorkerGuard, in_background,
};

const SPANS: &str = "none or new or enter or exit or close or all";

/// The environment variable that overrides the configured level.
pub const LOG_ENV_VAR: &str = "WATCH_TOWER_LOG";

/// An error as a log field, with its sources.
#[must_use]
pub fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}

#[derive(Debug)]
enum EnvOverride {
    Unset,
    Valid(Box<Targets>),
    Invalid { value: String, error: String },
}

fn env_override() -> &'static EnvOverride {
    static OVERRIDE: OnceLock<EnvOverride> = OnceLock::new();
    OVERRIDE.get_or_init(|| match env::var(LOG_ENV_VAR) {
        Ok(value) if !value.trim().is_empty() => match value.trim().parse::<Targets>() {
            Ok(targets) => EnvOverride::Valid(Box::new(targets)),
            Err(err) => EnvOverride::Invalid {
                value,
                error: err.to_string(),
            },
        },
        _ => EnvOverride::Unset,
    })
}

static OVERRIDE_IGNORED: AtomicBool = AtomicBool::new(false);

const fn valid_override(value: &EnvOverride, ignored: bool) -> Option<&Targets> {
    match value {
        EnvOverride::Valid(targets) if !ignored => Some(targets),
        _ => None,
    }
}

fn active_override() -> Option<&'static Targets> {
    valid_override(env_override(), OVERRIDE_IGNORED.load(Ordering::Relaxed))
}

fn log_filter(level: LoggingLevel, overrides: Option<&Targets>) -> Targets {
    let level = overrides
        .and_then(Targets::default_level)
        .unwrap_or_else(|| level.into());

    let filter = Targets::new().with_default(level);
    match overrides {
        Some(overrides) => filter.with_targets(overrides.iter()),
        None => filter,
    }
}

fn most_detailed(filter: &Targets) -> LevelFilter {
    filter
        .iter()
        .map(|(_, level)| level)
        .chain(filter.default_level())
        .max()
        .unwrap_or(LevelFilter::OFF)
}

const DEFAULT_LOG_FILE: &str = "watchtower.log";

config_enum! {
    /// The most detailed level of diagnostic messages written.
    pub enum LoggingLevel("log level") {
        /// Nothing is logged.
        Off = 0 => "off",
        /// Everything, including the most detailed tracing.
        Trace = 1 => "trace",
        /// Debugging messages and above.
        Debug = 2 => "debug",
        /// Informational messages and above.
        #[default]
        Info = 3 => "info",
        /// Warnings and errors.
        Warn = 4 => "warn",
        /// Errors only.
        Error = 5 => "error",
    }
}

impl From<LevelFilter> for LoggingLevel {
    fn from(value: LevelFilter) -> Self {
        match value {
            LevelFilter::OFF => Self::Off,
            LevelFilter::TRACE => Self::Trace,
            LevelFilter::DEBUG => Self::Debug,
            LevelFilter::INFO => Self::Info,
            LevelFilter::WARN => Self::Warn,
            LevelFilter::ERROR => Self::Error,
        }
    }
}

impl From<LoggingLevel> for LevelFilter {
    fn from(value: LoggingLevel) -> Self {
        match value {
            LoggingLevel::Off => Self::OFF,
            LoggingLevel::Trace => Self::TRACE,
            LoggingLevel::Debug => Self::DEBUG,
            LoggingLevel::Info => Self::INFO,
            LoggingLevel::Warn => Self::WARN,
            LoggingLevel::Error => Self::ERROR,
        }
    }
}

impl From<log::LevelFilter> for LoggingLevel {
    fn from(value: log::LevelFilter) -> Self {
        match value {
            log::LevelFilter::Off => Self::Off,
            log::LevelFilter::Trace => Self::Trace,
            log::LevelFilter::Debug => Self::Debug,
            log::LevelFilter::Info => Self::Info,
            log::LevelFilter::Warn => Self::Warn,
            log::LevelFilter::Error => Self::Error,
        }
    }
}

impl From<LoggingLevel> for log::LevelFilter {
    fn from(value: LoggingLevel) -> Self {
        match value {
            LoggingLevel::Off => Self::Off,
            LoggingLevel::Trace => Self::Trace,
            LoggingLevel::Debug => Self::Debug,
            LoggingLevel::Info => Self::Info,
            LoggingLevel::Warn => Self::Warn,
            LoggingLevel::Error => Self::Error,
        }
    }
}

bitflags! {
    /// The span events written to the diagnostic log.
    #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
    pub struct TracingSpan: u8 {
        /// When a span is created.
        const NEW = 0b0001;
        /// When a span is entered.
        const ENTER = 0b0010;
        /// When a span is exited.
        const EXIT = 0b0100;
        /// When a span is closed.
        const CLOSE = 0b1000;
    }
}

impl TracingSpan {
    /// No span events.
    pub const NONE: Self = Self::empty();
    /// Every span event.
    pub const ALL: Self = Self::all();

    const NAMED: [(Self, &'static str); 4] = [
        (Self::NEW, "New"),
        (Self::ENTER, "Enter"),
        (Self::EXIT, "Exit"),
        (Self::CLOSE, "Close"),
    ];
}

impl Default for TracingSpan {
    fn default() -> Self {
        Self::ENTER | Self::EXIT | Self::CLOSE
    }
}

impl TryFrom<i64> for TracingSpan {
    type Error = InvalidValue;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        u8::try_from(value)
            .ok()
            .and_then(Self::from_bits)
            .ok_or_else(|| InvalidValue::new("span events", value, SPANS))
    }
}

impl FromStr for TracingSpan {
    type Err = InvalidValue;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("none") {
            return Ok(Self::NONE);
        }

        if s.eq_ignore_ascii_case("all") {
            return Ok(Self::ALL);
        }

        s.split('|')
            .map(str::trim)
            .try_fold(Self::NONE, |spans, name| {
                Self::NAMED
                    .iter()
                    .find(|(_, known)| known.eq_ignore_ascii_case(name))
                    .map(|&(span, _)| spans | span)
                    .ok_or_else(|| InvalidValue::new("span events", name, SPANS))
            })
    }
}

impl Serialize for TracingSpan {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for TracingSpan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StringOrI64Visitor::<Self>::new(SPANS))
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for TracingSpan {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TracingSpan".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let names = Self::NAMED.map(|(_, name)| name).join("|");
        schemars::json_schema!({
            "description": "`None`, `All`, or any of the other events joined with `|`, such as `New | Close`.",
            "type": "string",
            "pattern": format!(r"^(None|All|({names})( *\| *({names}))*)$"),
        })
    }
}

impl From<TracingSpan> for FmtSpan {
    fn from(value: TracingSpan) -> Self {
        [
            (TracingSpan::NEW, Self::NEW),
            (TracingSpan::ENTER, Self::ENTER),
            (TracingSpan::EXIT, Self::EXIT),
            (TracingSpan::CLOSE, Self::CLOSE),
        ]
        .into_iter()
        .filter(|&(span, _)| value.contains(span))
        .fold(Self::NONE, |events, (_, event)| events | event)
    }
}

impl Display for TracingSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("None");
        }

        if self.is_all() {
            return f.write_str("All");
        }

        let mut names = Self::NAMED
            .iter()
            .filter(|&&(span, _)| self.contains(span))
            .map(|&(_, name)| name);

        if let Some(first) = names.next() {
            f.write_str(first)?;
        }

        names.try_for_each(|name| write!(f, " | {name}"))
    }
}

config_enum! {
    /// How diagnostic messages are formatted.
    pub enum LoggingFormat("log format") {
        /// One line per message.
        #[default]
        Compact = 1 => "compact",
        /// Several lines per message, for reading.
        Pretty = 2 => "pretty",
        /// One JSON object per line.
        Json = 3 => "json",
    }
}

config_enum! {
    /// When a new log file is started. Days are in UTC.
    pub enum RotationType("log rotation") {
        /// Each day.
        Daily = 1 => "daily",
        /// When the file is full.
        Size = 2 => "size",
        /// Each day, and when the file is full.
        #[default]
        SizeAndDaily = 3 => "size-and-daily",
    }
}

impl RotationType {
    /// Whether [`LoggingConfig::max_log_size`] applies.
    #[must_use]
    pub const fn uses_size(self) -> bool {
        match self {
            Self::Daily => false,
            Self::Size | Self::SizeAndDaily => true,
        }
    }
}

config_enum! {
    /// The size at which a log file is full. As a number, it is in bytes.
    #[cfg_attr(feature = "schema", schemars(transform = Self::allow_bytes))]
    pub enum LogSizeLimit("log size limit") {
        /// 1 MB.
        OneMegabyte = 1_048_576 => "1MB",
        /// 5 MB.
        FiveMegabytes = 5_242_880 => "5MB",
        /// 10 MB.
        #[default]
        TenMegabytes = 10_485_760 => "10MB",
        /// 20 MB.
        TwentyMegabytes = 20_971_520 => "20MB",
        /// 25 MB.
        TwentyFiveMegabytes = 26_214_400 => "25MB",
        /// 50 MB.
        FiftyMegabytes = 52_428_800 => "50MB",
        /// 100 MB.
        OneHundredMegabytes = 104_857_600 => "100MB",
    }
}

impl LogSizeLimit {
    /// The limit in megabytes.
    #[must_use]
    pub const fn megabytes(self) -> u64 {
        match self {
            Self::OneMegabyte => 1,
            Self::FiveMegabytes => 5,
            Self::TenMegabytes => 10,
            Self::TwentyMegabytes => 20,
            Self::TwentyFiveMegabytes => 25,
            Self::FiftyMegabytes => 50,
            Self::OneHundredMegabytes => 100,
        }
    }

    const fn bytes(self) -> u64 {
        self.megabytes() * 1024 * 1024
    }

    #[cfg(feature = "schema")]
    fn allow_bytes(schema: &mut schemars::Schema) {
        let bytes: Vec<_> = Self::ALL.iter().map(|size| size.bytes()).collect();
        let bytes = schemars::json_schema!({
            "description": "One of these sizes in bytes.",
            "type": "integer",
            "enum": bytes,
        });

        if let Some(sizes) = schema
            .get_mut("oneOf")
            .and_then(serde_json::Value::as_array_mut)
        {
            sizes.push(bytes.into());
        }
    }
}

type LoggingLayer = Box<dyn Layer<Registry> + Send + Sync>;
type ReloadHandle = reload::Handle<LoggingLayer, Registry>;

struct Logger {
    handle: ReloadHandle,
    guard: Option<WorkerGuard>,
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

/// Writes out the messages still queued. Call it last before the process ends:
/// later messages are lost.
pub fn finish_logging() {
    // Not `lock`: a panic while the logger is being changed gets here too.
    let guard = LOGGER
        .get()
        .and_then(|logger| logger.try_lock().ok()?.guard.take());

    drop(guard);
}

const fn default_max_log_files() -> usize {
    5
}

fn default_logging_file() -> PathBuf {
    PathBuf::from(DEFAULT_LOG_FILE)
}

/// A strftime format, such as `%H:%M:%S`.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
pub struct TimestampFormat(String);

impl TimestampFormat {
    /// Writes `2026-01-31T18:05:09.123456-05:00`.
    pub const DEFAULT: &'static str = "%Y-%m-%dT%H:%M:%S%.6f%:z";

    /// The format, as written in the configuration file.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for TimestampFormat {
    fn default() -> Self {
        Self(Self::DEFAULT.to_owned())
    }
}

impl FromStr for TimestampFormat {
    type Err = InvalidValue;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let format = s.trim();
        if format.is_empty() {
            return Ok(Self::default());
        }

        strtime::format(format, &ZonedDateTime::now())
            .map(|_| Self(format.to_owned()))
            .map_err(|_| {
                InvalidValue::new(
                    "timestamp format",
                    format,
                    "a strftime format such as %H:%M:%S",
                )
            })
    }
}

impl FormatTime for TimestampFormat {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        write!(w, "{}", ZonedDateTime::now().strftime(&self.0))
    }
}

impl TryFrom<String> for TimestampFormat {
    type Error = InvalidValue;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<TimestampFormat> for String {
    fn from(value: TimestampFormat) -> Self {
        value.0
    }
}

/// Where and how diagnostic messages are logged.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoggingConfig {
    /// The most detailed level of message written.
    #[serde(default)]
    pub level: LoggingLevel,
    /// When a new log file is started.
    #[serde(default)]
    pub rotation: RotationType,
    /// The size at which a log file is full, if the rotation uses it.
    #[serde(default)]
    pub max_log_size: LogSizeLimit,
    /// How messages are formatted.
    #[serde(default)]
    pub format: LoggingFormat,
    /// The name of the log file.
    #[serde(default = "default_logging_file")]
    pub file: PathBuf,
    /// How the time of each message is written.
    #[serde(default)]
    pub timestamp_format: TimestampFormat,
    /// Where logs are written; absent for the application's log folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging_path: Option<PathBuf>,
    /// Which span events are logged.
    #[serde(default)]
    pub tracing_span: TracingSpan,
    /// How many log files are kept; older ones are deleted.
    #[serde(default = "default_max_log_files")]
    pub max_log_files: usize,
}

impl LoggingConfig {
    /// Installs the global logger, writing to the log file in
    /// `app_directories`.
    ///
    /// If the log file can't be opened (or `app_directories` is `None`), the
    /// logger is still installed, writing to stderr, so
    /// [`Self::reconfigure`] can apply later settings, and the error is
    /// returned.
    ///
    /// # Errors
    /// Returns [`LoggingError`] if the global logger can't be installed, or the
    /// log file can't be opened.
    pub fn setup_logger(&self, app_directories: Option<&AppDirectories>) -> Result<(), LoggingError> {
        let filter = self.filter();
        let ((writer, guard), writer_error) = match app_directories
            .ok_or(LoggingError::NoLogDirectory)
            .and_then(|dirs| self.build_writer(dirs, &filter))
        {
            Ok(writer) => (writer, None),
            Err(err) => (in_background(io::stderr()), Some(err)),
        };

        let max_level = most_detailed(&filter);
        let layer = self.build_layer(filter, writer);
        let (layer, handle) = reload::Layer::new(layer);
        subscriber::set_global_default(Registry::default().with(layer)).context(SetGlobalDefaultSnafu)?;
        LOGGER
            .set(Mutex::new(Logger {
                handle,
                guard: Some(guard),
            }))
            .map_err(|_| LoggingError::AlreadyInitialized)?;

        LogTracer::builder()
            .with_max_level(log::LevelFilter::from(LoggingLevel::from(max_level)))
            .init()
            .context(SetLoggerSnafu)?;

        match env_override() {
            EnvOverride::Unset => {}
            EnvOverride::Valid(targets) => debug!(filter = %targets, "Using the log filter from {LOG_ENV_VAR}"),
            EnvOverride::Invalid { value, error } => {
                warn!(
                    value,
                    error, "Ignoring {LOG_ENV_VAR}: it isn't a level or a list of target=level"
                );
            }
        }

        writer_error.map_or(Ok(()), Err)
    }

    /// Applies these settings to the running logger, without saving them.
    /// On failure the previous logger stays active.
    ///
    /// # Errors
    /// Returns [`LoggingError`] if logging isn't set up yet, the log file
    /// can't be opened, or the logger can't be swapped.
    pub fn reconfigure(&self, app_directories: &AppDirectories) -> Result<(), LoggingError> {
        let logger = LOGGER.get().ok_or(LoggingError::NotInitialized)?;
        let mut logger = logger.lock().map_err(|_| LoggingError::ReloadFailed)?;
        let filter = self.filter();
        let max_level = most_detailed(&filter);
        let (writer, guard) = self.build_writer(app_directories, &filter)?;
        let layer = self.build_layer(filter, writer);
        logger
            .handle
            .reload(layer)
            .map_err(|_| LoggingError::ReloadFailed)?;

        logger.guard = Some(guard);
        drop(logger);
        log::set_max_level(log::LevelFilter::from(LoggingLevel::from(max_level)));
        Ok(())
    }

    /// The folder log files are written to.
    #[must_use]
    pub fn log_directory(&self, app_directories: &AppDirectories) -> PathBuf {
        let base = self
            .logging_path
            .as_ref()
            .unwrap_or(&app_directories.log_dir);

        let base = Self::absolute(base).unwrap_or_else(|_| base.clone());
        self.file
            .parent()
            .map_or_else(|| base.clone(), |parent| Self::get_log_path(&base, parent))
    }

    /// Whether [`LOG_ENV_VAR`] overrides the configured level.
    #[must_use]
    pub fn level_is_overridden() -> bool {
        active_override().is_some()
    }

    /// Sets whether [`LOG_ENV_VAR`] is ignored for the rest of this run, from
    /// the next [`Self::reconfigure`] on. Returns whether it was before.
    pub fn ignore_level_override(ignore: bool) -> bool {
        OVERRIDE_IGNORED.swap(ignore, Ordering::Relaxed)
    }

    fn filter(&self) -> Targets {
        log_filter(self.level, active_override())
    }

    fn build_writer(
        &self,
        app_directories: &AppDirectories,
        filter: &Targets,
    ) -> Result<(NonBlocking, WorkerGuard), LoggingError> {
        if most_detailed(filter) == LevelFilter::OFF {
            Ok(in_background(io::sink()))
        } else {
            Ok(in_background(self.open_log_file(app_directories)?))
        }
    }

    fn build_layer<W>(&self, filter: Targets, writer: W) -> LoggingLayer
    where
        W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
    {
        let time = self.timestamp_format.clone();
        match self.format {
            LoggingFormat::Compact => self.layer_of(CompactLine(ProcessTimer(time)), filter, writer),
            LoggingFormat::Pretty => self.layer_of(PrettyLines(ProcessTimer(time)), filter, writer),
            LoggingFormat::Json => self.layer_of(JsonLine(time), filter, writer),
        }
    }

    fn layer_of<E, W>(&self, format: E, filter: Targets, writer: W) -> LoggingLayer
    where
        E: FormatEvent<Registry, NoFieldText> + Send + Sync + 'static,
        W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
    {
        filter
            .and_then(SpanFields)
            .and_then(
                tracing_subscriber::fmt::layer()
                    .with_span_events(self.tracing_span.into())
                    .fmt_fields(NoFieldText)
                    .event_format(format)
                    .with_ansi(false)
                    .with_writer(writer),
            )
            .boxed()
    }

    fn open_log_file(&self, app_directories: &AppDirectories) -> Result<RollingLogFile, LoggingError> {
        let log_dir = self
            .logging_path
            .as_ref()
            .unwrap_or(&app_directories.log_dir);

        Self::absolute(log_dir)?;
        let dir = self.log_directory(app_directories);
        Self::create_directory_if_necessary(&dir).context(CreateLogDirectorySnafu { path: &dir })?;
        RollingLogFile::open(
            &dir,
            &Self::log_file_prefix(&self.file),
            self.file_rotation(),
            self.max_log_files,
        )
        .context(CreateAppenderSnafu { path: dir })
    }

    const fn file_rotation(&self) -> Rotation {
        let max_bytes = self.max_log_size.bytes();
        match self.rotation {
            RotationType::Daily => Rotation::Daily,
            RotationType::Size => Rotation::Size(max_bytes),
            RotationType::SizeAndDaily => Rotation::SizeAndDaily(max_bytes),
        }
    }

    fn log_file_prefix(path: &Path) -> String {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(|stem| stem.trim_matches('.'))
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| {
                Path::new(DEFAULT_LOG_FILE)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("watchtower")
            })
            .to_string()
    }

    fn get_log_path(root: &Path, dir: &Path) -> PathBuf {
        if dir.is_absolute() {
            dir.to_owned()
        } else {
            root.join(dir)
        }
    }

    fn create_directory_if_necessary(dir: &Path) -> Result<(), io::Error> {
        if !dir.exists() {
            watch_tower_paths::create_private_dir_all(dir)?;
        }

        Ok(())
    }

    fn absolute(path: &Path) -> Result<PathBuf, LoggingError> {
        if path.is_absolute() {
            Ok(path.to_owned())
        } else {
            env::current_dir()
                .map(|cwd| cwd.join(path))
                .context(ResolveLogDirectorySnafu { path })
        }
    }
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: LoggingLevel::default(),
            rotation: RotationType::default(),
            max_log_size: LogSizeLimit::default(),
            format: LoggingFormat::default(),
            file: default_logging_file(),
            timestamp_format: TimestampFormat::default(),
            logging_path: None,
            tracing_span: TracingSpan::default(),
            max_log_files: default_max_log_files(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use watch_tower_log::set_process_role;

    #[test]
    fn logging_configuration_roundtrips_and_missing_fields_default() {
        let config = LoggingConfig {
            level: LoggingLevel::Debug,
            rotation: RotationType::Daily,
            max_log_size: LogSizeLimit::FiftyMegabytes,
            format: LoggingFormat::Json,
            file: PathBuf::from("nested/diagnostics.log"),
            logging_path: Some(PathBuf::from("logs")),
            timestamp_format: "%H:%M:%S".parse().unwrap(),
            tracing_span: TracingSpan::NEW | TracingSpan::CLOSE,
            max_log_files: 8,
        };

        let serialized = toml::to_string(&config).unwrap();
        assert_eq!(
            toml::from_str::<LoggingConfig>(&serialized).unwrap(),
            config
        );
        assert_eq!(
            toml::from_str::<LoggingConfig>("").unwrap(),
            LoggingConfig::default()
        );
        assert!(toml::from_str::<LoggingConfig>("level = 'invalid'").is_err());
    }

    #[rstest]
    #[case("'20MB'")]
    #[case("'20mb'")]
    #[case("20971520")]
    fn a_log_size_is_read_with_its_unit_or_in_bytes(#[case] size: &str) {
        let config: LoggingConfig = toml::from_str(&format!("max_log_size = {size}")).unwrap();
        assert_eq!(config.max_log_size, LogSizeLimit::TwentyMegabytes);
        assert!(
            toml::to_string(&config)
                .unwrap()
                .contains("max_log_size = \"20MB\"")
        );
    }

    #[rstest]
    #[case("20")]
    #[case("'20'")]
    #[case("'21MB'")]
    #[case("'20GB'")]
    fn other_log_sizes_are_invalid(#[case] size: &str) {
        let err = toml::from_str::<LoggingConfig>(&format!("max_log_size = {size}"))
            .unwrap_err()
            .to_string();

        assert!(err.contains("invalid log size limit: 2"), "{err}");
    }

    #[test]
    fn log_size_names_and_numbers_match_their_sizes() {
        for &size in LogSizeLimit::ALL {
            assert_eq!(size.name(), format!("{}MB", size.megabytes()));
            let bytes = i64::try_from(size.bytes()).unwrap();
            assert_eq!(LogSizeLimit::try_from(bytes).unwrap(), size);
        }
    }

    #[test]
    fn files_start_each_day_and_at_10_mb_by_default() {
        assert_eq!(
            LoggingConfig::default().file_rotation(),
            Rotation::SizeAndDaily(10 * 1024 * 1024)
        );
    }

    #[test]
    fn every_span_combination_round_trips_through_text_and_numbers() {
        for bits in 0..=15_u8 {
            let span = TracingSpan::from_bits(bits).unwrap();
            assert_eq!(span.to_string().parse::<TracingSpan>().unwrap(), span);
            assert_eq!(TracingSpan::try_from(i64::from(bits)).unwrap(), span);
        }

        assert_eq!(TracingSpan::NONE.to_string(), "None");
        assert_eq!(TracingSpan::ALL.to_string(), "All");
        assert_eq!(TracingSpan::default().to_string(), "Enter | Exit | Close");
        assert_eq!(
            "new | CLOSE".parse::<TracingSpan>().unwrap(),
            TracingSpan::NEW | TracingSpan::CLOSE
        );
        assert_eq!("ALL".parse::<TracingSpan>().unwrap(), TracingSpan::ALL);
        assert!(TracingSpan::try_from(16).is_err());
        assert!(TracingSpan::try_from(-1).is_err());
        assert_eq!(
            "new | later"
                .parse::<TracingSpan>()
                .unwrap_err()
                .to_string(),
            "invalid span events: later (expected none or new or enter or exit or close or all)"
        );

        let events = FmtSpan::from(TracingSpan::NEW | TracingSpan::EXIT);
        assert_eq!(events, FmtSpan::NEW | FmtSpan::EXIT);
    }

    #[test]
    fn config_enums_read_names_ignoring_case_and_numbers() {
        for &level in LoggingLevel::ALL {
            assert_eq!(
                level.name().to_uppercase().parse::<LoggingLevel>().unwrap(),
                level
            );
        }

        assert_eq!(LoggingLevel::try_from(0).unwrap(), LoggingLevel::Off);
        assert_eq!(LoggingLevel::try_from(5).unwrap(), LoggingLevel::Error);
        assert_eq!(LoggingFormat::try_from(3).unwrap(), LoggingFormat::Json);
        assert_eq!(
            "loud".parse::<LoggingLevel>().unwrap_err().to_string(),
            "invalid log level: loud (expected off or trace or debug or info or warn or error)"
        );
        assert_eq!(
            LoggingFormat::try_from(0).unwrap_err().to_string(),
            "invalid log format: 0 (expected compact or pretty or json)"
        );

        let config: LoggingConfig = toml::from_str("level = 3\nformat = 'Pretty'").unwrap();
        assert_eq!(
            (config.level, config.format),
            (LoggingLevel::Info, LoggingFormat::Pretty)
        );
        assert!(
            toml::to_string(&config)
                .unwrap()
                .contains("format = \"pretty\"")
        );
    }

    #[rstest]
    #[case("watchtower.log", "watchtower")]
    #[case("logs/app.txt", "app")]
    #[case(".b", "b")]
    #[case("", "watchtower")]
    fn log_files_are_named_after_the_stem(#[case] file: &str, #[case] prefix: &str) {
        assert_eq!(LoggingConfig::log_file_prefix(Path::new(file)), prefix);
    }

    #[rstest]
    #[case(LoggingFormat::Compact)]
    #[case(LoggingFormat::Pretty)]
    #[case(LoggingFormat::Json)]
    fn timestamps_give_their_offset_from_utc(#[case] format: LoggingFormat) {
        let output = logged(&LoggingConfig {
            format,
            ..LoggingConfig::default()
        });

        let from = output
            .find("\"timestamp\":\"")
            .map_or(0, |at| at + "\"timestamp\":\"".len());

        let start = from + output[from..].find(|c: char| c.is_ascii_digit()).unwrap();
        let timestamp = &output[start..start + "2026-01-31T18:05:09.123456-05:00".len()];
        let offset = &timestamp["2026-01-31T18:05:09.123456".len()..];
        assert!(offset.starts_with(['+', '-']), "{output}");
        assert_eq!(offset.find(':'), Some(3), "{output}");
    }

    #[rstest]
    #[case(LoggingFormat::Compact)]
    #[case(LoggingFormat::Pretty)]
    #[case(LoggingFormat::Json)]
    fn timestamps_use_the_configured_format(#[case] format: LoggingFormat) {
        let output = logged(&LoggingConfig {
            format,
            timestamp_format: "at %Y!".parse().unwrap(),
            ..LoggingConfig::default()
        });

        let start = output.find("at ").unwrap() + "at ".len();
        let (year, _) = output[start..].split_once('!').unwrap();
        assert_eq!(year.len(), 4, "{output}");
        assert!(year.chars().all(|c| c.is_ascii_digit()), "{output}");
    }

    #[rstest]
    #[case("%")]
    #[case("%H:%")]
    #[case("%Y-%E")]
    fn unusable_timestamp_formats_are_rejected(#[case] format: &str) {
        assert!(format.parse::<TimestampFormat>().is_err());
        assert!(toml::from_str::<LoggingConfig>(&format!("timestamp_format = '{format}'")).is_err());
    }

    #[test]
    fn an_empty_timestamp_format_is_the_default() {
        assert_eq!(
            " ".parse::<TimestampFormat>().unwrap(),
            TimestampFormat::default()
        );
        assert_eq!(
            TimestampFormat::DEFAULT.parse::<TimestampFormat>().unwrap(),
            TimestampFormat::default()
        );
        assert_eq!(
            " %H:%M ".parse::<TimestampFormat>().unwrap().as_str(),
            "%H:%M"
        );
    }

    fn enables(filter: &Targets, target: &str, level: tracing::Level) -> bool {
        filter.would_enable(target, &level)
    }

    #[rstest]
    #[case(LoggingLevel::Error)]
    #[case(LoggingLevel::Warn)]
    #[case(LoggingLevel::Info)]
    #[case(LoggingLevel::Debug)]
    #[case(LoggingLevel::Trace)]
    fn every_target_logs_at_the_configured_level(#[case] level: LoggingLevel) {
        use tracing::Level;
        let filter = log_filter(level, None);
        let configured = LevelFilter::from(level);
        assert_eq!(most_detailed(&filter), configured);
        for target in [
            "watch_tower",
            "watch_tower_ui::search::pane",
            "watch_tower_tail",
            "gpui::window",
            "fontdb",
            "usvg::parser",
            "notify",
            "grep_regex",
            "globset",
        ] {
            for event in [Level::ERROR, Level::WARN, Level::INFO, Level::DEBUG, Level::TRACE] {
                assert_eq!(
                    enables(&filter, target, event),
                    event <= configured,
                    "{target} {event}"
                );
            }
        }
    }

    #[test]
    fn off_writes_nothing() {
        use tracing::Level;
        let off = log_filter(LoggingLevel::Off, None);
        assert_eq!(most_detailed(&off), LevelFilter::OFF);
        assert!(!enables(&off, "watch_tower", Level::ERROR));
        assert!(!enables(&off, "gpui", Level::ERROR));
    }

    #[test]
    fn the_environment_overrides_the_configured_level() {
        use tracing::Level;
        let level: Targets = "debug".parse().unwrap();
        let filter = log_filter(LoggingLevel::Warn, Some(&level));
        assert!(enables(&filter, "watch_tower_ui", Level::DEBUG));
        assert!(!enables(&filter, "watch_tower_ui", Level::TRACE));
        assert!(enables(&filter, "gpui", Level::DEBUG));
        assert!(!enables(&filter, "gpui", Level::TRACE));
        let off: Targets = "off".parse().unwrap();
        assert_eq!(
            most_detailed(&log_filter(LoggingLevel::Debug, Some(&off))),
            LevelFilter::OFF
        );

        let directives: Targets = "watch_tower_ipc=trace,notify=debug".parse().unwrap();
        let filter = log_filter(LoggingLevel::Warn, Some(&directives));
        assert!(enables(&filter, "watch_tower_ipc::client", Level::TRACE));
        assert!(enables(&filter, "watch_tower_ui", Level::WARN));
        assert!(!enables(&filter, "watch_tower_ui", Level::INFO));
        assert!(enables(&filter, "notify::fsevent", Level::DEBUG));
        assert!(enables(&filter, "gpui", Level::WARN));
        assert!(!enables(&filter, "gpui", Level::INFO));
        assert_eq!(most_detailed(&filter), LevelFilter::TRACE);
    }

    #[rstest]
    #[case(LoggingFormat::Compact)]
    #[case(LoggingFormat::Pretty)]
    fn text_lines_name_the_process(#[case] format: LoggingFormat) {
        set_process_role("tester");
        let output = logged(&LoggingConfig {
            format,
            ..LoggingConfig::default()
        });

        assert!(
            output.contains(&format!(" tester[{}]", std::process::id())),
            "{output}"
        );
    }

    #[test]
    fn json_lines_name_the_process() {
        set_process_role("tester");
        let output = logged(&LoggingConfig {
            format: LoggingFormat::Json,
            ..LoggingConfig::default()
        });

        assert!(
            output.starts_with(&format!(
                "{{\"pid\":{},\"role\":\"tester\",",
                std::process::id()
            )),
            "{output}"
        );
        assert!(output.contains("\"timestamp\""), "{output}");
    }

    #[test]
    fn picking_a_level_ends_the_environment_override() {
        let value = EnvOverride::Valid(Box::new("trace".parse().unwrap()));
        let level = |ignored| {
            most_detailed(&log_filter(
                LoggingLevel::Warn,
                valid_override(&value, ignored),
            ))
        };

        assert_eq!(level(false), LevelFilter::TRACE);
        assert_eq!(level(true), LevelFilter::WARN);
    }

    #[rstest]
    fn changing_the_format_keeps_open_spans(
        #[values(LoggingFormat::Compact, LoggingFormat::Pretty, LoggingFormat::Json)] from: LoggingFormat,
        #[values(LoggingFormat::Compact, LoggingFormat::Pretty, LoggingFormat::Json)] to: LoggingFormat,
    ) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let layer = |format| {
            let config = LoggingConfig {
                format,
                ..LoggingConfig::default()
            };

            config.build_layer(
                log_filter(config.level, None),
                Mutex::new(file.reopen().unwrap()),
            )
        };

        let (reloadable, handle) = reload::Layer::new(layer(from));
        subscriber::with_default(Registry::default().with(reloadable), || {
            let _span = tracing::error_span!("connection", number = 7).entered();
            handle.reload(layer(to)).unwrap();
            tracing::warn!("hello");
        });

        let output = std::fs::read_to_string(file.path()).unwrap();
        assert!(output.contains("hello"), "{output}");
        assert!(output.contains("connection"), "{output}");
        assert!(output.contains("number"), "{output}");
        assert!(output.ends_with('\n'), "{output}");
    }

    fn logged(config: &LoggingConfig) -> String {
        logged_by(config, || tracing::warn!("hello"))
    }

    fn logged_by(config: &LoggingConfig, log: impl FnOnce()) -> String {
        let file = tempfile::NamedTempFile::new().unwrap();
        let layer = config.build_layer(config.filter(), Mutex::new(file.reopen().unwrap()));
        subscriber::with_default(Registry::default().with(layer), log);
        std::fs::read_to_string(file.path()).unwrap()
    }
}
