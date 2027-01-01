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

//! Log files for trying out the app by hand, the same on every run.

use crate::WORKSPACE_ROOT;
use clap::ValueEnum;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use snafu::{ResultExt, Snafu};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use watch_tower_search::MAX_SEARCH_RESULTS;
use watch_tower_tail::line_text::MAX_DISPLAY_LINE_BYTES;

const OUTPUT: &str = "target/sample-logs";
const LARGE: &str = "large.log";

/// 2026-01-01T00:00:00Z.
const START: Timestamp = Timestamp::constant(1_767_225_600, 0);

type WriteSample = fn(&mut dyn Write) -> io::Result<()>;

const SAMPLES: &[(&str, WriteSample)] = &[
    ("app.log", app),
    ("empty.log", |_| Ok(())),
    ("events.jsonl", events),
    ("hostile.log", hostile),
    ("levels.log", levels),
    ("long-lines.log", long_lines),
    ("many-matches.log", many_matches),
    ("shift-jis.log", |out| out.write_all(SHIFT_JIS)),
    ("text.log", text),
    ("utf16.log", |out| {
        utf16(out, UNICODE_TEXT, u16::to_le_bytes)
    }),
    ("utf16-be.log", |out| {
        utf16(out, UNICODE_TEXT, u16::to_be_bytes)
    }),
    ("utf16-no-mark.log", |out| {
        utf16(out, UNICODE_TEXT.trim_start_matches(MARK), u16::to_le_bytes)
    }),
    ("utf32.log", |out| utf32(out, u32::to_le_bytes)),
    ("utf32-be.log", |out| utf32(out, u32::to_be_bytes)),
    ("windows-1252.log", |out| out.write_all(WINDOWS_1252)),
];

const SERVICES: [&str; 5] = ["api", "auth", "billing", "gateway", "worker"];

const MESSAGES: [(&str, &str); 7] = [
    ("INFO", "request GET /v1/orders status=200"),
    ("DEBUG", "cache hit key=session"),
    ("INFO", "job finished"),
    ("WARN", "slow query threshold=500ms"),
    ("INFO", "request POST /login status=204"),
    ("TRACE", "entering handler"),
    ("ERROR", "upstream refused the connection"),
];

struct LevelCase {
    title: &'static str,
    /// The IDs of the default highlight rules that match every line.
    #[cfg(test)]
    rules: &'static [&'static str],
    lines: &'static [&'static str],
}

const LEVEL_CASES: &[LevelCase] = &[
    LevelCase {
        title: "matches no rule",
        #[cfg(test)]
        rules: &[],
        lines: &[
            "INFO  api request GET /health status=200",
            "INFO  api error_count=0 warn_count=0",
            "INFO  api ERRORS=0 WARNINGS=0",
            "INFO  api ERROR2 and WARN3 are codes",
            "INFO  api forewarned and panicked only contain a level",
        ],
    },
    LevelCase {
        title: "matches the first rule",
        #[cfg(test)]
        rules: &["default-error"],
        lines: &[
            "ERROR api upstream refused the connection",
            "FATAL api out of memory",
            "PANIC api index out of bounds",
            "error api in lower case",
            "INFO  api retrying after ERROR from upstream",
            "[api] request 42 -> ERROR: timeout",
        ],
    },
    LevelCase {
        title: "matches the second rule",
        #[cfg(test)]
        rules: &["default-warn"],
        lines: &[
            "WARN  api slow query",
            "WARNING api disk usage at 91%",
            "Warning api in title case",
            "INFO  api reload ended with a WARN for key=timeout",
        ],
    },
    LevelCase {
        title: "matches both rules, so the first one styles it",
        #[cfg(test)]
        rules: &["default-error", "default-warn"],
        lines: &[
            "WARN  api retry 3/3 failed, now an ERROR",
            "ERROR api an earlier WARNING was ignored",
        ],
    },
];

const TEXT: &[&str] = &[
    "\x1b[32mINFO \x1b[0m green level\n",
    "\x1b[31mERROR\x1b[0m red level\n",
    "\x1b[1;35mDEBUG\x1b[0m \x1b[4munderlined\x1b[0m and \x1b[38;2;255;128;0mtrue color\x1b[0m\n",
    "tab\tseparated\tcolumns\n",
    "wide\ttab\tseparated\tcolumns\n",
    "accents: café naïve\n",
    "wide characters: 日本語 한국어\n",
    "emoji: 🚀 👩‍💻 🇨🇦\n",
    "right to left: שלום مرحبا\n",
    "    leading and trailing spaces    \n",
    "\n",
    "\n",
    "Windows line ending\r\n",
    "ERROR unhandled exception\n",
    "    at api.orders.load (orders.rs:42)\n",
    "    at api.server.handle (server.rs:7)\n",
    "no line ending after this",
];

