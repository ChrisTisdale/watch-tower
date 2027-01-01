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

//! The state of a tailed file, kept apart from GPUI.
//!
//! It can be tested and used without GPUI. The UI's `FileBufferModel` runs the work this state asks
//! for on GPUI's background executor and feeds the results back.

use crate::encoding::{EncodingChoice, TextEncoding};
use crate::error_field;
use crate::file_index::{PageLoad, PageRequest, ScanControl, ScanCursor, ScanDelta};
use crate::source::{LogSource, SourceFacts};
use crate::{DisplayLine, LineCopy, PagedFileIndex, ReadProblem};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tracing::{debug, info, trace, warn};

const PREFETCH_PAGES: usize = 1;

/// How long a scan may go without reading anything, and a page read may take.
/// A read from a network share that has gone away can block for minutes, or for good.
const STALLED_AFTER: Duration = Duration::from_secs(20);

/// The most pages a scan reads back after it, the last ones it changed: more
/// rows than a tall window shows, even when the last page has only one line.
const SCAN_TAIL_PAGES: usize = 4;

#[derive(Debug)]
enum ScanState {
    Idle,
    Running {
        progress_at: Instant,
        bytes_read: u64,
        rescan: bool,
        control: Arc<ScanControl>,
    },
}

/// What finishing a scan means for the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use]
pub struct ScanFinish {
    /// What is shown changed: lines, the error, or the end of indexing.
    pub changed: bool,
    /// The file changed during the scan, so scan again.
    pub rescan: bool,
}

/// A scan to run off the UI thread with [`ScanJob::run`], made by
/// [`TailState::begin_scan`].
///
/// No handle is kept between reads: on Windows a deleted file that is still
/// open keeps its name, which stops it from being created again.
#[derive(Debug)]
pub struct ScanJob {
    id: u64,
    cursor: ScanCursor,
    tail_pages: usize,
    control: Arc<ScanControl>,
}

impl ScanJob {
    /// Scans the bytes appended since the last scan, then reads the last
    /// pages the scan changed, so they go into the cache with it.
    #[must_use]
    pub fn run(self) -> ScanRun {
        let result = PagedFileIndex::scan(&self.cursor, &self.control);
        let pages = result.as_ref().ok().and_then(|delta| {
            let request = delta.changed_pages(self.cursor.source(), self.tail_pages)?;
            Some(request.read(&mut None))
        });

        let facts = self.cursor.source().facts();
        ScanRun {
            id: self.id,
            result,
            pages,
            facts,
        }
    }
}

/// The outcome of a [`ScanJob`], for [`TailState::finish_scan`].
#[derive(Debug)]
pub struct ScanRun {
    id: u64,
    result: io::Result<ScanDelta>,
    pages: Option<io::Result<PageLoad>>,
    facts: Option<SourceFacts>,
}

/// Display pages to read off the UI thread with [`PageJob::read`].
#[derive(Debug)]
pub struct PageJob {
    request: PageRequest,
    pages: HashSet<usize>,
}

impl PageJob {
    /// The pages being read.
    #[must_use]
    pub const fn pages(&self) -> &HashSet<usize> {
        &self.pages
    }

    /// Opens the file, reads the pages and closes it again.
    #[must_use]
    pub fn read(self) -> PagesRead {
        let result = self.request.read(&mut None);
        PagesRead {
            pages: self.pages,
            result,
        }
    }
}

/// What [`TailState::display_lines`] has for a range of lines.
#[derive(Debug)]
pub struct DisplayLines {
    /// The display lines that are cached, `None` for the rest.
    pub lines: Vec<Option<DisplayLine>>,
    /// A job reading the pages still missing, when any are not being read.
    pub job: Option<PageJob>,
}

/// The outcome of a [`PageJob`], for [`TailState::finish_page_load`].
#[derive(Debug)]
pub struct PagesRead {
    pages: HashSet<usize>,
    result: io::Result<PageLoad>,
}

/// A file's index, what is known about the file, and which scans and page
/// reads are running.
#[derive(Debug)]
pub struct TailState {
    index: PagedFileIndex,
    last_error: Option<String>,
    last_problem: Option<ReadProblem>,
    last_page_error: Option<String>,
    file_len: Option<u64>,
    modified: Option<SystemTime>,
    is_tailing: bool,
    scan: ScanState,
    scan_id: u64,
    indexing: bool,
    created: Instant,
    loading_pages: HashMap<usize, Instant>,
}

