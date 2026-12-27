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

use crate::fields::Fields;
use crate::process::process_role;
use serde::ser::{Serialize, SerializeMap as _, Serializer};
use std::fmt;
use std::process;
use std::thread;
use tracing::{Event, Subscriber};
use tracing_log::NormalizeEvent as _;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::{LookupSpan, SpanRef};

/// One JSON object per line.
#[derive(Debug, Clone)]
pub struct JsonLine<T: FormatTime>(pub T);

#[derive(serde::Serialize)]
struct Record<'a> {
    pid: u32,
    role: &'a str,
    timestamp: &'a str,
    level: &'a str,
    fields: EventFields,
    target: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    filename: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<Span>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spans: Option<Vec<Span>>,
    #[serde(rename = "threadName", skip_serializing_if = "Option::is_none")]
    thread_name: Option<&'a str>,
    #[serde(rename = "threadId")]
    thread_id: String,
}

struct EventFields(Fields);

impl Serialize for EventFields {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.json())
    }
}

struct Span {
    fields: Fields,
    name: &'static str,
}

impl Span {
    fn new<S>(span: &SpanRef<'_, S>) -> Self
    where
        S: for<'lookup> LookupSpan<'lookup>,
    {
        Self {
            fields: Fields::of_span(span),
            name: span.name(),
        }
    }
}

impl Serialize for Span {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = self.fields.json();
        fields.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut map = serializer.serialize_map(None)?;
        for (name, value) in &fields {
            map.serialize_entry(name, value)?;
        }

        map.serialize_entry("name", self.name)?;
        map.end()
    }
}

impl<S, N, T> FormatEvent<S, N> for JsonLine<T>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
    T: FormatTime,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        let mut timestamp = String::new();
        self.0.format_time(&mut Writer::new(&mut timestamp))?;
        let span = ctx
            .event_scope()
            .and_then(|mut scope| scope.next())
            .map(|span| Span::new(&span));

        // The open spans, which for a span's own events aren't its parents.
        let spans = span.is_some().then(|| {
            ctx.lookup_current()
                .iter()
                .flat_map(|span| span.scope().from_root())
                .map(|span| Span::new(&span))
                .collect()
        });

        let thread = thread::current();
        let record = Record {
            pid: process::id(),
            role: process_role(),
            timestamp: &timestamp,
            level: metadata.level().as_str(),
            fields: EventFields(Fields::of_event(event)),
            target: metadata.target(),
            filename: metadata.file(),
            line_number: metadata.line(),
            span,
            spans,
            thread_name: thread.name(),
            thread_id: format!("{:?}", thread.id()),
        };

        writeln!(
            writer,
            "{}",
            serde_json::to_string(&record).map_err(|_| fmt::Error)?
        )
    }
}
