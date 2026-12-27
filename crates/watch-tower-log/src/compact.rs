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
use tracing_subscriber::registry::{LookupSpan, Scope};

const STYLE: TextStyle = TextStyle {
    separator: " ",
    assign: "=",
};

/// One line per event.
#[derive(Debug, Clone)]
pub struct CompactLine<T: FormatTime>(pub T);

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

        write!(writer, "{}", Fields::of_event(event).text(STYLE))?;
        for span in ctx.event_scope().into_iter().flat_map(Scope::from_root) {
            let fields = Fields::of_span(&span);
            if !fields.is_empty() {
                write!(writer, " {}", fields.text(STYLE))?;
            }
        }

        writeln!(writer)
    }
}
