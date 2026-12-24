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

use serde_json::Value as Json;
use std::error::Error;
use std::fmt::{self, Debug, Display, Write as _};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::field::RecordFields;
use tracing_subscriber::fmt::FormatFields;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::{LookupSpan, SpanRef};

#[derive(Debug, Clone)]
enum Value {
    Text(String),
    Debug(String),
    Float(f64),
    Json(Json),
    Error {
        message: String,
        sources: Vec<String>,
    },
}

/// The fields of an event or a span, in the order they were recorded.
#[derive(Debug, Clone, Default)]
pub struct Fields(Vec<(&'static str, Value)>);

impl Fields {
    pub fn of_event(event: &Event<'_>) -> Self {
        let mut fields = Self::default();
        event.record(&mut fields);
        fields
    }

    pub fn of_span<S>(span: &SpanRef<'_, S>) -> Self
    where
        S: for<'lookup> LookupSpan<'lookup>,
    {
        span.extensions().get::<Self>().cloned().unwrap_or_default()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub const fn text(&self, style: TextStyle) -> FieldText<'_> {
        FieldText {
            fields: self,
            style,
        }
    }

    pub fn json(&self) -> Vec<(String, Json)> {
        let mut entries = Vec::with_capacity(self.0.len());
        for (name, value) in &self.0 {
            let name = plain_name(name);
            match value {
                Value::Text(text) | Value::Debug(text) => entries.push((name.to_owned(), text.as_str().into())),
                Value::Float(value) => entries.push((name.to_owned(), (*value).into())),
                Value::Json(value) => entries.push((name.to_owned(), value.clone())),
                Value::Error { message, sources } => {
                    entries.push((name.to_owned(), message.as_str().into()));
                    if !sources.is_empty() {
                        entries.push((format!("{name}.sources"), sources.as_slice().into()));
                    }
                }
            }
        }
        entries
    }

    fn set(&mut self, field: &Field, value: Value) {
        match self.0.iter_mut().find(|(name, _)| *name == field.name()) {
            Some((_, current)) => *current = value,
            None => self.0.push((field.name(), value)),
        }
    }
}

impl Visit for Fields {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.set(field, Value::Float(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.set(field, Value::Json(value.into()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set(field, Value::Json(value.into()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.set(field, Value::Json(value.into()));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.set(field, Value::Text(value.to_owned()));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        let mut sources = Vec::new();
        let mut source = value.source();
        while let Some(error) = source {
            sources.push(error.to_string());
            source = error.source();
        }
        self.set(
            field,
            Value::Error {
                message: value.to_string(),
                sources,
            },
        );
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.set(field, Value::Debug(format!("{value:?}")));
    }
}

fn plain_name(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    pub separator: &'static str,
    pub assign: &'static str,
}

#[derive(Debug)]
pub struct FieldText<'a> {
    fields: &'a Fields,
    style: TextStyle,
}

impl Display for FieldText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let TextStyle { separator, assign } = self.style;
        // The `log.` fields of a record from the `log` crate are its metadata,
        // which the line already shows.
        let shown = self
            .fields
            .0
            .iter()
            .filter(|(name, _)| !name.starts_with("log."));
        for (ix, (name, value)) in shown.enumerate() {
            if ix > 0 {
                f.write_str(separator)?;
            }
            let name = plain_name(name);
            if name != "message" {
                write!(f, "{name}{assign}")?;
            }
            match value {
                Value::Text(text) | Value::Debug(text) if name == "message" => write!(f, "{}", Escaped(text))?,
                Value::Text(text) => write!(f, "{text:?}")?,
                Value::Debug(text) => f.write_str(text)?,
                Value::Float(value) => write!(f, "{value:?}")?,
                Value::Json(value) => write!(f, "{value}")?,
                Value::Error { message, sources } => {
                    write!(f, "{}", Escaped(message))?;
                    if !sources.is_empty() {
                        write!(f, "{separator}{name}.sources{assign}")?;
                        let mut list = f.debug_list();
                        for source in sources {
                            list.entry(&format_args!("{}", Escaped(source)));
                        }
                        list.finish()?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Text with its terminal control characters escaped, so that a logged
/// message can't control the terminal it is read in.
struct Escaped<'a>(&'a str);

impl Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0.chars() {
            match c {
                '\x07' | '\x08' | '\x0c' | '\x1b' | '\x7f' => write!(f, "\\x{:02x}", u32::from(c))?,
                '\u{80}'..='\u{9f}' => write!(f, "\\u{{{:x}}}", u32::from(c))?,
                _ => f.write_char(c)?,
            }
        }
        Ok(())
    }
}

/// Keeps the fields of each span for the formats in this crate, which show no
/// span fields without this layer below them.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpanFields;

impl<S> Layer<S> for SpanFields
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut fields = Fields::default();
            attributes.record(&mut fields);
            span.extensions_mut().replace(fields);
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(fields) = span.extensions_mut().get_mut::<Fields>()
        {
            values.record(fields);
        }
    }
}

/// Stops the `fmt` layer from keeping its own text of each span's fields,
/// which the formats in this crate don't read.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoFieldText;

impl<'writer> FormatFields<'writer> for NoFieldText {
    fn format_fields<R: RecordFields>(&self, _: Writer<'writer>, _: R) -> fmt::Result {
        Ok(())
    }
}