const HOSTILE: &[&[u8]] = &[
    b"invalid UTF-8: \xff\xfe \xc3\x28 end\n",
    b"cut off character: \xe6\x97\n",
    b"NUL bytes: a\0b\0c\n",
    b"bell, backspace and delete: \x07 \x08 \x7f end\n",
    b"carriage return: visible\rhidden\n",
    b"clear screen: \x1b[2J\x1b[H end\n",
    b"window title: \x1b]0;changed\x07 end\n",
    b"hyperlink: \x1b]8;;https://example.com\x1b\\text\x1b]8;;\x1b\\ end\n",
    b"unfinished color: \x1b[31\n",
    "reversed: invoice\u{202e}gol.exe\u{202c} end\n".as_bytes(),
    "isolated: \u{2066}left\u{2069} \u{2067}right\u{2069} end\n".as_bytes(),
    "zero width: a\u{200b}b\u{feff}c end\n".as_bytes(),
];

const MARK: char = '\u{feff}';
const UNICODE_TEXT: &str = "\u{feff}INFO first line\nERROR second line\nINFO café 日本語 🚀\n";
const WINDOWS_1252: &[u8] = b"INFO first line\nERROR \xe9t\xe9 20 \x80 \x93quoted\x94\n";
// The second byte of the last character is a backslash in ASCII.
const SHIFT_JIS: &[u8] = b"INFO first line\nERROR \x93\xfa\x96\x7b\x8c\xea \x83\x5c\n";

#[derive(Debug, Snafu)]
pub enum SampleLogsError {
    #[snafu(display("Failed to create {}", path.display()))]
    CreateFolder { path: PathBuf, source: io::Error },
    #[snafu(display("Failed to write {}", path.display()))]
    Write { path: PathBuf, source: io::Error },
}

type Result<T, E = SampleLogsError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Existing {
    /// Leave them as they are.
    #[default]
    Keep,
    /// Write them again.
    Replace,
}

pub fn parse_size(size: &str) -> std::result::Result<usize, String> {
    let digits = size.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match size[digits.len()..].to_ascii_uppercase().as_str() {
        "MB" => Some(1024 * 1024),
        "GB" => Some(1024 * 1024 * 1024),
        _ => None,
    };

    digits
        .parse::<usize>()
        .ok()
        .filter(|number| *number > 0)
        .zip(unit)
        .and_then(|(number, unit)| number.checked_mul(unit))
        .ok_or_else(|| "expected a size such as 500MB or 2GB".to_owned())
}

pub fn run(large_size: Option<usize>, existing: Existing) -> Result<()> {
    let dir = Path::new(WORKSPACE_ROOT).join(OUTPUT);
    let mut kept = generate_in(&dir, existing)?;
    if let Some(size) = large_size
        && write_file(&dir.join(LARGE), existing, |out| large(out, size))? == Outcome::Kept
    {
        kept.push(LARGE);
    }

    if !kept.is_empty() {
        eprintln!(
            "Kept {}; use --existing replace to write them again",
            kept.join(", ")
        );
    }

    Ok(())
}

/// Returns the names of the files it kept.
fn generate_in(dir: &Path, existing: Existing) -> Result<Vec<&'static str>> {
    fs::create_dir_all(dir).with_context(|_| CreateFolderSnafu { path: dir })?;
    let mut kept = Vec::new();
    for (name, write) in SAMPLES {
        if write_file(&dir.join(name), existing, write)? == Outcome::Kept {
            kept.push(*name);
        }
    }

    Ok(kept)
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Written,
    Kept,
}

