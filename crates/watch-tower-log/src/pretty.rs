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

use crate::fields::{Fields, TextStyle};
use std::fmt;
use std::thread;
use tracing::{Event, Subscriber};
use tracing_log::NormalizeEvent as _;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

const STYLE: TextStyle = TextStyle {
    separator: ", ",
    assign: ": ",
};

/// Several lines per event, then an empty one.
#[derive(Debug, Clone)]
pub struct PrettyLines<T: FormatTime>(pub T);

impl<S, N, T> FormatEvent<S, N> for PrettyLines<T>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
    T: FormatTime,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        writer.write_str("  ")?;
        self.0.format_time(&mut writer)?;
        writeln!(
            writer,
            " {:>5} {}: {}",
            metadata.level(),
            metadata.target(),
            Fields::of_event(event).text(STYLE)
        )?;

        writer.write_str("    ")?;
        if let Some(file) = metadata.file() {
            write!(writer, "at {file}")?;
            if let Some(line) = metadata.line() {
                write!(writer, ":{line}")?;
            }

            writer.write_char(' ')?;
        }

        writer.write_str("on ")?;
        let thread = thread::current();
        if let Some(name) = thread.name() {
            write!(writer, "{name} ")?;
        }

        writeln!(writer, "{:?}", thread.id())?;
        for span in ctx.event_scope().into_iter().flatten() {
            write!(
                writer,
                "    in {}::{}",
                span.metadata().target(),
                span.name()
            )?;

            let fields = Fields::of_span(&span);
            if !fields.is_empty() {
                write!(writer, " with {}", fields.text(STYLE))?;
            }

            writeln!(writer)?;
        }

        writeln!(writer)
    }
}
