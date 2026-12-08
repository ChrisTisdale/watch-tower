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

use crate::file_index::{PageLoad, PageRequest, ScanCursor, ScanDelta};
use crate::{DisplayLine, LineCopy, PagedFileIndex, ReadProblem};
use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;
use tracing::{debug, trace, warn};

/// Pages read ahead on each side of the rows on screen, so scrolling a
/// little finds them cached.
const PREFETCH_PAGES: usize = 1;

/// The most pages a scan reads back after it, the last ones it changed: more
/// rows than a tall window shows, even when the last page has only one line.
const SCAN_TAIL_PAGES: usize = 4;

/// Whether a scan is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Idle,
    Running,
    /// The file changed while the scan was running; scan again when it ends.
    RunningWithRescan,
}

/// What finishing a scan means for the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct ScanFinish {
    /// What is shown changed: lines, the error, or the end of indexing.
    pub changed: bool,
    /// The file changed during the scan, so scan again.
    pub rescan: bool,
}

/// A scan to run off the UI thread with [`ScanJob::run`], made by
/// [`TailState::begin_scan`].
#[derive(Debug)]
pub struct ScanJob {
    cursor: ScanCursor,
    /// How many of the last pages the scan changes to read with it.
    tail_pages: usize,
    file: Arc<Mutex<Option<File>>>,
}

impl ScanJob {
    /// Scans the bytes appended since the last scan, then reads the last
    /// pages the scan changed, so they go into the cache with it.
    #[must_use]
    pub fn run(self) -> ScanRun {
        let result = PagedFileIndex::scan(&self.cursor);
        let pages = result.as_ref().ok().and_then(|delta| {
            let request = delta.changed_pages(self.cursor.path(), self.tail_pages)?;
            if delta.is_reset() {
                // The shared handle may still be the replaced file's.
                Some(request.read(&mut None))
            } else {
                let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
                Some(request.read(&mut file))
            }
        });
        ScanRun { result, pages }
    }
}

/// The outcome of a [`ScanJob`], for [`TailState::finish_scan`].
#[derive(Debug)]
pub struct ScanRun {
    result: io::Result<ScanDelta>,
    /// The last pages the scan changed, read after it.
    pages: Option<io::Result<PageLoad>>,
}

/// Display pages to read off the UI thread with [`PageJob::read`].
#[derive(Debug)]
pub struct PageJob {
    request: PageRequest,
    pages: HashSet<usize>,
    file: Arc<Mutex<Option<File>>>,
}

impl PageJob {
    /// The pages being read.
    #[must_use]
    pub const fn pages(&self) -> &HashSet<usize> {
        &self.pages
    }

    /// Reads the pages through the shared file handle.
    #[must_use]
    pub fn read(self) -> PagesRead {
        let result = {
            let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
            self.request.read(&mut file)
        };
        PagesRead {
            pages: self.pages,
            result,
        }
    }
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
    /// Size and modification time of the file at the last scan.
    file_len: Option<u64>,
    modified: Option<SystemTime>,
    is_tailing: bool,
    scan: ScanState,
    /// The first scan hasn't finished yet.
    indexing: bool,
    /// Display pages being read.
    loading_pages: HashSet<usize>,
    /// The file handle display pages are read through, kept open between
    /// reads and dropped when the file is replaced or a read fails.
    page_file: Arc<Mutex<Option<File>>>,
}

