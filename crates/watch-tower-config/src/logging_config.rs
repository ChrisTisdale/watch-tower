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
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id};
use tracing::{Event, Subscriber, debug, subscriber, warn};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_log::{LogTracer, NormalizeEvent as _, log};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::format::{DefaultFields, FmtSpan, Format, Json, JsonFields, Pretty, Writer};
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, FormattedFields};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::{ExtensionsMut, LookupSpan, Scope};
use tracing_subscriber::{Layer, Registry, reload};
use watch_tower_directories::AppDirectories;

const SPANS: &str = "none or new or enter or exit or close or all";

/// The environment variable that overrides the configured level.
pub const LOG_ENV_VAR: &str = "WATCH_TOWER_LOG";

static PROCESS_ROLE: RwLock<&'static str> = RwLock::new("");

/// Sets the process role written on every log line.
pub fn set_process_role(role: &'static str) {
    if let Ok(mut current) = PROCESS_ROLE.write() {
        *current = role;
    }
}

/// An error as a log field, with its sources.
#[must_use]
pub fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}

fn process_role() -> &'static str {
    PROCESS_ROLE.read().map_or("", |role| *role)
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

#[derive(Debug, Clone)]
struct ProcessTimer(TimestampFormat);

impl FormatTime for ProcessTimer {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        self.0.format_time(w)?;
        write!(w, " {}[{}]", process_role(), std::process::id())
    }
}

/// The compact format of `tracing-subscriber`, except that it pads every thread
/// name to the longest one seen, so one long name indents all later lines.
struct CompactLine<T: FormatTime>(T);

impl<S, N, T> FormatEvent<S, N> for CompactLine<T>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
    T: FormatTime,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        self.0.format_time(&mut writer)?;
        write!(writer, " {:>5} ", metadata.level())?;
        let thread = thread::current();
        if let Some(name) = thread.name() {
            write!(writer, "{name} ")?;
        }
        write!(writer, "{:0>2?} ", thread.id())?;
        let mut in_span = false;
        for span in ctx.event_scope().into_iter().flat_map(Scope::from_root) {
            in_span = true;
            write!(writer, "{}:", span.name())?;
        }
        if in_span {
            writer.write_char(' ')?;
        }
        write!(writer, "{}: ", metadata.target())?;
        if let Some(file) = metadata.file() {
            write!(writer, "{file}:")?;
        }
        if let Some(line) = metadata.line() {
            write!(writer, "{line}:")?;
        }
        if metadata.file().is_some() || metadata.line().is_some() {
            writer.write_char(' ')?;
        }
        ctx.format_fields(writer.by_ref(), event)?;
        for span in ctx.event_scope().into_iter().flat_map(Scope::from_root) {
            if let Some(fields) = span.extensions().get::<FormattedFields<N>>()
                && !fields.is_empty()
            {
                write!(writer, " {fields}")?;
            }
        }
        writeln!(writer)
    }
}

struct SpanFields;

impl<S> Layer<S> for SpanFields
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut extensions = span.extensions_mut();
            store_fields(&DefaultFields::new(), attributes, &mut extensions);
            store_fields(&Pretty::default(), attributes, &mut extensions);
            store_fields(&JsonFields::new(), attributes, &mut extensions);
        }
    }
}

fn store_fields<F>(format: &F, attributes: &Attributes<'_>, extensions: &mut ExtensionsMut<'_>)
where
    F: for<'writer> FormatFields<'writer> + 'static,
{
    let mut fields = FormattedFields::<F>::new(String::new());
    if format.format_fields(fields.as_writer(), attributes).is_ok() {
        extensions.replace(fields);
    }
}

struct JsonWithProcess(Format<Json, TimestampFormat>);

impl<S, N> FormatEvent<S, N> for JsonWithProcess
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let mut line = String::new();
        self.0.format_event(ctx, Writer::new(&mut line), event)?;
        match line.strip_prefix('{') {
            Some(rest) => write!(
                writer,
                "{{\"pid\":{},\"role\":\"{}\",{rest}",
                std::process::id(),
                process_role()
            ),
            None => writer.write_str(&line),
        }
    }
}

const DEFAULT_LOG_FILE: &str = "watchtower.log";

/// Every log file ends in this, so retention never deletes other files.
const LOG_FILE_SUFFIX: &str = "log";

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
        Info = 3 => "info",
        /// Warnings and errors.
        #[default]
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
        Self::NONE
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
    /// How often a new diagnostic log file is started, by UTC.
    pub enum RotationType("log rotation") {
        /// A new file each hour.
        Hourly = 1 => "hourly",
        /// A new file each day.
        #[default]
        Daily = 2 => "daily",
    }
}

