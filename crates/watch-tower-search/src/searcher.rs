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

//! The file search, run over a byte range so a search can resume where the
//! last one ended.

use crate::line_matcher::LineMatcher;
use crate::shared_limit::{MAX_MATCH_TEXT_BYTES, share_match_text};
use grep::matcher::Matcher as _;
use grep::regex::{RegexMatcher, RegexMatcherBuilder};
use grep::searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use snafu::Snafu;
use std::io::{self, BufRead as _, BufReader, Read, Seek as _, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{debug, trace};
use watch_tower_config::MatchOptions;
use watch_tower_tail::encoding::read_start;
use watch_tower_tail::line_text::{DisplayLine, cap_line, trim_line_ending};
use watch_tower_tail::{DecodingReader, EncodingChoice, LineEnds, LogSource};

const SEARCH_HEAP_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// The most of a line that is searched. It has to leave room in
/// `SEARCH_HEAP_LIMIT_BYTES` for the searcher's buffer to grow by doubling.
pub const MAX_SEARCHED_LINE_BYTES: usize = 16 * 1024 * 1024;

/// How much match text a running search may collect before it is shortened.
const MATCH_TEXT_SLACK_BYTES: usize = MAX_MATCH_TEXT_BYTES / 4;

/// The most matches a search keeps, across a full search and its updates.
pub const MAX_SEARCH_RESULTS: usize = 50_000;

/// Why a search produced no results.
#[derive(Debug, Clone, PartialEq, Eq, Snafu)]
pub enum SearchError {
    /// The search was cancelled before it finished.
    #[snafu(display("search cancelled"))]
    Cancelled,
    /// The file could not be read.
    #[snafu(display("search failed: {message}"))]
    Failed {
        /// What went wrong.
        message: String,
        /// The kind of I/O error, when reading the file failed.
        kind: Option<io::ErrorKind>,
    },
    /// The regular expression is invalid.
    #[snafu(display("invalid pattern: {message}"))]
    InvalidPattern {
        /// What is wrong with the pattern.
        message: String,
        /// The column of the problem, in characters from 0, when known.
        column: Option<usize>,
    },
}

impl SearchError {
    fn io(err: &io::Error) -> Self {
        Self::Failed {
            message: err.to_string(),
            kind: Some(err.kind()),
        }
    }
}

/// Compiles the matcher for `pattern`, matched as `options` say.
///
/// # Errors
/// Returns [`SearchError::InvalidPattern`] if `pattern` is not a valid regular expression.
pub fn build_matcher(options: &MatchOptions, pattern: &str) -> Result<RegexMatcher, SearchError> {
    matcher_builder(options).build(pattern).map_err(|err| {
        let error = parse_pattern_error(&err.to_string(), pattern);
        SearchError::InvalidPattern {
            message: error.message,
            column: error.column,
        }
    })
}

fn matcher_builder(options: &MatchOptions) -> RegexMatcherBuilder {
    let mut builder = RegexMatcherBuilder::new();
    builder
        .fixed_strings(options.is_regex.is_off())
        .case_insensitive(options.case_sensitive.is_off());

    builder
}

/// A matcher's error for a pattern, split into its message and where it is.
#[derive(Debug, PartialEq, Eq)]
struct PatternError {
    message: String,
    /// The column of the problem, in characters from 0, when known.
    column: Option<usize>,
}

fn parse_pattern_error(raw: &str, query: &str) -> PatternError {
    let message = raw
        .lines()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .map_or_else(
            || raw.lines().last().unwrap_or(raw).trim().to_owned(),
            str::to_owned,
        );

    let lines: Vec<&str> = raw.lines().collect();
    let caret = lines.iter().enumerate().find_map(|(ix, line)| {
        let trimmed = line.trim();
        if ix == 0 || trimmed.is_empty() || trimmed.chars().any(|c| c != '^') {
            return None;
        }

        let pattern_line = lines[ix - 1];
        let indent = pattern_line.len() - pattern_line.trim_start().len();
        let shown = pattern_line.trim();
        // The matcher may show the query wrapped in `(?:…)`.
        let wrapper = if shown == query {
            0
        } else if shown == format!("(?:{query})") {
            3
        } else {
            return None;
        };

        let column = line.find('^')?.checked_sub(indent + wrapper)?;
        let byte = query.char_indices().nth(column).map(|(i, _)| i)?;
        Some(query[..byte].chars().count())
    });

    let column = if message.contains("unclosed group") {
        unclosed_group(query).or(caret)
    } else {
        caret
    };

    PatternError { message, column }
}

fn unclosed_group(pattern: &str) -> Option<usize> {
    let mut open = Vec::new();
    let mut escaped = false;
    let mut in_class = false;
    for (column, c) in pattern.chars().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }

        match c {
            '\\' => escaped = true,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => open.push(column),
            ')' if !in_class => {
                open.pop();
            }
            _ => {}
        }
    }

    open.pop()
}