impl TailState {
    /// The state of `source` before its first scan.
    #[must_use]
    pub fn new(source: impl Into<LogSource>) -> Self {
        Self {
            index: PagedFileIndex::new(source),
            last_error: None,
            last_problem: None,
            last_page_error: None,
            file_len: None,
            modified: None,
            is_tailing: true,
            scan: ScanState::Idle,
            scan_id: 0,
            indexing: true,
            created: Instant::now(),
            loading_pages: HashMap::new(),
        }
    }

    /// Reads the log in `choice` from the start, instead of what its byte
    /// order mark tells.
    #[must_use]
    pub fn with_encoding(mut self, choice: EncodingChoice) -> Self {
        self.index = self.index.with_encoding(choice);
        self
    }

    /// Chooses the encoding to read the log in, giving up a running scan.
    /// Returns whether to start a scan, which reads the log again. Its lines
    /// stay as they are until that scan has finished.
    pub fn set_encoding(&mut self, choice: EncodingChoice) -> bool {
        if self.index.encoding_choice() == choice {
            return false;
        }

        debug!(path = %self.path().display(), ?choice, "Choosing the encoding");
        self.index.set_encoding(choice);
        if let ScanState::Running { control, .. } = &self.scan {
            control.cancel();
            self.scan = ScanState::Idle;
        }

        self.indexing = true;
        self.created = Instant::now();
        true
    }

    /// The encoding the lines were read in.
    #[must_use]
    pub const fn encoding(&self) -> TextEncoding {
        self.index.encoding()
    }

    /// The encoding chosen for the log.
    #[must_use]
    pub const fn encoding_choice(&self) -> EncodingChoice {
        self.index.encoding_choice()
    }

    /// The choice the lines were read with; see
    /// [`PagedFileIndex::scanned_encoding_choice`].
    #[must_use]
    pub const fn scanned_encoding_choice(&self) -> EncodingChoice {
        self.index.scanned_encoding_choice()
    }

    fn set_facts(&mut self, facts: Option<SourceFacts>) {
        self.file_len = facts.map(|facts| facts.len);
        self.modified = facts.and_then(|facts| facts.modified);
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.index.path()
    }

    /// Where the log's text comes from.
    #[must_use]
    pub const fn source(&self) -> &LogSource {
        self.index.source()
    }

    /// The file's size at the last scan, if it could be read.
    #[must_use]
    pub const fn file_len(&self) -> Option<u64> {
        self.file_len
    }

    /// The file's modification time at the last scan, if it could be read.
    #[must_use]
    pub const fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    /// Why the last scan failed, if it did.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// What kind of problem the last scan error was, for a friendlier message.
    #[must_use]
    pub const fn last_problem(&self) -> Option<ReadProblem> {
        self.last_problem
    }

    /// The number of lines.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the file has no lines.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True until the first scan has finished, also after the encoding was changed.
    #[must_use]
    pub const fn is_indexing(&self) -> bool {
        self.indexing
    }

    /// Identifies the current contents of the file; see
    /// [`PagedFileIndex::generation`].
    #[must_use]
    pub const fn content_generation(&self) -> u64 {
        self.index.generation()
    }

    /// Whether new lines are followed as they are written.
    #[must_use]
    pub const fn is_tailing(&self) -> bool {
        self.is_tailing
    }

    /// Sets whether new lines are followed.
    pub const fn set_tailing(&mut self, tailing: bool) {
        self.is_tailing = tailing;
    }

    /// Whether a scan is running.
    #[must_use]
    pub const fn is_scanning(&self) -> bool {
        matches!(self.scan, ScanState::Running { .. })
    }

    /// Starts a scan for appended bytes, returning the job to run with
    /// [`ScanJob::run`]. While one is running it returns `None` and asks for
    /// another scan once that one finishes, unless the running one has
    /// stopped reading: then it is given up, its result ignored, and a new one starts.
    ///
    /// When the last page is cached, someone has been looking at the end of
    /// the file, so the job also reads the last pages the scan changes. They
    /// replace the cached pages in the same update that adds the lines;
    /// otherwise rows at the tail would draw empty until a page read after
    /// the scan arrives, every time the file grows.
    pub fn begin_scan(&mut self) -> Option<ScanJob> {
        self.begin_scan_at(Instant::now())
    }