impl From<RotationType> for Rotation {
    fn from(value: RotationType) -> Self {
        match value {
            RotationType::Hourly => Self::HOURLY,
            RotationType::Daily => Self::DAILY,
        }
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

type LoggingLayer = Box<dyn Layer<Registry> + Send + Sync>;
type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;
type ReloadHandle = reload::Handle<LoggingLayer, Registry>;

static LOGGER: OnceLock<Mutex<ReloadHandle>> = OnceLock::new();

#[derive(Clone)]
struct DynamicWriter(SharedWriter);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for DynamicWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Write for DynamicWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("logging writer poisoned"))?
            .write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("logging writer poisoned"))?
            .flush()
    }
}

const fn default_max_log_files() -> usize {
    5
}

fn default_logging_file() -> PathBuf {
    PathBuf::from(DEFAULT_LOG_FILE)
}

/// A valid [`jiff::fmt::strtime`] format.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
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
pub struct LoggingConfig {
    /// The most detailed level of message written.
    #[serde(default)]
    pub level: LoggingLevel,
    /// How often a new log file is started.
    #[serde(default)]
    pub rotation: RotationType,
    /// How messages are formatted.
    #[serde(default)]
    pub format: LoggingFormat,
    /// The name of the log file.
    #[serde(default = "default_logging_file")]
    pub file: PathBuf,
    /// How the time of each message is written.
    #[serde(default)]
    pub timestamp_format: TimestampFormat,
    /// Where logs are written; `None` means the application's log directory.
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
        let (writer, writer_error) = match app_directories
            .ok_or(LoggingError::NoLogDirectory)
            .and_then(|dirs| self.build_writer(dirs, &filter))
        {
            Ok(writer) => (writer, None),
            Err(err) => {
                let stderr: Box<dyn Write + Send> = Box::new(io::stderr());
                (stderr, Some(err))
            }
        };
        let max_level = most_detailed(&filter);
        let layer = self.build_layer(filter, DynamicWriter(Arc::new(Mutex::new(writer))));
        let (layer, handle) = reload::Layer::new(layer);
        subscriber::set_global_default(Registry::default().with(layer)).context(SetGlobalDefaultSnafu)?;
        LOGGER
            .set(Mutex::new(handle))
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
        let logger = logger.lock().map_err(|_| LoggingError::ReloadFailed)?;
        let filter = self.filter();
        let max_level = most_detailed(&filter);
        let writer = Arc::new(Mutex::new(self.build_writer(app_directories, &filter)?));
        let layer = self.build_layer(filter, DynamicWriter(writer));
        logger
            .reload(layer)
            .map_err(|_| LoggingError::ReloadFailed)?;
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
    ) -> Result<Box<dyn Write + Send>, LoggingError> {
        if most_detailed(filter) == LevelFilter::OFF {
            Ok(Box::new(io::sink()))
        } else {
            Ok(Box::new(self.rolling_appender(app_directories)?))
        }
    }

    fn build_layer(&self, filter: Targets, writer: DynamicWriter) -> LoggingLayer {
        let span = self.tracing_span.into();
        let filter = filter.and_then(SpanFields);
        let timer = ProcessTimer(self.timestamp_format.clone());
        match self.format {
            LoggingFormat::Compact => filter
                .and_then(
                    tracing_subscriber::fmt::layer()
                        .with_span_events(span)
                        .event_format(CompactLine(timer))
                        .with_ansi(false)
                        .with_writer(writer),
                )
                .boxed(),
            LoggingFormat::Pretty => filter
                .and_then(
                    tracing_subscriber::fmt::layer()
                        .pretty()
                        .with_timer(timer)
                        .with_ansi(false)
                        .with_writer(writer)
                        .with_file(true)
                        .with_line_number(true)
                        .with_thread_ids(true)
                        .with_thread_names(true)
                        .with_target(true)
                        .with_span_events(span),
                )
                .boxed(),
            LoggingFormat::Json => {
                let format = tracing_subscriber::fmt::format()
                    .json()
                    .with_timer(self.timestamp_format.clone())
                    .with_ansi(false)
                    .with_file(true)
                    .with_line_number(true)
                    .with_thread_ids(true)
                    .with_thread_names(true)
                    .with_target(true);
                filter
                    .and_then(
                        tracing_subscriber::fmt::layer()
                            .json()
                            .with_span_events(span)
                            .event_format(JsonWithProcess(format))
                            .with_writer(writer),
                    )
                    .boxed()
            }
        }
    }

    fn rolling_appender(&self, app_directories: &AppDirectories) -> Result<RollingFileAppender, LoggingError> {
        let log_dir = self
            .logging_path
            .as_ref()
            .unwrap_or(&app_directories.log_dir);
        Self::absolute(log_dir)?;
        let dir = self.log_directory(app_directories);
        Self::create_directory_if_necessary(&dir).context(CreateLogDirectorySnafu { path: &dir })?;
        RollingFileAppender::builder()
            .rotation(self.rotation.into())
            .max_log_files(self.max_log_files)
            .filename_prefix(Self::log_file_prefix(&self.file))
            .filename_suffix(LOG_FILE_SUFFIX)
            .build(&dir)
            .context(CreateAppenderSnafu { path: dir })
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

    #[test]
    fn logging_configuration_roundtrips_and_missing_fields_default() {
        let config = LoggingConfig {
            level: LoggingLevel::Debug,
            rotation: RotationType::Hourly,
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

    #[test]
    fn every_span_combination_round_trips_through_text_and_numbers() {
        for bits in 0..=15_u8 {
            let span = TracingSpan::from_bits(bits).unwrap();
            assert_eq!(span.to_string().parse::<TracingSpan>().unwrap(), span);
            assert_eq!(TracingSpan::try_from(i64::from(bits)).unwrap(), span);
        }
        assert_eq!(TracingSpan::NONE.to_string(), "None");
        assert_eq!(TracingSpan::ALL.to_string(), "All");
        assert_eq!(TracingSpan::default(), TracingSpan::NONE);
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
        assert_eq!(RotationType::try_from(1).unwrap(), RotationType::Hourly);
        assert_eq!(LoggingFormat::try_from(3).unwrap(), LoggingFormat::Json);
        assert_eq!(
            "loud".parse::<LoggingLevel>().unwrap_err().to_string(),
            "invalid log level: loud (expected off or trace or debug or info or warn or error)"
        );
        assert_eq!(
            LoggingFormat::try_from(0).unwrap_err().to_string(),
            "invalid log format: 0 (expected compact or pretty or json)"
        );
        let config: LoggingConfig = toml::from_str("level = 3\nformat = 'Pretty'\nrotation = 'hourly'").unwrap();
        assert_eq!(
            (config.level, config.format, config.rotation),
            (
                LoggingLevel::Info,
                LoggingFormat::Pretty,
                RotationType::Hourly
            )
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
    fn log_files_always_use_a_stem_prefix_and_log_suffix(#[case] file: &str, #[case] prefix: &str) {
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

    #[test]
    fn a_long_thread_name_does_not_indent_other_compact_lines() {
        let output = logged_by(&LoggingConfig::default(), || {
            for name in ["a thread with a long name", "short"] {
                thread::Builder::new()
                    .name(name.to_owned())
                    .spawn({
                        let dispatch = tracing::dispatcher::get_default(Clone::clone);
                        move || tracing::dispatcher::with_default(&dispatch, || tracing::warn!("hello"))
                    })
                    .unwrap()
                    .join()
                    .unwrap();
            }
        });
        assert!(
            output.contains("  WARN a thread with a long name ThreadId("),
            "{output}"
        );
        assert!(output.contains("  WARN short ThreadId("), "{output}");
    }

    #[test]
    fn compact_lines_show_the_source_and_the_open_spans() {
        let output = logged_by(&LoggingConfig::default(), || {
            let _outer = tracing::error_span!("outer", number = 1).entered();
            let _inner = tracing::error_span!("inner").entered();
            tracing::warn!(key = "value", "hello");
        });
        assert!(
            output.contains(&format!(" outer:inner: {}: {}:", module_path!(), file!())),
            "{output}"
        );
        assert!(
            output.ends_with(": hello key=\"value\" number=1\n"),
            "{output}"
        );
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
            let writer: Box<dyn Write + Send> = Box::new(file.reopen().unwrap());
            config.build_layer(
                log_filter(config.level, None),
                DynamicWriter(Arc::new(Mutex::new(writer))),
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
        let writer: Box<dyn Write + Send> = Box::new(file.reopen().unwrap());
        let layer = config.build_layer(config.filter(), DynamicWriter(Arc::new(Mutex::new(writer))));
        subscriber::with_default(Registry::default().with(layer), log);
        std::fs::read_to_string(file.path()).unwrap()
    }
}
