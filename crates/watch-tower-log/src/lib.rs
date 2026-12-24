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

//! The formats and files of the diagnostic log.
//!
//! [`SpanFields`] keeps the fields of each span as values, which every format
//! reads, so the format can change while a span is open. The formats of
//! `tracing-subscriber` keep text only they can read, and panic without it.

mod background;
mod compact;
mod fields;
mod json;
mod pretty;
mod process;
mod rolling_log_file;

pub use background::in_background;
pub use compact::CompactLine;
pub use fields::{NoFieldText, SpanFields};
pub use json::JsonLine;
pub use pretty::PrettyLines;
pub use process::{ProcessTimer, set_process_role};
pub use rolling_log_file::{MAX_LOG_FILE_BYTES, RollingLogFile};
pub use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};

#[cfg(test)]
mod tests;