    fn begin_scan_at(&mut self, now: Instant) -> Option<ScanJob> {
        if let ScanState::Running {
            progress_at,
            bytes_read,
            rescan,
            control,
        } = &mut self.scan
        {
            let read = control.bytes_read();
            if read != *bytes_read {
                *bytes_read = read;
                *progress_at = now;
            }

            let elapsed = now.saturating_duration_since(*progress_at);
            if elapsed < STALLED_AFTER {
                *rescan = true;
                return None;
            }

            warn!(
                path = %self.index.path().display(),
                ?elapsed,
                "A scan of the file has stopped reading; starting another"
            );

            control.cancel();
        }

        trace!(path = %self.path().display(), "Checking disk for appended bytes");
        self.scan_id += 1;
        let control = Arc::new(ScanControl::default());
        self.scan = ScanState::Running {
            progress_at: now,
            bytes_read: 0,
            rescan: false,
            control: Arc::clone(&control),
        };

        let tail_shown = self
            .index
            .is_cached(self.index.page_count().saturating_sub(1));

        Some(ScanJob {
            id: self.scan_id,
            cursor: self.index.scan_cursor(),
            tail_pages: if tail_shown { SCAN_TAIL_PAGES } else { 0 },
            control,
        })
    }

    /// Applies the result of the scan [`Self::begin_scan`] started.
    pub fn finish_scan(&mut self, run: ScanRun) -> ScanFinish {
        let ScanRun {
            id,
            result,
            pages,
            facts,
        } = run;

        let ScanState::Running { rescan, .. } = self.scan else {
            return ScanFinish::default();
        };

        if id != self.scan_id {
            // It started from a cursor the index may since have moved past.
            debug!(path = %self.path().display(), "A scan that was given up finished; ignoring it");
            return ScanFinish::default();
        }

        self.scan = ScanState::Idle;
        let was_indexing = std::mem::replace(&mut self.indexing, false);
        let generation = self.index.generation();
        self.set_facts(facts);
        let changed = match result {
            Ok(delta) => {
                let had_error = self.last_error.take().is_some();
                if had_error {
                    info!(path = %self.path().display(), "File is readable again");
                }

                self.last_problem = None;
                self.index.apply_scan(delta) || had_error
            }
            Err(err) => {
                let message = err.to_string();
                let changed = self.last_error.as_ref() != Some(&message);
                let problem = ReadProblem::of(&err);
                if !changed {
                    trace!(path = %self.path().display(), error = error_field(&err), "Still unable to scan the file");
                } else if problem == ReadProblem::NotFound {
                    if self.last_problem != Some(ReadProblem::NotFound) {
                        info!(path = %self.path().display(), "File is gone; waiting for it to return");
                    }
                } else {
                    warn!(
                        path = %self.path().display(),
                        kind = %err.kind(),
                        error = error_field(&err),
                        "Can't read the file"
                    );
                }

                self.last_error = Some(message);
                self.last_problem = Some(problem);
                changed
            }
        };

        if self.index.generation() != generation {
            // Reads in flight are of the replaced file and will be dropped.
            self.loading_pages.clear();
        }

        match pages {
            Some(Ok(load)) => {
                self.index.insert_pages(load);
            }
            Some(Err(err)) => {
                // The rows ask for the pages again when they are drawn.
                trace!(
                    path = %self.path().display(),
                    error = error_field(&err),
                    "Couldn't read the pages a scan changed"
                );
            }
            None => {}
        }

        if was_indexing {
            debug!(
                path = %self.path().display(),
                lines = self.len(),
                elapsed = ?self.created.elapsed(),
                readable = self.last_error.is_none(),
                "Indexed the file"
            );
        } else if changed {
            trace!(path = %self.path().display(), lines = self.len(), "Buffer contents changed");
        }

        ScanFinish {
            changed: changed || was_indexing,
            rescan,
        }
    }

    /// The display lines of `range` that are cached, `None` for the rest,
    /// and a job reading the missing pages and `PREFETCH_PAGES` on each
    /// side that are not already being read.
    pub fn display_lines(&mut self, range: Range<usize>) -> DisplayLines {
        self.display_lines_at(range, Instant::now())
    }

