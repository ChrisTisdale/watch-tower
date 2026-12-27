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

use super::*;
use std::error::Error;
use std::fmt::{self, Display};
use std::fs;
use std::sync::Mutex;
use std::thread;
use tracing::field::Empty;
use tracing::subscriber;
use tracing_subscriber::fmt::format::{FmtSpan, Writer};
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::{FormatEvent, layer};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::{Layer as _, Registry};

const FILE: &str = file!();
const TARGET: &str = module_path!();

struct Noon;

impl FormatTime for Noon {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        w.write_str("12:00")
    }
}

#[derive(Debug)]
struct Failure(&'static str, Option<Box<Self>>);

impl Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.1
            .as_deref()
            .map(|source| -> &(dyn Error + 'static) { source })
    }
}

fn logged<E>(format: E, spans: FmtSpan, log: impl FnOnce()) -> String
where
    E: FormatEvent<Registry, NoFieldText> + Send + Sync + 'static,
{
    let file = tempfile::NamedTempFile::new().unwrap();
    let layer = SpanFields.and_then(
        layer()
            .with_span_events(spans)
            .fmt_fields(NoFieldText)
            .event_format(format)
            .with_ansi(false)
            .with_writer(Mutex::new(file.reopen().unwrap())),
    );

    subscriber::with_default(Registry::default().with(layer), log);
    fs::read_to_string(file.path()).unwrap()
}

fn log_everything() -> u32 {
    let outer = tracing::error_span!("outer", number = 1, late = Empty);
    outer.record("late", "yes");
    let _outer = outer.entered();
    let _inner = tracing::error_span!("inner").entered();
    let failure = Failure("top", Some(Box::new(Failure("cause", None))));
    let error: &(dyn Error + 'static) = &failure;
    let line = line!() + 1;
    tracing::warn!(text = "a \"b\"", debug = ?Some(1), yes = true, ratio = 0.5, error, "bell \x07");
    line
}

fn thread_name() -> String {
    thread::current().name().unwrap().to_owned()
}

#[test]
fn compact_writes_one_line() {
    let mut line = 0;
    let output = logged(CompactLine(Noon), FmtSpan::NONE, || line = log_everything());
    let (name, id) = (thread_name(), format!("{:0>2?}", thread::current().id()));
    assert_eq!(
        output,
        format!(
            "12:00  WARN {name} {id} outer:inner: {TARGET}: {FILE}:{line}: bell \\x07 text=\"a \\\"b\\\"\" \
             debug=Some(1) yes=true ratio=0.5 error=top error.sources=[cause] number=1 late=\"yes\"\n"
        )
    );
}

#[test]
fn pretty_writes_the_source_and_each_span_on_their_own_lines() {
    let mut line = 0;
    let output = logged(PrettyLines(Noon), FmtSpan::NONE, || line = log_everything());
    let (name, id) = (thread_name(), thread::current().id());
    assert_eq!(
        output,
        format!(
            "  12:00  WARN {TARGET}: bell \\x07, text: \"a \\\"b\\\"\", debug: Some(1), yes: true, ratio: 0.5, \
             error: top, error.sources: [cause]\n    at {FILE}:{line} on {name} {id:?}\n    in {TARGET}::inner\n    \
             in {TARGET}::outer with number: 1, late: \"yes\"\n\n"
        )
    );
}

#[test]
fn json_writes_typed_values() {
    let mut line = 0;
    let output = logged(JsonLine(Noon), FmtSpan::NONE, || line = log_everything());
    let (name, id) = (thread_name(), thread::current().id());
    let outer = r#"{"late":"yes","number":1,"name":"outer"}"#;
    let expected = [
        format!(
            r#"{{"pid":{},"role":"","timestamp":"12:00","level":"WARN","#,
            std::process::id()
        ),
        r#""fields":{"message":"bell \u0007","text":"a \"b\"","debug":"Some(1)","yes":true,"ratio":0.5,"#.to_owned(),
        r#""error":"top","error.sources":["cause"]},"#.to_owned(),
        format!(r#""target":"{TARGET}","filename":{FILE:?},"line_number":{line},"#),
        format!(r#""span":{{"name":"inner"}},"spans":[{outer},{{"name":"inner"}}],"#),
        format!(r#""threadName":"{name}","threadId":"{id:?}"}}"#),
    ];

    assert_eq!(output, format!("{}\n", expected.concat()));
}

#[test]
fn a_long_thread_name_does_not_indent_other_compact_lines() {
    let output = logged(CompactLine(Noon), FmtSpan::NONE, || {
        for name in ["a thread with a long name", "short"] {
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            let (done, logged) = std::sync::mpsc::channel();
            thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || {
                    tracing::dispatcher::with_default(&dispatch, || tracing::warn!("hello"));
                    done.send(()).unwrap();
                })
                .unwrap();

            logged
                .recv_timeout(std::time::Duration::from_secs(10))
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
fn span_events_name_their_span() {
    let spans = || drop(tracing::error_span!("connection", number = 7).entered());
    let compact = logged(CompactLine(Noon), FmtSpan::NEW | FmtSpan::CLOSE, spans);
    let lines: Vec<&str> = compact.lines().collect();
    assert_eq!(lines.len(), 2, "{compact}");
    assert!(
        lines[0].contains(" connection: ") && lines[0].ends_with(": new number=7"),
        "{compact}"
    );
    assert!(
        lines[1].contains(": close time.busy=") && lines[1].ends_with(" number=7"),
        "{compact}"
    );
}