/// Where a search starts in a file: the start of a line, and that line's index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchStart {
    /// Byte offset of the first line to search.
    pub byte: u64,
    /// Index of that line, used to number the matches.
    pub line: usize,
}

impl SearchStart {
    /// The start of the file.
    pub const BEGINNING: Self = Self { byte: 0, line: 0 };
}

/// Matches found in one region of a file, and where the next search should resume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchProgress {
    /// The matching lines, in file order. The last one may be a line without a
    /// line ending yet, at [`Self::end_line`]. The next search finds it again,
    /// so its matches replace those from its first line on.
    pub matches: Vec<SearchMatch>,
    /// Byte offset just past the last complete line that was searched.
    pub end_byte: u64,
    /// Number of complete lines before `end_byte`.
    pub end_line: usize,
    /// Whether the search stopped at its result limit.
    pub limit_reached: bool,
    /// Whether the end of a line over [`MAX_SEARCHED_LINE_BYTES`] was skipped.
    pub skipped_text: bool,
}

impl SearchProgress {
    /// How many of the matches the next search doesn't find again.
    #[must_use]
    pub fn settled_matches(&self) -> usize {
        self.matches
            .partition_point(|found| found.line_index < self.end_line)
    }
}

/// A line that matches the search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    /// The line's index in the file, from 0.
    pub line_index: usize,
    /// The line as shown, cut at the display limit.
    pub text: String,
    /// Whether `text` was cut, so copying should read the whole line.
    pub truncated: bool,
}

struct TrackingReader<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
    line_ends: LineEnds,
    complete_lines: usize,
    end_byte: u64,
}

impl<R: Read> Read for TrackingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("search cancelled"));
        }

        let n = self.inner.read(buf)?;
        let found = self.line_ends.count(&buf[..n]);
        self.complete_lines += found.lines;
        self.end_byte = found.end.unwrap_or(self.end_byte);
        Ok(n)
    }
}

/// How much decoded text is read at a time.
const READ_BUFFER_BYTES: usize = 64 * 1024;

/// Passes on UTF-8 text, leaving out the carriage returns at the end of each
/// line, as the log view does, so that `$` matches before them.
struct LineEndingReader<R> {
    inner: BufReader<R>,
    /// Carriage returns read but not passed on, as their line may end there.
    held: usize,
    /// Carriage returns to pass on, as their line went on.
    released: usize,
}

impl<R: Read> LineEndingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner: BufReader::with_capacity(READ_BUFFER_BYTES, inner),
            held: 0,
            released: 0,
        }
    }
}

impl<R: Read> Read for LineEndingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            if self.released > 0 {
                let len = self.released.min(buf.len() - filled);
                buf[filled..filled + len].fill(b'\r');
                self.released -= len;
                filled += len;
                continue;
            }

            if filled > 0 && self.inner.buffer().is_empty() {
                break;
            }

            let text = self.inner.fill_buf()?;
            let Some(&next) = text.first() else {
                break;
            };

            if next == b'\r' {
                self.held += 1;
                self.inner.consume(1);
                continue;
            }

            let held = std::mem::take(&mut self.held);
            if held > 0 && next != b'\n' {
                self.released = held;
                continue;
            }

            let end = memchr::memchr(b'\r', text).unwrap_or(text.len());
            let len = end.min(buf.len() - filled);
            buf[filled..filled + len].copy_from_slice(&text[..len]);
            self.inner.consume(len);
            filled += len;
        }

        Ok(filled)
    }
}