    fn display_lines_at(&mut self, range: Range<usize>, now: Instant) -> DisplayLines {
        let mut cached = self.index.cached_range(range.clone());
        let first = PagedFileIndex::page_of(range.start).saturating_sub(PREFETCH_PAGES);
        let last = PagedFileIndex::page_of(range.end.saturating_sub(1)) + PREFETCH_PAGES;
        cached
            .missing_pages
            .extend((first..=last).filter(|&page_ix| !self.index.is_cached(page_ix)));

        let page_count = self.index.page_count();
        let pages: HashSet<usize> = cached
            .missing_pages
            .into_iter()
            .filter(|&page_ix| page_ix < page_count)
            .filter(|&page_ix| match self.loading_pages.entry(page_ix) {
                Entry::Vacant(entry) => {
                    entry.insert(now);
                    true
                }
                Entry::Occupied(mut entry) if now.saturating_duration_since(*entry.get()) >= STALLED_AFTER => {
                    entry.insert(now);
                    true
                }
                Entry::Occupied(_) => false,
            })
            .collect();

        if pages.is_empty() {
            return DisplayLines {
                lines: cached.lines,
                job: None,
            };
        }

        trace!(path = %self.path().display(), pages = ?pages, "Loading display pages");
        let job = PageJob {
            request: self.index.page_request(pages.iter().copied()),
            pages,
        };

        DisplayLines {
            lines: cached.lines,
            job: Some(job),
        }
    }

    /// Puts pages read by a [`PageJob`] in the cache. Returns whether to draw
    /// again; even stale pages are worth a redraw, which asks for them again.
    pub fn finish_page_load(&mut self, read: PagesRead) -> bool {
        self.loading_pages
            .retain(|page_ix, _| !read.pages.contains(page_ix));

        match read.result {
            Ok(load) => {
                self.last_page_error = None;
                self.index.insert_pages(load);
                true
            }
            Err(err) => {
                let message = err.to_string();
                if err.kind() == io::ErrorKind::NotFound || self.last_page_error.as_ref() == Some(&message) {
                    trace!(path = %self.path().display(), error = error_field(&err), "Couldn't read display pages");
                } else {
                    warn!(
                        path = %self.path().display(),
                        kind = %err.kind(),
                        error = error_field(&err),
                        "Couldn't read display pages"
                    );
                }

                self.last_page_error = Some(message);
                false
            }
        }
    }

    /// Plans reading the whole text of `ranges` for the clipboard; see
    /// [`PagedFileIndex::line_copy`].
    #[must_use]
    pub fn line_copy(&self, ranges: impl IntoIterator<Item = Range<usize>>) -> LineCopy {
        self.index.line_copy(ranges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::io::Write as _;

    fn scan(state: &mut TailState) -> ScanFinish {
        let job = state.begin_scan().expect("no scan running");
        state.finish_scan(job.run())
    }

    fn lines(state: &mut TailState, range: Range<usize>) -> Vec<String> {
        if let Some(job) = state.display_lines(range.clone()).job {
            assert!(state.finish_page_load(job.read()));
        }

        let display = state.display_lines(range);
        assert!(display.job.is_none(), "the pages are cached");
        display
            .lines
            .into_iter()
            .map(|line| line.expect("cached").text)
            .collect()
    }

    #[test]
    fn choosing_an_encoding_gives_up_the_running_scan() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        let raw: Vec<u8> = "one\ntwo\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();

        std::fs::write(&path, raw).expect("write file");
        let mut state = TailState::new(path);
        let given_up = state.begin_scan().expect("no scan running");
        let choice = EncodingChoice::Use(TextEncoding::Utf16Le);
        assert!(state.set_encoding(choice));
        assert!(!state.set_encoding(choice), "chosen already");
        let next = state.begin_scan().expect("the first scan was given up");

        let given_up = given_up.run();
        assert!(given_up.result.is_err(), "it was cancelled");
        assert_eq!(state.finish_scan(given_up), ScanFinish::default());
        assert!(state.is_indexing());
        assert_eq!(state.last_error(), None);

        assert!(state.finish_scan(next.run()).changed);
        assert!(!state.is_indexing());
        assert_eq!(state.encoding(), TextEncoding::Utf16Le);
        assert_eq!(lines(&mut state, 0..2), ["one", "two"]);
    }

    #[test]
    fn the_lines_stay_until_the_log_was_read_in_the_new_encoding() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, b"\xe9t\xe9\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        assert_eq!(lines(&mut state, 0..1), ["\u{fffd}t\u{fffd}"]);

        let western = TextEncoding::from_name("windows-1252").expect("known");
        let choice = EncodingChoice::Use(western);
        assert!(state.set_encoding(choice));
        assert_eq!(state.scanned_encoding_choice(), EncodingChoice::Detect);
        assert_eq!(lines(&mut state, 0..1), ["\u{fffd}t\u{fffd}"]);

        assert!(scan(&mut state).changed);
        assert_eq!(state.scanned_encoding_choice(), choice);
        assert_eq!(state.content_generation(), 1);
        assert_eq!(lines(&mut state, 0..1), ["été"]);
    }