/// An interrupted run leaves only a `.partial` file, so the next one doesn't
/// take a cut off log for a finished one.
fn write_file(
    path: &Path,
    existing: Existing,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<Outcome> {
    if existing == Existing::Keep && path.exists() {
        return Ok(Outcome::Kept);
    }

    let partial = path.with_added_extension("partial");
    File::create(&partial)
        .and_then(|file| {
            let mut out = BufWriter::new(file);
            write(&mut out)?;
            out.flush()
        })
        .and_then(|()| fs::rename(&partial, path))
        .with_context(|_| WriteSnafu { path })?;

    Ok(Outcome::Written)
}

fn stamp(index: i64) -> impl std::fmt::Display {
    (START + SignedDuration::from_millis(index.saturating_mul(137))).strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
}

fn app_lines() -> impl Iterator<Item = String> {
    (0..)
        .zip(MESSAGES.iter().cycle())
        .zip(SERVICES.iter().cycle())
        .map(|((index, (level, message)), service)| {
            format!(
                "{} {level:<5} [{service}] {message} id={index}\n",
                stamp(index)
            )
        })
}

fn app(out: &mut dyn Write) -> io::Result<()> {
    app_lines()
        .take(5_000)
        .try_for_each(|line| out.write_all(line.as_bytes()))
}

fn large(out: &mut dyn Write, bytes: usize) -> io::Result<()> {
    let mut written = 0;
    for line in app_lines() {
        if written >= bytes {
            break;
        }

        out.write_all(line.as_bytes())?;
        written += line.len();
    }

    writeln!(out, "needle on the last line")
}

fn many_matches(out: &mut dyn Write) -> io::Result<()> {
    (0..)
        .take(MAX_SEARCH_RESULTS + 1_000)
        .try_for_each(|index| writeln!(out, "{} ERROR [api] failure id={index}", stamp(index)))
}

fn levels(out: &mut dyn Write) -> io::Result<()> {
    for case in LEVEL_CASES {
        writeln!(out, "---- {} ----", case.title)?;
        for line in case.lines {
            writeln!(out, "{line}")?;
        }
    }

    Ok(())
}

fn text(out: &mut dyn Write) -> io::Result<()> {
    TEXT.iter()
        .try_for_each(|line| out.write_all(line.as_bytes()))
}

fn hostile(out: &mut dyn Write) -> io::Result<()> {
    HOSTILE.iter().try_for_each(|line| out.write_all(line))
}

fn long_lines(out: &mut dyn Write) -> io::Result<()> {
    let padded = |label: &str, len: usize| {
        format!(
            "{label} {}",
            "x".repeat(len.saturating_sub(label.len() + 1))
        )
    };
    writeln!(out, "a short line")?;
    writeln!(
        out,
        "{}",
        padded("exactly the limit", MAX_DISPLAY_LINE_BYTES)
    )?;

    writeln!(
        out,
        "{}",
        padded("one byte over the limit", MAX_DISPLAY_LINE_BYTES + 1)
    )?;

    writeln!(
        out,
        "{}é",
        padded("a character across the limit", MAX_DISPLAY_LINE_BYTES - 1)
    )?;

    writeln!(
        out,
        "{} ERROR after the limit",
        padded("a megabyte", 1024 * 1024)
    )?;

    write!(out, "many fields")?;
    for index in 0..1_000 {
        write!(out, " field{index}=value{index}")?;
    }

    writeln!(out, "\nanother short line")
}

fn events(out: &mut dyn Write) -> io::Result<()> {
    for ((index, (level, message)), service) in (0..2_000)
        .zip(MESSAGES.iter().cycle())
        .zip(SERVICES.iter().cycle())
    {
        let event = json!({
            "time": stamp(index).to_string(),
            "level": level.to_lowercase(),
            "message": message,
            "context": { "service": service, "id": index },
        });

        writeln!(out, "{event}")?;
    }

    writeln!(out, r#"{{"level":"error","message":"cut off"#)
}

fn utf16(out: &mut dyn Write, text: &str, bytes: fn(u16) -> [u8; 2]) -> io::Result<()> {
    text.encode_utf16()
        .try_for_each(|unit| out.write_all(&bytes(unit)))
}

fn utf32(out: &mut dyn Write, bytes: fn(u32) -> [u8; 4]) -> io::Result<()> {
    UNICODE_TEXT
        .chars()
        .try_for_each(|c| out.write_all(&bytes(u32::from(c))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use watch_tower_config::default_highlight_rules;
    use watch_tower_search::{Matcher as _, build_matcher};
    use watch_tower_tail::{EncodingChoice, MAX_COPY_BYTES, PagedFileIndex, ReadControl, TextEncoding};

    fn written(write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> Vec<u8> {
        let mut out = Vec::new();
        write(&mut out).unwrap();
        out
    }

    #[test]
    fn every_run_writes_the_same_files() {
        let tmp = tempfile::tempdir().unwrap();
        let [first, second] = ["first", "second"].map(|name| tmp.path().join(name));
        generate_in(&first, Existing::Keep).unwrap();
        generate_in(&second, Existing::Keep).unwrap();
        let changed: Vec<_> = SAMPLES
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| fs::read(first.join(name)).unwrap() != fs::read(second.join(name)).unwrap())
            .collect();

        assert_eq!(changed, Vec::<&str>::new());
        assert_eq!(fs::read_dir(&first).unwrap().count(), SAMPLES.len());
    }

    #[test]
    fn existing_files_are_kept_unless_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, missing) = (tmp.path().join("text.log"), tmp.path().join("app.log"));
        fs::write(&old, "old").unwrap();
        assert_eq!(
            generate_in(tmp.path(), Existing::Keep).unwrap(),
            ["text.log"]
        );

        assert_eq!(fs::read(&old).unwrap(), b"old");
        assert!(missing.exists());
        assert_eq!(generate_in(tmp.path(), Existing::Replace).unwrap(), [""; 0]);

        assert_eq!(fs::read(&old).unwrap(), written(text));
    }

    #[test]
    fn a_failed_write_is_not_taken_for_a_finished_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("app.log");
        write_file(&path, Existing::Keep, |out| {
            out.write_all(b"cut off")?;
            Err(io::Error::other("interrupted"))
        })
        .unwrap_err();

        assert!(!path.exists());
        let outcome = write_file(&path, Existing::Keep, |out| out.write_all(b"whole")).unwrap();
        assert_eq!(outcome, Outcome::Written);
        assert_eq!(fs::read(&path).unwrap(), b"whole");
    }

    #[rstest]
    #[case("500MB", 500 * 1024 * 1024)]
    #[case("2gb", 2 * 1024 * 1024 * 1024)]
    fn a_size_is_a_number_and_a_unit(#[case] size: &str, #[case] bytes: usize) {
        assert_eq!(parse_size(size), Ok(bytes));
    }

    #[rstest]
    fn other_sizes_are_invalid(#[values("", "5", "GB", "0MB", "-1GB", "1.5GB", "5TB", "99999999999999GB")] size: &str) {
        assert!(parse_size(size).is_err());
    }

    #[test]
    fn level_cases_match_the_rules_they_name() {
        for case in LEVEL_CASES {
            for line in case.lines {
                let matching: Vec<_> = default_highlight_rules()
                    .into_iter()
                    .filter(|rule| {
                        build_matcher(&rule.match_options, &rule.pattern)
                            .unwrap()
                            .is_match(line.as_bytes())
                            .unwrap()
                    })
                    .map(|rule| rule.id)
                    .collect();

                assert_eq!(matching, case.rules, "{line}");
            }
        }
    }

    #[test]
    fn long_lines_are_on_both_sides_of_the_limit() {
        let log = written(long_lines);
        let lengths: Vec<_> = log.split(|byte| *byte == b'\n').map(<[u8]>::len).collect();

        assert_eq!(
            lengths[1..4],
            [
                MAX_DISPLAY_LINE_BYTES,
                MAX_DISPLAY_LINE_BYTES + 1,
                MAX_DISPLAY_LINE_BYTES + 1
            ]
        );

        assert!(lengths[5] > MAX_DISPLAY_LINE_BYTES);
    }

    #[test]
    fn a_large_log_stops_at_its_size_and_ends_with_the_needle() {
        let log = written(|out| large(out, 10_000));
        assert!((10_000..10_200).contains(&log.len()), "{}", log.len());
        assert!(log.ends_with(b"\nneedle on the last line\n"));
    }

    #[test]
    fn hostile_text_is_not_valid_utf8() {
        assert!(String::from_utf8(written(hostile)).is_err());
    }

    #[rstest]
    #[case("utf16.log", None, "UTF-16LE", "INFO café 日本語 🚀")]
    #[case("utf16-be.log", None, "UTF-16BE", "INFO café 日本語 🚀")]
    #[case(
        "utf16-no-mark.log",
        Some("UTF-16LE"),
        "UTF-16LE",
        "INFO café 日本語 🚀"
    )]
    #[case("utf32.log", None, "UTF-32LE", "INFO café 日本語 🚀")]
    #[case("utf32-be.log", None, "UTF-32BE", "INFO café 日本語 🚀")]
    #[case(
        "windows-1252.log",
        Some("windows-1252"),
        "windows-1252",
        "ERROR été 20 € “quoted”"
    )]
    #[case("shift-jis.log", Some("Shift_JIS"), "Shift_JIS", "ERROR 日本語 ソ")]
    fn logs_in_other_encodings_can_be_read(
        #[case] name: &str,
        #[case] chosen: Option<&str>,
        #[case] encoding: &str,
        #[case] last_line: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        generate_in(tmp.path(), Existing::Keep).unwrap();
        let choice = chosen.map_or(EncodingChoice::Detect, |name| {
            EncodingChoice::Use(TextEncoding::from_name(name).unwrap())
        });

        let mut index = PagedFileIndex::new(tmp.path().join(name)).with_encoding(choice);
        index.scan_new_bytes().unwrap();
        assert_eq!(index.encoding().name(), encoding);
        let lines = index
            .line_copy([0..1, index.len() - 1..index.len()])
            .read(MAX_COPY_BYTES, &ReadControl::default())
            .unwrap();

        assert_eq!(lines, ["INFO first line", last_line]);
    }
}