impl TailState {
    /// The state of `path` before its first scan.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        let mut state = Self {
            index: PagedFileIndex::new(path),
            last_error: None,
            last_problem: None,
            file_len: None,
            modified: None,
            is_tailing: true,
            scan: ScanState::Idle,
            indexing: true,
            loading_pages: HashSet::new(),
            page_file: Arc::new(Mutex::new(None)),
        };
        state.read_metadata();
        state
    }

    /// Records the file's size and modification time.
    fn read_metadata(&mut self) {
        let metadata = std::fs::metadata(self.path()).ok();
        self.file_len = metadata.as_ref().map(Metadata::len);
        self.modified = metadata.and_then(|metadata| metadata.modified().ok());
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.index.path()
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

    /// True until the first scan has finished.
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

    /// Starts a scan for appended bytes, returning the job to run with
    /// [`ScanJob::run`]. While one is running it returns `None` and asks for
    /// another scan once that one finishes.
    ///
    /// When the last page is cached, someone has been looking at the end of
    /// the file, so the job also reads the last pages the scan changes. They
    /// replace the cached pages in the same update that adds the lines;
    /// otherwise rows at the tail would draw empty until a page read after
    /// the scan arrives, every time the file grows.
    pub fn begin_scan(&mut self) -> Option<ScanJob> {
        if self.scan != ScanState::Idle {
            self.scan = ScanState::RunningWithRescan;
            return None;
        }
        trace!(path = %self.path().display(), "Checking disk for appended bytes");
        self.scan = ScanState::Running;
        let tail_shown = self
            .index
            .is_cached(self.index.page_count().saturating_sub(1));
        Some(ScanJob {
            cursor: self.index.scan_cursor(),
            tail_pages: if tail_shown { SCAN_TAIL_PAGES } else { 0 },
            file: Arc::clone(&self.page_file),
        })
    }

    /// Applies the result of the scan [`Self::begin_scan`] started.
    pub fn finish_scan(&mut self, run: ScanRun) -> ScanFinish {
        let ScanRun { result, pages } = run;
        let rescan = self.scan == ScanState::RunningWithRescan;
        self.scan = ScanState::Idle;
        let was_indexing = std::mem::replace(&mut self.indexing, false);
        let generation = self.index.generation();
        self.read_metadata();
        let changed = match result {
            Ok(delta) => {
                let had_error = self.last_error.take().is_some();
                self.last_problem = None;
                self.index.apply_scan(delta) || had_error
            }
            Err(err) => {
                warn!(path = %self.path().display(), error = %err, "Error scanning new bytes from disk");
                let message = err.to_string();
                let changed = self.last_error.as_ref() != Some(&message);
                self.last_error = Some(message);
                self.last_problem = Some(ReadProblem::of(&err));
                changed
            }
        };

        if self.index.generation() != generation {
            // The file was replaced: read pages through a fresh handle.
            *self
                .page_file
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
        match pages {
            Some(Ok(load)) => {
                self.index.insert_pages(load);
            }
            Some(Err(err)) => {
                // The rows ask for the pages again when they are drawn.
                debug!(path = %self.path().display(), error = %err, "Failed to read the pages a scan changed");
            }
            None => {}
        }
        if changed || was_indexing {
            debug!(path = %self.path().display(), lines = self.len(), "Buffer contents changed");
        }
        ScanFinish {
            changed: changed || was_indexing,
            rescan,
        }
    }

    /// The display lines of `range` that are cached, `None` for the rest,
    /// and a job reading the missing pages and `PREFETCH_PAGES` on each
    /// side that are not already being read.
    pub fn display_lines(&mut self, range: Range<usize>) -> (Vec<Option<DisplayLine>>, Option<PageJob>) {
        let (lines, mut wanted) = self.index.cached_range(range.clone());
        let first = PagedFileIndex::page_of(range.start).saturating_sub(PREFETCH_PAGES);
        let last = PagedFileIndex::page_of(range.end.saturating_sub(1)) + PREFETCH_PAGES;
        wanted.extend((first..=last).filter(|&page_ix| !self.index.is_cached(page_ix)));
        let page_count = self.index.page_count();
        let pages: HashSet<usize> = wanted
            .into_iter()
            .filter(|&page_ix| page_ix < page_count && self.loading_pages.insert(page_ix))
            .collect();
        if pages.is_empty() {
            return (lines, None);
        }
        trace!(path = %self.path().display(), pages = ?pages, "Loading display pages");
        let job = PageJob {
            request: self.index.page_request(pages.iter().copied()),
            pages,
            file: Arc::clone(&self.page_file),
        };
        (lines, Some(job))
    }

    /// Puts pages read by a [`PageJob`] in the cache. Returns whether to draw
    /// again; even stale pages are worth a redraw, which asks for them again.
    pub fn finish_page_load(&mut self, read: PagesRead) -> bool {
        self.loading_pages
            .retain(|page_ix| !read.pages.contains(page_ix));
        match read.result {
            Ok(load) => {
                self.index.insert_pages(load);
                true
            }
            Err(err) => {
                warn!(path = %self.path().display(), error = %err, "Failed to read display pages");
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

    /// Whether the file's size or modification time differs from the last scan.
    #[must_use]
    pub fn metadata_changed(&self, metadata: Option<&Metadata>) -> bool {
        let len = metadata.map(Metadata::len);
        let modified = metadata.and_then(|metadata| metadata.modified().ok());
        len != self.file_len || modified != self.modified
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
        let (_, job) = state.display_lines(range.clone());
        if let Some(job) = job {
            assert!(state.finish_page_load(job.read()));
        }
        let (lines, job) = state.display_lines(range);
        assert!(job.is_none(), "the pages are cached");
        lines
            .into_iter()
            .map(|line| line.expect("cached").text)
            .collect()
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

    /// Rows at the tail keep their text while the file grows: the pages a
    /// scan changes are read with it, so the frame that shows new lines
    /// needs no page read and draws no empty row.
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
        // The view shows the end of the file.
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
        let (cached, job) = state.display_lines(shown.clone());
        let cached: Vec<String> = cached
            .into_iter()
            .map(|line| line.expect("the row keeps its text").text)
            .collect();
        assert_eq!(cached, expected[shown]);
        // Only prefetch pages before the tail may still be read.
        let first_shown = PagedFileIndex::page_of(tail(&state).start);
        assert!(job.is_none_or(|job| job.pages().iter().all(|&page| page < first_shown)));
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
        let (cached, job) = state.display_lines(15..20);
        assert!(cached.iter().all(Option::is_none));
        assert!(job.is_some());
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
        let (cached, _) = state.display_lines(0..2);
        let cached: Vec<_> = cached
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

    #[test]
    fn appends_change_the_metadata_and_add_lines() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path.clone());
        assert!(scan(&mut state).changed);
        let metadata = std::fs::metadata(&path).ok();
        assert!(!state.metadata_changed(metadata.as_ref()));

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open");
        file.write_all(b"two\n").expect("append");
        let metadata = std::fs::metadata(&path).ok();
        assert!(state.metadata_changed(metadata.as_ref()));
        assert!(scan(&mut state).changed);
        assert_eq!(lines(&mut state, 0..2), ["one", "two"]);
        assert!(state.metadata_changed(None), "a missing file differs");
    }

    #[test]
    fn pages_being_read_are_not_requested_twice() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write file");
        let mut state = TailState::new(path);
        assert!(scan(&mut state).changed);
        let (first, job) = state.display_lines(0..1);
        assert_eq!(first, [None]);
        let job = job.expect("page 0 is read");
        assert_eq!(job.pages(), &HashSet::from([0]));
        assert!(state.display_lines(0..1).1.is_none(), "already being read");
        assert!(state.finish_page_load(job.read()));
        assert_eq!(lines(&mut state, 0..1), ["one"]);
    }
}