    fn append(path: &Path, text: &str) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open");

        file.write_all(text.as_bytes()).expect("append");
    }

    fn numbered(lines: Range<usize>) -> String {
        lines.fold(String::new(), |mut text, n| {
            writeln!(text, "line {n}").expect("write to a string");
            text
        })
    }

    #[rstest::rstest]
    #[case::one_line(numbered(0..10), numbered(10..11))]
    #[case::across_a_page_boundary(numbered(0..60), numbered(60..70))]
    #[case::a_full_page_then_more(numbered(0..64), numbered(64..65))]
    #[case::a_burst_of_many_pages(numbered(0..100), numbered(100..300))]
    #[case::a_partial_line_completed(format!("{}line 6", numbered(0..6)), format!("3\n{}", numbered(64..70)))]
    #[case::a_partial_line_on_a_page_start(format!("{}line 6", numbered(0..64)), "4\n".to_string())]
    #[case::half_a_line(numbered(0..63), "line 6".to_string())]
    fn the_tail_stays_drawn_as_the_file_grows(#[case] start: String, #[case] appended: String) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, &start).expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        let tail = |state: &TailState| state.len().saturating_sub(150)..state.len();
        let shown = tail(&state);
        lines(&mut state, shown);

        append(&path, &appended);
        assert!(scan(&mut state).changed);
        let expected: Vec<String> = format!("{start}{appended}")
            .lines()
            .map(str::to_string)
            .collect();

        assert_eq!(state.len(), expected.len());
        let shown = tail(&state);
        let display = state.display_lines(shown.clone());
        let cached: Vec<String> = display
            .lines
            .into_iter()
            .map(|line| line.expect("the row keeps its text").text)
            .collect();

        assert_eq!(cached, expected[shown]);
        // Only prefetch pages before the tail may still be read.
        let first_shown = PagedFileIndex::page_of(tail(&state).start);
        assert!(
            display
                .job
                .is_none_or(|job| job.pages().iter().all(|&page| page < first_shown))
        );
    }

    #[test]
    fn a_tail_never_drawn_is_not_read_with_the_scan() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, numbered(0..10)).expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        append(&path, &numbered(10..20));
        assert!(scan(&mut state).changed);
        let display = state.display_lines(15..20);
        assert!(display.lines.iter().all(Option::is_none));
        assert!(display.job.is_some());
    }

    #[test]
    fn a_replaced_file_shows_its_own_tail_at_once() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, numbered(0..100)).expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        lines(&mut state, 50..100);

        let generation = state.content_generation();
        std::fs::write(&path, "fresh\nstart\n").expect("truncate");
        assert!(scan(&mut state).changed);
        assert_ne!(state.content_generation(), generation);
        let cached: Vec<_> = state
            .display_lines(0..2)
            .lines
            .into_iter()
            .map(|line| line.map(|line| line.text))
            .collect();

        assert_eq!(
            cached,
            [Some("fresh".to_string()), Some("start".to_string())]
        );
    }

    #[test]
    fn the_first_scan_indexes_the_file_and_ends_indexing() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(state.is_indexing());
        assert_eq!(
            scan(&mut state),
            ScanFinish {
                changed: true,
                rescan: false
            }
        );
        assert!(!state.is_indexing());
        assert_eq!(state.len(), 2);
        assert_eq!(state.file_len(), Some(8));
        assert_eq!(lines(&mut state, 0..2), ["one", "two"]);
        assert!(!scan(&mut state).changed, "nothing was appended");
    }

    #[test]
    fn a_change_during_a_scan_asks_for_another() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        let job = state.begin_scan().expect("first scan starts");
        assert!(state.begin_scan().is_none(), "one scan at a time");
        let finish = state.finish_scan(job.run());
        assert!(finish.rescan);
        assert!(!scan(&mut state).rescan);
    }

    #[test]
    fn a_read_error_is_reported_until_the_file_can_be_read() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("later.log");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        assert_eq!(state.last_problem(), Some(ReadProblem::NotFound));
        assert!(state.last_error().is_some());
        assert!(
            !scan(&mut state).changed,
            "the same error again changes nothing"
        );

        std::fs::write(&path, "now here\n").expect("write file");
        assert!(scan(&mut state).changed);
        assert_eq!(state.last_error(), None);
        assert_eq!(state.last_problem(), None);
        assert_eq!(lines(&mut state, 0..1), ["now here"]);
    }

    // Global, not scoped: a scoped subscriber lets other test threads leave
    // these callsites disabled.
    fn logged(f: impl FnOnce()) -> Vec<(tracing::Level, String)> {
        use std::cell::RefCell;
        use tracing_subscriber::layer::{Context, SubscriberExt as _};

        thread_local! {
            static EVENTS: RefCell<Vec<(tracing::Level, String)>> = const { RefCell::new(Vec::new()) };
        }

        #[derive(Default)]
        struct Message(String);

        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }

        struct Capture;

        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Capture {
            fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
                let mut message = Message::default();
                event.record(&mut message);
                EVENTS.with_borrow_mut(|events| events.push((*event.metadata().level(), message.0)));
            }
        }

        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Capture))
                .expect("no other global subscriber in these tests");
        });

        EVENTS.with_borrow_mut(Vec::clear);
        f();
        EVENTS.with_borrow_mut(std::mem::take)
    }

    fn above_debug(events: &[(tracing::Level, String)]) -> Vec<(tracing::Level, &str)> {
        events
            .iter()
            .filter(|(level, _)| *level <= tracing::Level::INFO)
            .map(|(level, message)| (*level, message.as_str()))
            .collect()
    }

    #[test]
    fn a_missing_file_is_logged_once_at_info_and_again_when_it_returns() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("rotating.log");
        let mut state = TailState::new(path.clone());
        let events = logged(|| {
            assert!(scan(&mut state).changed);
            for _ in 0..2 {
                assert!(
                    !scan(&mut state).changed,
                    "the same error again changes nothing"
                );
            }

            std::fs::write(&path, "back\n").expect("write file");
            assert!(scan(&mut state).changed);
            std::fs::remove_file(&path).expect("remove file");
            assert!(scan(&mut state).changed);
            assert!(!scan(&mut state).changed);
        });

        assert_eq!(
            above_debug(&events),
            [
                (
                    tracing::Level::INFO,
                    "File is gone; waiting for it to return"
                ),
                (tracing::Level::INFO, "File is readable again"),
                (
                    tracing::Level::INFO,
                    "File is gone; waiting for it to return"
                ),
            ],
            "{events:?}"
        );
    }

    #[test]
    fn appends_update_the_size_and_add_lines() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        assert_eq!(state.file_len(), Some(4));

        append(&path, "two\n");
        assert!(scan(&mut state).changed);
        assert_eq!(state.file_len(), Some(8));
        assert_eq!(lines(&mut state, 0..2), ["one", "two"]);
    }

    #[test]
    fn a_deleted_file_created_again_is_read_from_the_start() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, numbered(0..100)).expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        // On Windows a handle left open by the page reads would make the delete pending.
        lines(&mut state, 50..100);

        std::fs::remove_file(&path).expect("delete file");
        assert!(scan(&mut state).changed);
        assert_eq!(state.last_problem(), Some(ReadProblem::NotFound));

        std::fs::write(&path, format!("again\n{}", numbered(0..200))).expect("create file again");
        assert!(scan(&mut state).changed);
        assert_eq!(state.last_problem(), None);
        assert_eq!(state.len(), 201);
        assert_eq!(lines(&mut state, 0..2), ["again", "line 0"]);
        assert_eq!(lines(&mut state, 199..201), ["line 198", "line 199"]);
    }

    #[test]
    fn a_file_replaced_by_a_longer_one_with_the_same_tail_is_read_again() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        let filler = "a\n".repeat(3000);
        std::fs::write(&path, format!("old\n{filler}")).expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);

        // Only the file's identity tells the two apart.
        let replacement = tmp.path().join("app.log.new");
        std::fs::write(&replacement, format!("new\n{filler}more\n")).expect("write replacement");
        std::fs::rename(&replacement, &path).expect("replace file");
        let generation = state.content_generation();
        assert!(scan(&mut state).changed);
        assert_ne!(state.content_generation(), generation);
        assert_eq!(lines(&mut state, 0..1), ["new"]);
        assert_eq!(state.len(), 3002);
    }

    #[test]
    fn a_stalled_scan_is_given_up_and_its_result_ignored() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path.clone());
        let start = Instant::now();
        let stalled = state.begin_scan_at(start).expect("first scan starts");
        assert!(state.is_scanning());
        assert!(
            state.begin_scan_at(start + STALLED_AFTER / 2).is_none(),
            "still running"
        );

        let retry = state
            .begin_scan_at(start + STALLED_AFTER)
            .expect("a stalled scan is given up");

        assert!(state.finish_scan(retry.run()).changed);
        assert_eq!(state.len(), 1);

        append(&path, "two\n");
        assert_eq!(state.finish_scan(stalled.run()), ScanFinish::default());
        assert_eq!(state.len(), 1, "the late result is ignored");
        assert!(!state.is_scanning());
        assert!(scan(&mut state).changed);
        assert_eq!(state.len(), 2);
    }

    #[test]
    fn a_slow_scan_that_keeps_reading_is_not_given_up() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        let start = Instant::now();
        let slow = state.begin_scan_at(start).expect("first scan starts");
        let control = Arc::clone(&slow.control);
        for check in 1..10 {
            control.add_read(1);
            assert!(
                state.begin_scan_at(start + STALLED_AFTER * check).is_none(),
                "it has read more since the last check"
            );
        }

        assert!(state.finish_scan(slow.run()).changed);
        assert_eq!(state.len(), 1);
    }

    #[test]
    fn a_scan_that_stops_reading_partway_is_given_up() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        let start = Instant::now();
        let stuck = state.begin_scan_at(start).expect("first scan starts");
        stuck.control.add_read(1);
        let last_read = start + STALLED_AFTER;
        assert!(state.begin_scan_at(last_read).is_none());
        assert!(state.begin_scan_at(last_read + STALLED_AFTER / 2).is_none());
        assert!(state.begin_scan_at(last_read + STALLED_AFTER).is_some());
        assert!(stuck.run().result.is_err(), "it was cancelled");
    }

    #[test]
    fn a_scan_reports_the_bytes_it_reads() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write file");
        let mut state = TailState::new(path);
        let job = state.begin_scan().expect("no scan running");
        let control = Arc::clone(&job.control);
        assert!(state.finish_scan(job.run()).changed);
        assert_eq!(control.bytes_read(), 8);
    }

    #[test]
    fn a_stalled_page_read_is_given_up() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let start = Instant::now();
        let stalled = state
            .display_lines_at(0..1, start)
            .job
            .expect("page 0 is read");

        assert!(
            state
                .display_lines_at(0..1, start + STALLED_AFTER / 2)
                .job
                .is_none()
        );

        let retry = state
            .display_lines_at(0..1, start + STALLED_AFTER)
            .job
            .expect("a stalled read is given up");

        assert!(state.finish_page_load(retry.read()));
        assert!(
            state.finish_page_load(stalled.read()),
            "a late read is still valid"
        );
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }

    #[test]
    fn pages_being_read_are_not_requested_twice() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let display = state.display_lines(0..1);
        assert_eq!(display.lines, [None]);
        let job = display.job.expect("page 0 is read");
        assert_eq!(job.pages(), &HashSet::from([0]));
        assert!(
            state.display_lines(0..1).job.is_none(),
            "already being read"
        );
        assert!(state.finish_page_load(job.read()));
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }
}