/// Passes on UTF-8 text, leaving out what a line has past `limit` bytes.
struct LineLimitReader<R> {
    inner: R,
    limit: usize,
    line_len: usize,
    skipped: bool,
}

impl<R> LineLimitReader<R> {
    const fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            limit,
            line_len: 0,
            skipped: false,
        }
    }

    /// Moves what is to be kept to the front of `text`, and returns its length.
    fn keep(&mut self, text: &mut [u8]) -> usize {
        if self.line_len + text.len() <= self.limit {
            self.line_len = memchr::memrchr(b'\n', text).map_or(self.line_len + text.len(), |ix| text.len() - ix - 1);
            return text.len();
        }

        let mut kept = 0;
        let mut start = 0;
        while start < text.len() {
            let newline = memchr::memchr(b'\n', &text[start..]).map(|ix| start + ix);
            let end = newline.unwrap_or(text.len());
            let len = (end - start).min(self.limit - self.line_len);
            self.skipped |= len < end - start;
            text.copy_within(start..start + len, kept);
            kept += len;
            self.line_len += len;
            if newline.is_some() {
                text[kept] = b'\n';
                kept += 1;
                self.line_len = 0;
            }

            start = end + 1;
        }

        kept
    }
}

impl<R: Read> Read for LineLimitReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.inner.read(buf)?;
            let kept = self.keep(&mut buf[..n]);
            if kept > 0 || n == 0 {
                return Ok(kept);
            }
        }
    }
}

struct LossyLineSink<'a> {
    matches: Vec<SearchMatch>,
    text_bytes: usize,
    limit: usize,
    query: &'a RegexMatcher,
}

impl Sink for LossyLineSink<'_> {
    type Error = io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        let raw = trim_line_ending(mat.bytes());
        if raw.contains(&0x1b) {
            let lossy = String::from_utf8_lossy(raw);
            let shown = watch_tower_text::strip_ansi(&lossy);
            if !self.query.is_match(shown.as_bytes()).unwrap_or(false) {
                return Ok(true);
            }
        }

        let capped = cap_line(raw);
        let DisplayLine { text, truncated } = DisplayLine::decode(capped.bytes, capped.truncated);
        let line_index = mat
            .line_number()
            .and_then(|n| usize::try_from(n.saturating_sub(1)).ok())
            .unwrap_or(0);

        trace!(line_number = line_index + 1, "Recorded search match");
        self.text_bytes += text.len();
        self.matches.push(SearchMatch {
            line_index,
            text,
            truncated,
        });

        if self.text_bytes > MAX_MATCH_TEXT_BYTES + MATCH_TEXT_SLACK_BYTES {
            self.text_bytes = share_match_text([&mut self.matches], MAX_MATCH_TEXT_BYTES);
        }

        Ok(self.matches.len() < self.limit)
    }
}

