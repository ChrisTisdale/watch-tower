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

//! The state of a tailed file, kept apart from GPUI.
//!
//! It can be tested and used without GPUI. The UI's `FileBufferModel` runs the work this state asks
//! for on threads of the log's own and feeds the results back.

use crate::encoding::{EncodingChoice, TextEncoding};
use crate::error_field;
use crate::file_index::{PageLoad, PageRequest, ScanCursor, ScanDelta};
use crate::log_reads::{LogReads, ReadControl, ReadGuard, ReadKind, ReadProgress, ReadSlot, StallWatch};
use crate::source::{LogSource, SourceFacts};
use crate::{DisplayLine, LineCopy, PagedFileIndex, ReadProblem};
use std::collections::HashSet;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use tracing::{debug, info, trace, warn};

const PREFETCH_PAGES: usize = 1;

/// The most pages a scan reads back after it, the last ones it changed: more
/// rows than a tall window shows, even when the last page has only one line.
const SCAN_TAIL_PAGES: usize = 4;

#[derive(Debug)]
enum ScanState {
    Idle,
    Running {
        watch: StallWatch,
        rescan: bool,
        read: ReadGuard,
    },
}

#[derive(Debug)]
struct RunningPageLoad {
    id: u64,
    pages: HashSet<usize>,
    watch: StallWatch,
    read: ReadGuard,
}

/// Which kinds of read something is true of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Reads {
    scan: bool,
    pages: bool,
}

/// What [`TailState::check_reads`] found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[must_use]
pub struct ReadCheck {
    /// Draw again: whether the log responds changed, or missing lines can be
    /// asked for again.
    pub changed: bool,
    /// A scan is stuck or couldn't start, so try to start one, also when the
    /// log isn't followed.
    pub rescan: bool,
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
    control: Arc<ReadControl>,
    _slot: ReadSlot,
}

impl ScanJob {
    /// What cancels the scan, for the thread it runs on.
    #[must_use]
    pub const fn control(&self) -> &Arc<ReadControl> {
        &self.control
    }