/// Searches `source`, read in `encoding`, from `start`, which must be the start of a line, numbering
/// lines from its line index.
///
/// A final line without a newline is searched as it is, and again by the next
/// search, which resumes from [`SearchProgress::end_byte`]. Setting `cancel`
/// stops the search.
///
/// # Errors
/// Returns [`SearchError::Cancelled`] if `cancel` was set,
/// [`SearchError::InvalidPattern`] if the pattern does not compile, or
/// [`SearchError::Failed`] if `source` cannot be read.
pub fn search_file_from(
    source: &LogSource,
    encoding: EncodingChoice,
    query: &str,
    options: &MatchOptions,
    start: &SearchStart,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<SearchProgress, SearchError> {
    if query.is_empty() || limit == 0 {
        return Ok(SearchProgress {
            matches: Vec::new(),
            end_byte: start.byte,
            end_line: start.line,
            limit_reached: limit == 0,
            skipped_text: false,
        });
    }

    let started = std::time::Instant::now();
    let path = source.path();
    trace!(path = %path.display(), %options, start.byte, start.line, "Searching the file");
    let query_matcher = build_matcher(options, query)?;
    let mut file = source.open().map_err(|err| SearchError::io(&err))?;
    let encoding = read_start(&mut file)
        .map(|start| encoding.resolve(&start))
        .map_err(|err| SearchError::io(&err))?;

    file.seek(SeekFrom::Start(start.byte))
        .map_err(|err| SearchError::io(&err))?;

    let tracking = TrackingReader {
        inner: file,
        cancel,
        line_ends: LineEnds::new(encoding, start.byte),
        complete_lines: 0,
        end_byte: start.byte,
    };

    let mut reader = LineLimitReader::new(
        LineEndingReader::new(DecodingReader::new(tracking, encoding, start.byte)),
        MAX_SEARCHED_LINE_BYTES,
    );

    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::none())
        .line_number(true)
        .heap_limit(Some(SEARCH_HEAP_LIMIT_BYTES))
        // The reader has already decoded the text.
        .bom_sniffing(false)
        .build();

    let mut sink = LossyLineSink {
        matches: Vec::new(),
        text_bytes: 0,
        limit,
        query: &query_matcher,
    };

    let result = searcher.search_reader(LineMatcher::new(&query_matcher), &mut reader, &mut sink);
    if cancel.load(Ordering::Relaxed) {
        debug!(path = %path.display(), elapsed = ?started.elapsed(), "Search cancelled");
        return Err(SearchError::Cancelled);
    }

    result.map_err(|err| SearchError::io(&err))?;

    let limit_reached = sink.matches.len() >= limit;
    let skipped_text = reader.skipped;
    let read = reader.inner.inner.get_ref().get_ref();
    let complete_lines = read.complete_lines;
    let mut found = sink.matches;
    share_match_text([&mut found], MAX_MATCH_TEXT_BYTES);
    for m in &mut found {
        m.line_index += start.line;
    }

    let (found_count, bytes, elapsed) = (
        found.len(),
        read.line_ends.offset() - start.byte,
        started.elapsed(),
    );
    if start.byte == 0 {
        debug!(path = %path.display(), matches = found_count, bytes, ?elapsed, "Searched the file");
    } else {
        trace!(path = %path.display(), matches = found_count, bytes, ?elapsed, "Searched the new lines");
    }

    Ok(SearchProgress {
        matches: found,
        end_byte: read.end_byte,
        end_line: start.line + complete_lines,
        limit_reached,
        skipped_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use watch_tower_tail::line_text::MAX_DISPLAY_LINE_BYTES;
    use watch_tower_tail::{TextEncoding, to_offset};

    struct TempLog {
        dir: tempfile::TempDir,
        path: PathBuf,
    }

    fn temp_log(name: &str) -> TempLog {
        let dir = tempfile::tempdir().expect("create temporary folder");
        let path = dir.path().join(format!("{name}.log"));
        TempLog { dir, path }
    }

    fn search_all(
        path: &Path,
        query: &str,
        is_regex: bool,
        case_sensitive: bool,
    ) -> Result<Vec<SearchMatch>, SearchError> {
        let options = MatchOptions {
            is_regex: is_regex.into(),
            case_sensitive: case_sensitive.into(),
        };

        search_file_from(
            &path.into(),
            EncodingChoice::Detect,
            query,
            &options,
            &SearchStart::BEGINNING,
            MAX_SEARCH_RESULTS,
            &AtomicBool::new(false),
        )
        .map(|progress| progress.matches)
    }

    fn search_from(path: &Path, query: &str, byte: u64, line: usize) -> SearchProgress {
        search_with(path, query, &MatchOptions::default(), byte, line)
    }

    fn regex_from(path: &Path, query: &str, byte: u64, line: usize) -> SearchProgress {
        let options = MatchOptions {
            is_regex: true.into(),
            ..MatchOptions::default()
        };

        search_with(path, query, &options, byte, line)
    }

    fn search_with(path: &Path, query: &str, options: &MatchOptions, byte: u64, line: usize) -> SearchProgress {
        search_file_from(
            &path.into(),
            EncodingChoice::Detect,
            query,
            options,
            &SearchStart { byte, line },
            MAX_SEARCH_RESULTS,
            &AtomicBool::new(false),
        )
        .expect("search")
    }

    #[test]
    fn literal_search_is_case_insensitive_by_default_and_escapes_metacharacters() {
        let temp = temp_log("literal");
        fs::write(
            &temp.path,
            "INFO startup\n[ERROR] failed [42]\nerror plain\n[error] lowercase\n",
        )
        .expect("write log");

        let hits = search_all(&temp.path, "[ERROR]", false, false).expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line_index, 1);
        assert_eq!(hits[0].text, "[ERROR] failed [42]");
        assert_eq!(hits[1].line_index, 3);

        let hits = search_all(&temp.path, "[ERROR]", false, true).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line_index, 1);
    }

    #[test]
    fn long_matches_are_cut_and_flagged_as_truncated() {
        let temp = temp_log("long");
        let long = format!("ERROR {}", "x".repeat(MAX_DISPLAY_LINE_BYTES));
        fs::write(&temp.path, format!("ERROR short\n{long}\n")).expect("write log");
        let hits = search_all(&temp.path, "ERROR", false, false).expect("search");
        assert_eq!(hits.len(), 2);
        assert!(!hits[0].truncated);
        assert_eq!(hits[0].text, "ERROR short");
        assert!(hits[1].truncated);
        assert_eq!(hits[1].text, &long[..MAX_DISPLAY_LINE_BYTES]);
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn utf32(text: &str) -> Vec<u8> {
        text.chars()
            .flat_map(|c| u32::from(c).to_be_bytes())
            .collect()
    }

    #[test]
    fn logs_with_a_byte_order_mark_are_searched_as_text() {
        let text = "\u{feff}INFO first\nERROR second\r\nINFO café 日本語 🚀\n";
        for raw in [text.as_bytes().to_vec(), utf16(text), utf32(text)] {
            let temp = temp_log("marked");
            fs::write(&temp.path, raw).expect("write log");
            for (query, line) in [("^INFO first$", 0), ("second", 1), ("café", 2), ("日本語 🚀", 2)] {
                let hits = search_all(&temp.path, query, true, false).expect("search");
                let lines: Vec<usize> = hits.iter().map(|m| m.line_index).collect();
                assert_eq!(lines, [line], "{query}");
            }

            let hits = search_all(&temp.path, "first", false, false).expect("search");
            assert_eq!(hits[0].text, "INFO first");
        }
    }

    #[test]
    fn a_log_is_searched_in_the_chosen_encoding() {
        let temp = temp_log("chosen");
        fs::write(&temp.path, b"ok\n\xe9 \x80\n").expect("write log");
        let search = |encoding| {
            search_file_from(
                &temp.path.as_path().into(),
                encoding,
                "é €",
                &MatchOptions::default(),
                &SearchStart::BEGINNING,
                MAX_SEARCH_RESULTS,
                &AtomicBool::new(false),
            )
            .expect("search")
            .matches
        };

        assert_eq!(search(EncodingChoice::Detect), []);
        let western = TextEncoding::from_name("windows-1252").expect("known");
        let found = search(EncodingChoice::Use(western));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line_index, found[0].text.as_str()), (1, "é €"));
    }

    #[test]
    fn a_resumed_search_keeps_the_encoding_and_counts_raw_bytes() {
        let temp = temp_log("resume-utf16");
        let mut raw = utf16("\u{feff}error one\nok\n");
        let complete = raw.len();
        raw.extend(utf16("error par"));
        raw.push(b't');
        fs::write(&temp.path, &raw).expect("write log");
        let first = search_from(&temp.path, "error", 0, 0);
        assert_eq!((first.matches.len(), first.settled_matches()), (2, 1));
        assert_eq!((first.end_byte, first.end_line), (to_offset(complete), 2));

        raw.push(0);
        raw.extend(utf16("ial\n"));
        fs::write(&temp.path, &raw).expect("write log");
        let second = search_from(&temp.path, "error", first.end_byte, first.end_line);
        assert_eq!(second.matches.len(), 1);
        assert_eq!(second.matches[0].line_index, 2);
        assert_eq!(second.matches[0].text, "error partial");
        assert_eq!(second.end_byte, to_offset(raw.len()));
    }

    #[test]
    fn regex_search_and_invalid_patterns() {
        let temp = temp_log("regex");
        fs::write(&temp.path, "req=123 ok\nreq=abc fail\nreq=456 ok\n").expect("write log");

        let hits = search_all(&temp.path, r"req=\d{3}", true, true).expect("search");
        let lines: Vec<usize> = hits.iter().map(|m| m.line_index).collect();
        assert_eq!(lines, [0, 2]);

        let err = search_all(&temp.path, "level=(ERROR|WARN", true, false).expect_err("invalid regex");
        assert_eq!(
            err,
            SearchError::InvalidPattern {
                message: "unclosed group".to_owned(),
                column: Some(6),
            }
        );
    }

    #[test]
    fn search_matches_text_as_shown_without_ansi_codes() {
        let temp = temp_log("ansi");
        fs::write(
            &temp.path,
            "\x1b[31mERROR\x1b[0m failed\nplain ERROR\nERR\x1b[0mOR split\n\x1b[32mok\x1b[0m\n",
        )
        .expect("write log");

        let hits = search_all(&temp.path, "ERROR", false, true).expect("search");
        let lines: Vec<usize> = hits.iter().map(|m| m.line_index).collect();
        assert_eq!(lines, [0, 1, 2]);
        assert!(hits[0].text.contains('\x1b'));
        assert_eq!(
            search_all(&temp.path, "[0m", false, true).expect("search"),
            []
        );
    }

    #[test]
    fn pattern_errors_are_split_into_message_and_column() {
        let raw = "regex parse error:\n    level=(ERROR|WARN\n          ^\nerror: unclosed group";
        assert_eq!(
            parse_pattern_error(raw, "level=(ERROR|WARN"),
            PatternError {
                message: "unclosed group".to_owned(),
                column: Some(6),
            }
        );

        let wrapped = "regex parse error:\n    (?:ab*?+)\n           ^\nerror: repetition operator missing expression";
        assert_eq!(parse_pattern_error(wrapped, "ab*?+").column, Some(4));
        let wrapped = "regex parse error:\n    (?:a(b\\)c)\n    ^\nerror: unclosed group";
        assert_eq!(parse_pattern_error(wrapped, "a(b\\)c").column, Some(1));
        assert_eq!(
            parse_pattern_error("something else", "x"),
            PatternError {
                message: "something else".to_owned(),
                column: None,
            }
        );
    }

    #[test]
    fn a_resumed_search_finds_the_open_line_again() {
        let temp = temp_log("resume");
        fs::write(&temp.path, "error one\nok\nerror par").expect("write log");

        let first = search_from(&temp.path, "error", 0, 0);
        let lines: Vec<_> = first
            .matches
            .iter()
            .map(|m| (m.line_index, m.text.as_str()))
            .collect();

        assert_eq!(lines, [(0, "error one"), (2, "error par")]);
        assert_eq!(first.settled_matches(), 1);
        assert_eq!(first.end_line, 2);
        assert_eq!(first.end_byte, 13);
        assert!(!first.limit_reached);

        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&temp.path)
            .expect("open log");

        io::Write::write_all(&mut file, b"tial\nfine\nerror three\n").expect("append");
        drop(file);

        let second = search_from(&temp.path, "error", first.end_byte, first.end_line);
        let lines: Vec<_> = second
            .matches
            .iter()
            .map(|m| (m.line_index, m.text.as_str()))
            .collect();

        assert_eq!(lines, [(2, "error partial"), (4, "error three")]);
        assert_eq!(second.end_line, 5);

        let none = search_from(&temp.path, "error", second.end_byte, second.end_line);
        assert_eq!(none.matches, []);
        assert_eq!(none.end_line, 5);
    }

    #[test]
    fn cancelled_search_reports_cancellation() {
        let temp = temp_log("cancel");
        fs::write(&temp.path, "error\n").expect("write log");
        let result = search_file_from(
            &temp.path.as_path().into(),
            EncodingChoice::Detect,
            "error",
            &MatchOptions::default(),
            &SearchStart::BEGINNING,
            MAX_SEARCH_RESULTS,
            &AtomicBool::new(true),
        );

        assert_eq!(result, Err(SearchError::Cancelled));
    }

    #[test]
    fn search_stops_at_the_result_limit() {
        let temp = temp_log("limit");
        fs::write(&temp.path, "error\nerror\nerror\n").expect("write log");
        let result = search_file_from(
            &temp.path.as_path().into(),
            EncodingChoice::Detect,
            "error",
            &MatchOptions::default(),
            &SearchStart::BEGINNING,
            2,
            &AtomicBool::new(false),
        )
        .expect("search");

        assert_eq!(result.matches.len(), 2);
        assert!(result.limit_reached);
    }

    #[test]
    fn an_empty_file_has_no_matches_and_a_missing_one_fails() {
        let temp = temp_log("empty");
        fs::write(&temp.path, "").expect("write log");
        assert_eq!(
            search_all(&temp.path, "x", false, false).expect("search"),
            []
        );

        let missing = temp.dir.path().join("missing.log");
        assert!(matches!(
            search_all(&missing, "x", false, false),
            Err(SearchError::Failed { .. })
        ));
        assert!(matches!(
            search_all(temp.dir.path(), "x", false, false),
            Err(SearchError::Failed { .. })
        ));
    }

    #[test]
    fn a_last_line_without_a_line_ending_is_found() {
        let temp = temp_log("unterminated");
        fs::write(&temp.path, "starting\npanic: boom").expect("write log");
        let progress = search_from(&temp.path, "panic", 0, 0);
        assert_eq!(progress.matches.len(), 1);
        assert_eq!(progress.matches[0].line_index, 1);
        assert_eq!(progress.matches[0].text, "panic: boom");
        assert_eq!((progress.end_byte, progress.end_line), (9, 1));
    }

    #[test]
    fn a_line_too_long_to_search_whole_hides_no_other_matches() {
        let temp = temp_log("huge-line");
        let mut raw = b"error before\nerror".to_vec();
        raw.resize(raw.len() + SEARCH_HEAP_LIMIT_BYTES + 1, 0);
        raw.extend_from_slice(b"error\nerror after\n");
        fs::write(&temp.path, &raw).expect("write log");
        let progress = search_from(&temp.path, "error", 0, 0);
        let lines: Vec<usize> = progress.matches.iter().map(|m| m.line_index).collect();
        assert_eq!(lines, [0, 1, 2]);
        assert!(progress.skipped_text);
        assert_eq!(progress.end_byte, to_offset(raw.len()));
        assert!(!search_from(&temp.path, "error", progress.end_byte, 3).skipped_text);
    }

    #[test]
    fn the_end_of_a_line_matches_before_any_line_ending() {
        let temp = temp_log("line-endings");
        for raw in [
            "foo\nfoo bar\nfoo\n",
            "foo\r\nfoo bar\r\nfoo\r\n",
            "foo\r\nfoo bar\nfoo\r",
        ] {
            fs::write(&temp.path, raw).expect("write log");
            let progress = regex_from(&temp.path, "^foo$", 0, 0);
            let lines: Vec<usize> = progress.matches.iter().map(|m| m.line_index).collect();
            assert_eq!(lines, [0, 2], "{raw:?}");
        }
    }

    #[test]
    fn a_resumed_search_counts_carriage_returns() {
        let temp = temp_log("resumed-crlf");
        fs::write(&temp.path, "foo\r\nfo").expect("write log");
        let first = regex_from(&temp.path, "foo$", 0, 0);
        assert_eq!((first.end_byte, first.end_line), (5, 1));
        fs::write(&temp.path, "foo\r\nfoo\r\n").expect("write log");
        let second = regex_from(&temp.path, "foo$", first.end_byte, first.end_line);
        let lines: Vec<usize> = second.matches.iter().map(|m| m.line_index).collect();
        assert_eq!(lines, [1]);
        assert_eq!((second.end_byte, second.end_line), (10, 2));
    }

    #[test]
    fn only_carriage_returns_that_end_a_line_are_left_out() {
        struct Chunks<'a>(std::slice::Chunks<'a, u8>);

        impl Read for Chunks<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let chunk = self.0.next().unwrap_or_default();
                buf[..chunk.len()].copy_from_slice(chunk);
                Ok(chunk.len())
            }
        }

        let text = b"a\r\n\r\rb\r\r\n\n\r\nc\rd\r";
        for chunk in 1..=text.len() {
            for size in 1..=text.len() {
                let mut reader = LineEndingReader::new(Chunks(text.chunks(chunk)));
                let mut read = Vec::new();
                let mut buf = vec![0; size];
                loop {
                    let n = reader.read(&mut buf).expect("read");
                    if n == 0 {
                        break;
                    }

                    read.extend_from_slice(&buf[..n]);
                }

                assert_eq!(
                    read, b"a\n\r\rb\n\n\nc\rd",
                    "chunks of {chunk}, {size} at a time"
                );
            }
        }
    }

    #[test]
    fn long_lines_are_cut_the_same_way_however_they_are_read() {
        let text = b"abcdef\nabcd\n\nabcdefgh\nab";
        for size in 1..=text.len() + 1 {
            let mut reader = LineLimitReader::new(&text[..], 4);
            let mut read = Vec::new();
            let mut buf = vec![0; size];
            loop {
                let n = reader.read(&mut buf).expect("read");
                if n == 0 {
                    break;
                }

                read.extend_from_slice(&buf[..n]);
            }

            assert_eq!(read, b"abcd\nabcd\n\nabcd\nab", "{size} bytes at a time");
            assert!(reader.skipped);
        }

        let mut reader = LineLimitReader::new(&b"abcd\nabcd\n"[..], 4);
        io::copy(&mut reader, &mut io::sink()).expect("read");
        assert!(!reader.skipped);
    }

    #[test]
    fn many_long_matches_keep_a_limited_amount_of_text() {
        let temp = temp_log("much-text");
        let long = format!("error {}\n", "x".repeat(MAX_DISPLAY_LINE_BYTES - 6));
        let count = MAX_MATCH_TEXT_BYTES / MAX_DISPLAY_LINE_BYTES * 2;
        fs::write(&temp.path, format!("error short\n{}", long.repeat(count))).expect("write log");
        let found = search_from(&temp.path, "error", 0, 0).matches;
        assert_eq!(found.len(), count + 1, "every match is listed");
        let held: usize = found.iter().map(|m| m.text.capacity()).sum();
        assert!(held <= MAX_MATCH_TEXT_BYTES, "{held}");
        assert_eq!(found[0].text, "error short");
        assert!(!found[0].truncated);
        assert!(found[1].truncated && found[1].text.len() > 1024);
    }

    #[test]
    fn an_empty_query_searches_nothing() {
        let temp = temp_log("empty-query");
        fs::write(&temp.path, "error\n").expect("write log");
        let progress = search_from(&temp.path, "", 0, 3);
        assert_eq!(progress.matches, []);
        assert_eq!((progress.end_byte, progress.end_line), (0, 3));
    }
}