    /// Scans the bytes appended since the last scan, then reads the last
    /// pages the scan changed, so they go into the cache with it.
    #[must_use]
    pub fn run(self) -> ScanRun {
        let result = PagedFileIndex::scan(&self.cursor, &self.control);
        let pages = result.as_ref().ok().and_then(|delta| {
            let request = delta.changed_pages(self.cursor.source(), self.tail_pages)?;
            Some(request.read(&mut None, &self.control))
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
    id: u64,
    request: PageRequest,
    pages: HashSet<usize>,
    control: Arc<ReadControl>,
    _slot: ReadSlot,
}

impl PageJob {
    /// The pages being read.
    #[must_use]
    pub const fn pages(&self) -> &HashSet<usize> {
        &self.pages
    }

    /// What cancels the read, for the thread it runs on.
    #[must_use]
    pub const fn control(&self) -> &Arc<ReadControl> {
        &self.control
    }

    /// Opens the file, reads the pages and closes it again.
    #[must_use]
    pub fn read(self) -> PagesRead {
        PagesRead {
            id: self.id,
            result: self.request.read(&mut None, &self.control),
        }
    }
}

/// What [`TailState::display_lines`] has for a range of lines.
#[derive(Debug)]
pub struct DisplayLines {
    /// The display lines that are cached, `None` for the rest.
    pub lines: Vec<Option<DisplayLine>>,
    /// A job reading the pages still missing, when any are not being read and
    /// the log has a slot for it. Without one, [`TailState::finish_page_load`]
    /// asks for another draw once there is.
    pub job: Option<PageJob>,
}

/// The outcome of a [`PageJob`], for [`TailState::finish_page_load`].
#[derive(Debug)]
pub struct PagesRead {
    id: u64,
    result: io::Result<PageLoad>,
}

/// A file's index, what is known about the file, and which scans and page
/// reads are running.
#[derive(Debug)]
pub struct TailState {
    reads: LogReads,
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
    page_loads: Vec<RunningPageLoad>,
    page_load_id: u64,
    /// The reads refused because the log had no slot for them.
    refused: Reads,
    /// The reads that stopped reading, until one of the kind goes on.
    stalled: Reads,
    shown_as_unresponsive: bool,
}

impl TailState {
    /// The state of `source` before its first scan.
    #[must_use]
    pub fn new(source: impl Into<LogSource>) -> Self {
        let source = source.into();
        Self {
            reads: LogReads::of(source.path()),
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
            page_loads: Vec::new(),
            page_load_id: 0,
            refused: Reads::default(),
            stalled: Reads::default(),
            shown_as_unresponsive: false,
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
        // Dropping a running scan cancels it.
        self.scan = ScanState::Idle;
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

    /// The slots for reading the log.
    #[must_use]
    pub const fn reads(&self) -> &LogReads {
        &self.reads
    }

    /// Whether a scan or a page read has stopped reading, as it does when a
    /// network share goes away, and none has gone on since.
    #[must_use]
    pub const fn is_unresponsive(&self) -> bool {
        self.stalled.scan || self.stalled.pages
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

    /// Looks for reads that have stopped reading, and gives up page reads that
    /// have. Call it about every second, whether or not the log is followed.
    pub fn check_reads(&mut self, now: Instant) -> ReadCheck {
        let scan_stuck = matches!(self.check_scan(now), Some(ReadProgress::Stalled(_)));
        let gave_up = self.give_up_stalled_pages(now);
        let can_read_pages = self.refused.pages && self.reads.has_slot(ReadKind::Pages);
        ReadCheck {
            changed: self.take_response_change() || gave_up || can_read_pages,
            rescan: scan_stuck || self.refused.scan,
        }
    }

    fn check_scan(&mut self, now: Instant) -> Option<ReadProgress> {
        let ScanState::Running { watch, read, .. } = &mut self.scan else {
            return None;
        };

        let progress = watch.check(read.control(), now);
        match progress {
            ReadProgress::Advanced => self.stalled.scan = false,
            ReadProgress::Waiting => {}
            ReadProgress::Stalled(_) => self.stalled.scan = true,
        }

        Some(progress)
    }

    fn give_up_stalled_pages(&mut self, now: Instant) -> bool {
        let before = self.page_loads.len();
        let (path, stalled) = (self.index.path(), &mut self.stalled.pages);
        self.page_loads
            .retain_mut(|load| match load.watch.check(load.read.control(), now) {
                ReadProgress::Advanced => {
                    *stalled = false;
                    true
                }
                ReadProgress::Waiting => true,
                ReadProgress::Stalled(elapsed) => {
                    warn!(path = %path.display(), ?elapsed, "Reading display pages has stopped; giving it up");
                    *stalled = true;
                    false
                }
            });

        self.page_loads.len() < before
    }

    const fn take_response_change(&mut self) -> bool {
        let unresponsive = self.is_unresponsive();
        std::mem::replace(&mut self.shown_as_unresponsive, unresponsive) != unresponsive
    }

    /// Starts a scan for appended bytes, returning the job to run with
    /// [`ScanJob::run`]. While one is running it returns `None` and asks for
    /// another scan once that one finishes, unless the running one has
    /// stopped reading: then it is given up, its result ignored, and a new one starts.
    /// If too many scans of the log are stuck already, none starts, and
    /// [`Self::check_reads`] asks for it again.
    ///
    /// When the last page is cached, someone has been looking at the end of
    /// the file, so the job also reads the last pages the scan changes. They
    /// replace the cached pages in the same update that adds the lines;
    /// otherwise rows at the tail would draw empty until a page read after
    /// the scan arrives, every time the file grows.
    pub fn begin_scan(&mut self, now: Instant) -> Option<ScanJob> {
        let progress = self.check_scan(now);
        if let ScanState::Running { rescan, .. } = &mut self.scan {
            *rescan = true;
        }

        if matches!(
            progress,
            Some(ReadProgress::Advanced | ReadProgress::Waiting)
        ) {
            return None;
        }

        // Without a slot, a stuck scan stays: its result still counts if it goes on.
        let Some(slot) = self.reads.try_slot(ReadKind::Scan) else {
            self.refused.scan = true;
            return None;
        };

        self.refused.scan = false;
        if let Some(ReadProgress::Stalled(elapsed)) = progress {
            warn!(
                path = %self.index.path().display(),
                ?elapsed,
                "A scan of the file has stopped reading; starting another"
            );
        }

        trace!(path = %self.path().display(), "Checking disk for appended bytes");
        self.scan_id += 1;
        let read = ReadGuard::default();
        let control = Arc::clone(read.control());
        // Dropping a stuck scan cancels it.
        self.scan = ScanState::Running {
            watch: StallWatch::new(now),
            rescan: false,
            read,
        };

        let tail_shown = self
            .index
            .is_cached(self.index.page_count().saturating_sub(1));

        Some(ScanJob {
            id: self.scan_id,
            cursor: self.index.scan_cursor(),
            tail_pages: if tail_shown { SCAN_TAIL_PAGES } else { 0 },
            control,
            _slot: slot,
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
            return self.ignored_scan();
        };

        if id != self.scan_id {
            // It started from a cursor the index may since have moved past.
            debug!(path = %self.path().display(), "A scan that was given up finished; ignoring it");
            return self.ignored_scan();
        }

        self.scan = ScanState::Idle;
        self.stalled.scan = false;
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
            self.page_loads.clear();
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

        if self.last_error.is_none() && self.page_loads.is_empty() && !self.refused.pages {
            // No page read is left to tell, and the log can be read.
            self.stalled.pages = false;
        }

        ScanFinish {
            changed: self.take_response_change() || changed || was_indexing,
            rescan,
        }
    }

    /// A scan that was given up has returned, so there may be a slot again.
    const fn ignored_scan(&self) -> ScanFinish {
        ScanFinish {
            changed: false,
            rescan: self.refused.scan,
        }
    }

    /// The display lines of `range` that are cached, `None` for the rest,
    /// and a job reading the missing pages and `PREFETCH_PAGES` on each
    /// side that are not already being read.
    pub fn display_lines(&mut self, range: Range<usize>, now: Instant) -> DisplayLines {
        self.give_up_stalled_pages(now);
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
            .filter(|page_ix| {
                !self
                    .page_loads
                    .iter()
                    .any(|load| load.pages.contains(page_ix))
            })
            .collect();

        if pages.is_empty() {
            return DisplayLines {
                lines: cached.lines,
                job: None,
            };
        }

        let Some(slot) = self.reads.try_slot(ReadKind::Pages) else {
            self.refused.pages = true;
            return DisplayLines {
                lines: cached.lines,
                job: None,
            };
        };

        self.refused.pages = false;
        trace!(path = %self.path().display(), pages = ?pages, "Loading display pages");
        self.page_load_id += 1;
        let read = ReadGuard::default();
        let job = PageJob {
            id: self.page_load_id,
            request: self.index.page_request(pages.iter().copied()),
            pages: pages.clone(),
            control: Arc::clone(read.control()),
            _slot: slot,
        };

        self.page_loads.push(RunningPageLoad {
            id: self.page_load_id,
            pages,
            watch: StallWatch::new(now),
            read,
        });

        DisplayLines {
            lines: cached.lines,
            job: Some(job),
        }
    }

    /// Puts pages read by a [`PageJob`] in the cache. Returns whether to draw
    /// again; even stale pages are worth a redraw, which asks for them again,
    /// as are pages refused while the log had no slot for them.
    pub fn finish_page_load(&mut self, read: PagesRead) -> bool {
        let refused = std::mem::take(&mut self.refused.pages);
        let running = self.page_loads.iter().position(|load| load.id == read.id);
        if let Some(ix) = running {
            self.page_loads.swap_remove(ix);
            self.stalled.pages = false;
        }

        let draw = self.take_response_change() || refused;
        match read.result {
            Ok(load) => {
                self.last_page_error = None;
                self.index.insert_pages(load);
                true
            }
            Err(err) if running.is_none() => {
                trace!(path = %self.path().display(), error = error_field(&err), "A page read that was given up ended");
                draw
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
                draw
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
    use crate::log_reads::{READS_PER_KIND, STALLED_AFTER};
    use std::fmt::Write as _;
    use std::io::Write as _;

    fn scan(state: &mut TailState) -> ScanFinish {
        let job = state.begin_scan(Instant::now()).expect("no scan running");
        state.finish_scan(job.run())
    }

    fn lines(state: &mut TailState, range: Range<usize>) -> Vec<String> {
        if let Some(job) = state.display_lines(range.clone(), Instant::now()).job {
            assert!(state.finish_page_load(job.read()));
        }

        let display = state.display_lines(range, Instant::now());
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
        let given_up = state.begin_scan(Instant::now()).expect("no scan running");
        let choice = EncodingChoice::Use(TextEncoding::Utf16Le);
        assert!(state.set_encoding(choice));
        assert!(!state.set_encoding(choice), "chosen already");
        let next = state
            .begin_scan(Instant::now())
            .expect("the first scan was given up");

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
        let display = state.display_lines(shown.clone(), Instant::now());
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
        let display = state.display_lines(15..20, Instant::now());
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
            .display_lines(0..2, Instant::now())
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
        let job = state.begin_scan(Instant::now()).expect("first scan starts");
        assert!(
            state.begin_scan(Instant::now()).is_none(),
            "one scan at a time"
        );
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
        let stalled = state.begin_scan(start).expect("first scan starts");
        assert!(state.is_scanning());
        assert!(
            state.begin_scan(start + STALLED_AFTER / 2).is_none(),
            "still running"
        );

        let retry = state
            .begin_scan(start + STALLED_AFTER)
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
        let slow = state.begin_scan(start).expect("first scan starts");
        let control = Arc::clone(&slow.control);
        for check in 1..10 {
            control.add_read(1);
            assert!(
                state.begin_scan(start + STALLED_AFTER * check).is_none(),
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
        let stuck = state.begin_scan(start).expect("first scan starts");
        stuck.control.add_read(1);
        let last_read = start + STALLED_AFTER;
        assert!(state.begin_scan(last_read).is_none());
        assert!(state.begin_scan(last_read + STALLED_AFTER / 2).is_none());
        assert!(state.begin_scan(last_read + STALLED_AFTER).is_some());
        assert!(stuck.run().result.is_err(), "it was cancelled");
    }

    #[test]
    fn a_scan_reports_the_bytes_it_reads() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").expect("write file");
        let mut state = TailState::new(path);
        let job = state.begin_scan(Instant::now()).expect("no scan running");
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
            .display_lines(0..1, start)
            .job
            .expect("page 0 is read");

        assert!(
            state
                .display_lines(0..1, start + STALLED_AFTER / 2)
                .job
                .is_none()
        );

        let retry = state
            .display_lines(0..1, start + STALLED_AFTER)
            .job
            .expect("a stalled read is given up");

        assert!(state.finish_page_load(retry.read()));
        assert!(
            !state.finish_page_load(stalled.read()),
            "it was cancelled, and the retry has its pages"
        );
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }

    fn check(changed: bool, rescan: bool) -> ReadCheck {
        ReadCheck { changed, rescan }
    }

    #[test]
    fn no_more_scans_start_than_the_log_has_slots_for() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        let start = Instant::now();
        let mut stuck = Vec::new();
        let mut now = start;
        for _ in 0..READS_PER_KIND {
            stuck.push(state.begin_scan(now).expect("a slot is free"));
            now += STALLED_AFTER;
        }

        for _ in 0..3 {
            assert!(state.begin_scan(now).is_none(), "all are stuck");
            now += STALLED_AFTER;
        }

        let last = stuck.pop().expect("the last scan");
        drop(stuck);
        assert!(state.check_reads(now).rescan);
        assert!(state.begin_scan(now).is_some(), "one returned");
        assert!(last.control.is_cancelled());
    }

    #[test]
    fn the_last_scan_still_counts_while_there_is_no_slot_for_another() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        let start = Instant::now();
        let _stuck = state.begin_scan(start).expect("first scan starts");
        let last = state
            .begin_scan(start + STALLED_AFTER)
            .expect("the retry starts");

        assert!(state.begin_scan(start + STALLED_AFTER * 2).is_none());
        assert!(state.is_unresponsive());
        assert!(state.finish_scan(last.run()).changed);
        assert!(!state.is_unresponsive());
        assert_eq!(state.len(), 1);
    }

    #[test]
    fn a_closed_log_opened_again_still_counts_its_stuck_scans() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let now = Instant::now();
        let mut stuck = Vec::new();
        for _ in 0..READS_PER_KIND {
            let mut closed = TailState::new(path.clone());
            stuck.push(closed.begin_scan(now).expect("a slot is free"));
        }

        assert!(stuck.iter().all(|job| job.control.is_cancelled()));
        let mut state = TailState::new(path);
        assert!(state.begin_scan(now).is_none());
        assert_eq!(state.check_reads(now), check(false, true));
        drop(stuck);
        assert!(state.begin_scan(now).is_some());
        assert_eq!(state.check_reads(now), check(false, false));
    }

    #[test]
    fn a_log_is_unresponsive_from_a_stall_until_it_is_read() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        state.set_tailing(false);
        let start = Instant::now();
        let _stuck = state.begin_scan(start).expect("first scan starts");
        assert_eq!(
            state.check_reads(start + STALLED_AFTER / 2),
            check(false, false)
        );
        assert!(!state.is_unresponsive());
        assert_eq!(state.check_reads(start + STALLED_AFTER), check(true, true));
        assert!(state.is_unresponsive());

        let retry = state
            .begin_scan(start + STALLED_AFTER)
            .expect("a stalled scan is given up");

        assert_eq!(
            state.check_reads(start + STALLED_AFTER),
            check(false, false)
        );
        assert!(state.is_unresponsive(), "the retry hasn't read anything");
        retry.control.add_read(1);
        assert_eq!(state.check_reads(start + STALLED_AFTER), check(true, false));
        assert!(!state.is_unresponsive(), "it reads again");
    }

    #[test]
    fn refused_pages_are_drawn_once_a_read_returns() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let mut now = Instant::now();
        let mut stuck = Vec::new();
        for _ in 0..READS_PER_KIND {
            let job = state.display_lines(0..1, now).job;
            stuck.push(job.expect("a slot is free"));
            now += STALLED_AFTER;
            assert!(state.check_reads(now).changed, "to ask for the page again");
        }

        assert!(state.is_unresponsive());
        assert!(state.display_lines(0..1, now).job.is_none());
        assert_eq!(state.check_reads(now), check(false, false));
        let returned = stuck.pop().expect("a stuck read").read();
        assert!(returned.result.is_err(), "it was cancelled");
        assert!(state.finish_page_load(returned), "draw again");
        let retry = state.display_lines(0..1, now).job.expect("a slot is free");
        assert!(state.finish_page_load(retry.read()));
        assert!(!state.is_unresponsive());
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }

    #[test]
    fn pages_refused_for_reads_of_another_tab_are_drawn_later() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let others: Vec<_> = (0..READS_PER_KIND)
            .map(|_| state.reads().try_slot(ReadKind::Pages).expect("free"))
            .collect();

        let now = Instant::now();
        assert!(state.display_lines(0..1, now).job.is_none());
        assert_eq!(state.check_reads(now), check(false, false));
        drop(others);
        assert_eq!(state.check_reads(now), check(true, false));
    }

    #[test]
    fn a_slow_page_read_that_keeps_reading_is_not_given_up() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let start = Instant::now();
        let slow = state
            .display_lines(0..1, start)
            .job
            .expect("page 0 is read");
        for tick in 1..5 {
            slow.control.add_read(1);
            assert_eq!(
                state.check_reads(start + STALLED_AFTER * tick),
                check(false, false)
            );
        }

        assert!(state.finish_page_load(slow.read()));
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }

    #[test]
    fn pages_being_read_are_not_requested_twice() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let display = state.display_lines(0..1, Instant::now());
        assert_eq!(display.lines, [None]);
        let job = display.job.expect("page 0 is read");
        assert_eq!(job.pages(), &HashSet::from([0]));
        assert!(
            state.display_lines(0..1, Instant::now()).job.is_none(),
            "already being read"
        );
        assert!(state.finish_page_load(job.read()));
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }
}
