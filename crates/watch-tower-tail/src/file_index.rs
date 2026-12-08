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

//! An index of where each line starts, kept in pages, so any line of a large
//! file can be read without holding the file in memory.

use crate::line_copy::{LineCopy, LineSpan};
use crate::line_text::{DisplayLine, MAX_DISPLAY_LINE_BYTES, trim_line_ending};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use tracing::{debug, error, info, trace};

const LINES_PER_PAGE: usize = 64;
const MAX_CACHED_PAGES: usize = 32;
const FINGERPRINT_BYTES: usize = 4096;

/// What identifies a file apart from its path, so a replaced file is noticed:
/// its device and inode on Unix. Other platforms have no such identity, so
/// every file has the same one there.
#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(not(unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity;

#[cfg(unix)]
fn file_identity(metadata: &std::fs::Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

/// Reads one line into `raw` without its line ending, keeping at most `cap`
/// bytes and skipping the rest of a longer line without buffering it.
/// Returns `None` at end of file, otherwise whether the line was cut short.
pub(super) fn read_line_capped<R: BufRead>(
    reader: &mut R,
    raw: &mut Vec<u8>,
    cap: Option<usize>,
) -> io::Result<Option<bool>> {
    // Keep two extra bytes so a "\r\n" ending doesn't count against the cap.
    let keep = cap.map_or(usize::MAX, |cap| cap.saturating_add(2));
    let mut read_any = false;
    let mut dropped = false;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        read_any = true;
        let (line_part, done) = memchr::memchr(b'\n', chunk).map_or((chunk, false), |ix| (&chunk[..=ix], true));
        let room = keep.saturating_sub(raw.len());
        dropped |= line_part.len() > room;
        raw.extend_from_slice(&line_part[..line_part.len().min(room)]);
        let used = line_part.len();
        reader.consume(used);
        if done {
            break;
        }
    }
    if !read_any {
        return Ok(None);
    }
    if !dropped {
        let len = trim_line_ending(raw).len();
        raw.truncate(len);
    }
    let truncated = dropped || cap.is_some_and(|cap| raw.len() > cap);
    if let Some(cap) = cap {
        raw.truncate(cap);
    }
    Ok(Some(truncated))
}

#[cfg(not(unix))]
const fn file_identity(_metadata: &std::fs::Metadata) -> FileIdentity {
    FileIdentity
}

/// Where an index's last scan ended: everything a scan needs, so it can run
/// on a background thread while the index stays on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCursor {
    path: PathBuf,
    indexed_bytes: u64,
    total_lines: usize,
    page_offsets_len: usize,
    identity: Option<FileIdentity>,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    /// Where the first page a scan can change starts: the page of the open
    /// last line, or of the next line when the last one is complete.
    open_page_offset: u64,
    /// The index's generation and scan count, to stamp pages read right
    /// after the scan ([`ScanDelta::changed_pages`]).
    generation: u64,
    scans: u64,
}

impl ScanCursor {
    /// The file to scan.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    const fn start_of(path: PathBuf, generation: u64, scans: u64) -> Self {
        Self {
            path,
            indexed_bytes: 0,
            total_lines: 0,
            page_offsets_len: 1,
            identity: None,
            fingerprint: Vec::new(),
            last_line_start_offset: 0,
            last_line_terminated: true,
            open_page_offset: 0,
            generation,
            scans,
        }
    }
}

/// The result of a scan, applied to the index with [`PagedFileIndex::apply_scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDelta {
    /// The file was truncated or replaced, so the index restarts from the beginning.
    reset: bool,
    /// New bytes were indexed.
    has_new_data: bool,
    identity: Option<FileIdentity>,
    first_changed_line: usize,
    page_offsets_len: usize,
    new_offsets: Vec<u64>,
    total_lines: usize,
    indexed_bytes: u64,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    /// Where page `page_offsets_len - 1`, the first one this scan changed, starts.
    open_page_offset: u64,
    /// The index's generation and scan count once this delta is applied.
    generation: u64,
    scans: u64,
}

impl ScanDelta {
    /// Whether the file was truncated or replaced, so the scan started over.
    #[must_use]
    pub const fn is_reset(&self) -> bool {
        self.reset
    }

    /// Plans reading the last `max_pages` pages this scan added lines to or
    /// changed, to be put in the cache together with the scan (see
    /// [`PagedFileIndex::insert_pages`]). Rows already on screen then keep
    /// their text, and new rows have theirs, in the frame that shows the
    /// scan. Returns `None` when the scan found nothing new.
    #[must_use]
    pub fn changed_pages(&self, path: &Path, max_pages: usize) -> Option<PageRequest> {
        if !self.has_new_data || max_pages == 0 || self.total_lines == 0 {
            return None;
        }
        let first_changed = self.page_offsets_len.saturating_sub(1);
        let last = (self.total_lines - 1) / LINES_PER_PAGE;
        let first = first_changed.max((last + 1).saturating_sub(max_pages));
        let pages = (first..=last)
            .filter_map(|page_ix| {
                let offset = if page_ix == first_changed {
                    Some(self.open_page_offset)
                } else {
                    self.new_offsets
                        .get(page_ix - self.page_offsets_len)
                        .copied()
                };
                offset.map(|offset| (page_ix, offset))
            })
            .collect();
        Some(PageRequest {
            path: path.to_path_buf(),
            pages,
            stamp: PageStamp {
                generation: self.generation,
                scans: self.scans,
                stable_pages: open_line_page(self.total_lines, self.last_line_terminated),
            },
        })
    }
}

/// The page of the line that can still grow: the last one while it has no
/// line ending, otherwise the next one. Earlier pages can't change without a reset.
const fn open_line_page(total_lines: usize, last_line_terminated: bool) -> usize {
    let open_line = if last_line_terminated {
        total_lines
    } else {
        total_lines.saturating_sub(1)
    };
    open_line / LINES_PER_PAGE
}

/// Pages to read for display, made by [`PagedFileIndex::page_request`] and
/// read off the UI thread with [`PageRequest::read`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    path: PathBuf,
    /// Each page and the byte offset it starts at.
    pages: Vec<(usize, u64)>,
    stamp: PageStamp,
}

/// Pages read for display, put in the cache with [`PagedFileIndex::insert_pages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLoad {
    pages: Vec<(usize, Vec<DisplayLine>)>,
    stamp: PageStamp,
}

/// What the index looked like when a page request was made, to tell whether
/// the pages read for it still match the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PageStamp {
    generation: u64,
    /// How many scans with new data had been applied.
    scans: u64,
    /// Pages before this one can't change without a reset; later ones can
    /// change with any scan.
    stable_pages: usize,
}

impl PageRequest {
    /// Reads the pages through `file`, opening the path first if it is `None`.
    /// The handle is kept for the next request; it is dropped after an error,
    /// so the next request opens the file again.
    ///
    /// # Errors
    /// Returns [`io::Error`] if the file can't be opened, positioned or read.
    pub fn read(&self, file: &mut Option<File>) -> io::Result<PageLoad> {
        let result = self.read_with(file);
        if result.is_err() {
            *file = None;
        }
        result
    }

    fn read_with(&self, file: &mut Option<File>) -> io::Result<PageLoad> {
        let file = match file {
            Some(file) => file,
            None => file.insert(super::open_regular_file(&self.path).inspect_err(
                |err| error!(path = %self.path.display(), error = %err, "Failed to open file for loading pages"),
            )?),
        };
        let mut pages = Vec::with_capacity(self.pages.len());
        for &(page_ix, start_byte) in &self.pages {
            trace!(path = %self.path.display(), page_ix, start_byte, "Loading page from disk");
            pages.push((
                page_ix,
                PagedFileIndex::read_page_from_file(file, start_byte)?,
            ));
        }
        Ok(PageLoad {
            pages,
            stamp: self.stamp,
        })
    }
}

/// Disk-backed sparse line index with a bounded LRU page cache.
///
/// Only byte-offset checkpoints (every 64 lines) and a small window of
/// recently viewed pages are held in RAM, allowing multi-gigabyte log files
/// to be opened, scrolled, and tailed without loading the entire file.
#[derive(Debug)]
pub struct PagedFileIndex {
    path: PathBuf,
    /// `page_offsets[p]` is the byte offset of line `p * LINES_PER_PAGE`.
    page_offsets: Vec<u64>,
    total_lines: usize,
    indexed_bytes: u64,
    identity: Option<FileIdentity>,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    cache: HashMap<usize, Vec<DisplayLine>>,
    lru_order: VecDeque<usize>,
    /// Incremented whenever the index is reset after truncation or replacement.
    generation: u64,
    /// Scans with new data applied, so a page read before one is noticed.
    scans: u64,
}

impl PagedFileIndex {
    /// Creates an empty index for `path`; [`Self::scan`] and
    /// [`Self::apply_scan`] fill it.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            page_offsets: vec![0],
            total_lines: 0,
            indexed_bytes: 0,
            identity: None,
            fingerprint: Vec::new(),
            last_line_start_offset: 0,
            last_line_terminated: true,
            cache: HashMap::new(),
            lru_order: VecDeque::new(),
            generation: 0,
            scans: 0,
        }
    }

    /// Opens `path` and builds the initial sparse byte-offset index on the
    /// calling thread. The app scans in the background ([`Self::scan`]);
    /// tests use this.
    ///
    /// # Errors
    /// Returns [`io::Error`] if the file cannot be opened or read.
    #[cfg(test)]
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let mut index = Self::new(path);
        info!(path = %index.path.display(), "Opening file for paged indexing");
        if let Err(err) = index.scan_new_bytes() {
            error!(path = %index.path.display(), error = %err, "Failed to perform initial index scan of file");
            return Err(err);
        }

        debug!(path = %index.path.display(), lines = index.total_lines, bytes = index.indexed_bytes, "Initial file index scan complete");
        Ok(index)
    }

    /// The indexed file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    /// The number of lines indexed.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.total_lines
    }

    /// Whether no lines have been indexed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total_lines == 0
    }

    /// Returns a counter that changes whenever earlier lines may have changed,
    /// because the file was truncated or replaced.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Incrementally scans appended bytes on the calling thread, resetting
    /// for truncation or replacement. Returns `Ok(true)` when the indexed
    /// content changed. The app scans in the background; tests use this.
    ///
    /// # Errors
    /// Returns [`io::Error`] if opening, seeking, or reading fails.
    #[cfg(test)]
    pub fn scan_new_bytes(&mut self) -> io::Result<bool> {
        let delta = Self::scan(&self.scan_cursor())?;
        Ok(self.apply_scan(delta))
    }

    /// Returns where the last scan ended, for [`Self::scan`].
    #[must_use]
    pub fn scan_cursor(&self) -> ScanCursor {
        ScanCursor {
            path: self.path.clone(),
            indexed_bytes: self.indexed_bytes,
            total_lines: self.total_lines,
            page_offsets_len: self.page_offsets.len(),
            identity: self.identity,
            fingerprint: self.fingerprint.clone(),
            last_line_start_offset: self.last_line_start_offset,
            last_line_terminated: self.last_line_terminated,
            open_page_offset: self
                .page_offsets
                .get(open_line_page(self.total_lines, self.last_line_terminated))
                .copied()
                .unwrap_or(0),
            generation: self.generation,
            scans: self.scans,
        }
    }

    /// Scans the bytes appended since `cursor`, or the whole file if it was
    /// truncated or replaced. It does not touch the index, so it can run on a
    /// background thread; apply the result with [`Self::apply_scan`].
    ///
    /// # Errors
    /// Returns [`io::Error`] if opening, seeking, or reading fails.
    pub fn scan(cursor: &ScanCursor) -> io::Result<ScanDelta> {
        let path = &cursor.path;
        trace!(path = %path.display(), indexed_bytes = cursor.indexed_bytes, "Scanning for new file bytes");
        let mut file = super::open_regular_file(path)
            .inspect_err(|err| error!(path = %path.display(), error = %err, "Failed to open file during scan"))?;

        let metadata = file.metadata()?;
        let file_len = metadata.len();
        let identity = Some(file_identity(&metadata));
        let mut rewritten = file_len < cursor.indexed_bytes || cursor.identity != identity;
        if !rewritten && !cursor.fingerprint.is_empty() {
            file.seek(SeekFrom::Start(
                cursor.indexed_bytes - super::to_offset(cursor.fingerprint.len()),
            ))?;

            let mut fingerprint = vec![0; cursor.fingerprint.len()];
            file.read_exact(&mut fingerprint)?;
            rewritten = fingerprint != cursor.fingerprint;
        }

        let fresh;
        let base = if rewritten {
            if cursor.indexed_bytes > 0 {
                info!(path = %path.display(), old_bytes = cursor.indexed_bytes, new_bytes = file_len, "File truncated or rotated; resetting index");
            }
            // A reset bumps the generation only if something was indexed.
            let generation = cursor.generation + u64::from(cursor.indexed_bytes > 0);
            fresh = ScanCursor::start_of(path.clone(), generation, cursor.scans);
            &fresh
        } else {
            cursor
        };

        let mut delta = ScanDelta {
            reset: rewritten,
            has_new_data: false,
            identity,
            first_changed_line: base.total_lines,
            page_offsets_len: base.page_offsets_len,
            new_offsets: Vec::new(),
            total_lines: base.total_lines,
            indexed_bytes: base.indexed_bytes,
            fingerprint: base.fingerprint.clone(),
            last_line_start_offset: base.last_line_start_offset,
            last_line_terminated: base.last_line_terminated,
            open_page_offset: base.open_page_offset,
            generation: base.generation,
            scans: base.scans,
        };
        if file_len == base.indexed_bytes {
            return Ok(delta);
        }

        let scan_start = if !delta.last_line_terminated && delta.total_lines > 0 {
            // Re-scan the trailing partial line so appended bytes merge onto the same row.
            delta.total_lines -= 1;
            delta.page_offsets_len = delta
                .page_offsets_len
                .min(delta.total_lines / LINES_PER_PAGE + 1);
            delta.last_line_start_offset
        } else {
            base.indexed_bytes
        };
        delta.first_changed_line = delta.total_lines;

        file.seek(SeekFrom::Start(scan_start))?;
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut offset = scan_start;
        let mut line_start = scan_start;
        // Only newline positions are recorded, so memory use does not depend on line length.
        loop {
            let chunk = reader.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            for newline in memchr::memchr_iter(b'\n', chunk) {
                let next_line_start = offset + super::to_offset(newline) + 1;
                delta.total_lines += 1;
                delta.last_line_start_offset = line_start;
                delta.last_line_terminated = true;
                if delta.total_lines.is_multiple_of(LINES_PER_PAGE) {
                    delta.new_offsets.push(next_line_start);
                }
                line_start = next_line_start;
            }
            let len = chunk.len();
            offset += super::to_offset(len);
            reader.consume(len);
        }
        if line_start < offset {
            delta.total_lines += 1;
            delta.last_line_start_offset = line_start;
            delta.last_line_terminated = false;
        }

        let mut file = reader.into_inner();
        // An offset too large for usize is certainly past the fingerprint length.
        let fingerprint_len = usize::try_from(offset).map_or(FINGERPRINT_BYTES, |offset| offset.min(FINGERPRINT_BYTES));
        file.seek(SeekFrom::Start(offset - super::to_offset(fingerprint_len)))?;
        let mut fingerprint = vec![0; fingerprint_len];
        file.read_exact(&mut fingerprint)?;
        delta.fingerprint = fingerprint;
        delta.indexed_bytes = offset;
        delta.has_new_data = true;
        delta.scans += 1;
        Ok(delta)
    }

    /// Applies a scan result. The scan must have started from this index's
    /// current [`Self::scan_cursor`]. Returns true if the content changed.
    pub fn apply_scan(&mut self, delta: ScanDelta) -> bool {
        if delta.reset {
            self.reset();
        }
        self.identity = delta.identity;
        if !delta.has_new_data {
            return delta.reset;
        }

        let previous_lines = self.total_lines;
        for page_ix in delta.first_changed_line / LINES_PER_PAGE..=delta.total_lines / LINES_PER_PAGE {
            self.invalidate_page(page_ix);
        }
        self.page_offsets.truncate(delta.page_offsets_len);
        self.page_offsets.extend(delta.new_offsets);
        self.total_lines = delta.total_lines;
        self.last_line_start_offset = delta.last_line_start_offset;
        self.last_line_terminated = delta.last_line_terminated;
        self.indexed_bytes = delta.indexed_bytes;
        self.fingerprint = delta.fingerprint;
        self.scans += 1;
        debug!(
            path = %self.path.display(),
            new_lines = self.total_lines.saturating_sub(previous_lines),
            total_lines = self.total_lines,
            indexed_bytes = self.indexed_bytes,
            "Indexed newly appended bytes"
        );
        true
    }

    /// The display lines of `range` that are in the page cache, `None` for
    /// the others, and the pages that hold the missing ones. Nothing is read
    /// from disk: load those pages with [`Self::page_request`].
    pub fn cached_range(&mut self, range: Range<usize>) -> (Vec<Option<DisplayLine>>, Vec<usize>) {
        let end = range.end.min(self.total_lines);
        let start = range.start.min(end);
        let mut missing = Vec::new();
        let lines = (start..end)
            .map(|line_ix| {
                let page_ix = line_ix / LINES_PER_PAGE;
                let line = self
                    .cache
                    .get(&page_ix)
                    .and_then(|page| page.get(line_ix % LINES_PER_PAGE).cloned());
                if line.is_none() && missing.last() != Some(&page_ix) {
                    missing.push(page_ix);
                }
                line
            })
            .collect();
        let mut touched: Vec<usize> = (start / LINES_PER_PAGE..end.div_ceil(LINES_PER_PAGE))
            .filter(|page_ix| self.cache.contains_key(page_ix))
            .collect();
        touched.dedup();
        for page_ix in touched {
            self.touch_lru(page_ix);
        }
        (lines, missing)
    }

    /// Whether page `page_ix` is in the cache.
    #[must_use]
    pub fn is_cached(&self, page_ix: usize) -> bool {
        self.cache.contains_key(&page_ix)
    }

    /// The page holding `line_ix`.
    #[must_use]
    pub const fn page_of(line_ix: usize) -> usize {
        line_ix / LINES_PER_PAGE
    }

    /// How many pages the indexed lines take.
    #[must_use]
    pub const fn page_count(&self) -> usize {
        self.total_lines.div_ceil(LINES_PER_PAGE)
    }

    /// Plans reading `pages` (those past the indexed lines are left out).
    #[must_use]
    pub fn page_request(&self, pages: impl IntoIterator<Item = usize>) -> PageRequest {
        let page_count = self.page_count();
        PageRequest {
            path: self.path.clone(),
            pages: pages
                .into_iter()
                .filter(|&page_ix| page_ix < page_count)
                .map(|page_ix| {
                    (
                        page_ix,
                        self.page_offsets.get(page_ix).copied().unwrap_or(0),
                    )
                })
                .collect(),
            stamp: self.page_stamp(),
        }
    }

    const fn page_stamp(&self) -> PageStamp {
        PageStamp {
            generation: self.generation,
            scans: self.scans,
            // The last line can still grow while it has no line ending.
            stable_pages: open_line_page(self.total_lines, self.last_line_terminated),
        }
    }

    /// Puts pages read for a [`PageRequest`] in the cache. Pages that may
    /// have changed since the request (all of them after a reset, the last
    /// pages after a scan) are dropped. Returns how many pages were cached.
    pub fn insert_pages(&mut self, load: PageLoad) -> usize {
        let stamp = load.stamp;
        if stamp.generation != self.generation {
            trace!(path = %self.path.display(), "File replaced since the pages were read; dropping them");
            return 0;
        }
        let mut inserted = 0;
        for (page_ix, lines) in load.pages {
            if page_ix >= stamp.stable_pages && stamp.scans != self.scans {
                trace!(path = %self.path.display(), page_ix, "Page changed since it was read; dropping it");
                continue;
            }
            self.insert_page(page_ix, lines);
            inserted += 1;
        }
        inserted
    }

    fn insert_page(&mut self, page_ix: usize, lines: Vec<DisplayLine>) {
        if self.cache.insert(page_ix, lines).is_some() {
            self.touch_lru(page_ix);
            return;
        }
        if self.cache.len() > MAX_CACHED_PAGES
            && let Some(evict) = self.lru_order.pop_front()
        {
            trace!(path = %self.path.display(), evicted_page = evict, "Evicting page from LRU cache");
            self.cache.remove(&evict);
        }
        self.lru_order.push_back(page_ix);
    }

    /// Reads a contiguous range of display lines using the bounded LRU page
    /// cache, reading missing pages on the calling thread. The app reads
    /// pages in the background ([`Self::cached_range`]); tests use this.
    #[cfg(test)]
    pub fn read_range(&mut self, range: Range<usize>) -> Vec<String> {
        let end = range.end.min(self.total_lines);
        let start = range.start.min(end);
        trace!(path = %self.path.display(), start, end, total_lines = self.total_lines, "Reading line range from index");
        let mut out = Vec::with_capacity(end - start);

        for ix in start..end {
            out.push(self.get_display_line(ix).unwrap_or_default().text);
        }

        out
    }

    /// Plans reading the whole text of `ranges` (for the clipboard): one
    /// span per range, clipped to the indexed lines, so a range past the end
    /// reads as an empty string. Reading happens later with
    /// [`LineCopy::read`], off the UI thread.
    #[must_use]
    pub fn line_copy(&self, ranges: impl IntoIterator<Item = Range<usize>>) -> LineCopy {
        let spans = ranges
            .into_iter()
            .map(|range| {
                let end = range.end.min(self.total_lines);
                let start = range.start.min(end);
                LineSpan {
                    page_start: self
                        .page_offsets
                        .get(start / LINES_PER_PAGE)
                        .copied()
                        .unwrap_or(0),
                    skip: start % LINES_PER_PAGE,
                    count: end - start,
                }
            })
            .collect();
        LineCopy {
            path: self.path.clone(),
            spans,
        }
    }

    #[cfg(test)]
    fn get_display_line(&mut self, line_ix: usize) -> Option<DisplayLine> {
        if line_ix >= self.total_lines {
            tracing::warn!(path = %self.path.display(), line_ix, total_lines = self.total_lines, "Requested line index out of bounds");
            return None;
        }

        let page_ix = line_ix / LINES_PER_PAGE;
        let offset_in_page = line_ix % LINES_PER_PAGE;
        if self.cache.contains_key(&page_ix) {
            self.touch_lru(page_ix);
        } else {
            self.load_page(page_ix).ok()?;
        }

        self.cache
            .get(&page_ix)
            .and_then(|page| page.get(offset_in_page).cloned())
    }

    #[cfg(test)]
    fn load_page(&mut self, page_ix: usize) -> io::Result<()> {
        let load = self.page_request([page_ix]).read(&mut None)?;
        self.insert_pages(load);
        Ok(())
    }

    fn read_page_from_file(file: &mut File, start_byte: u64) -> io::Result<Vec<DisplayLine>> {
        file.seek(SeekFrom::Start(start_byte))?;
        let mut reader = BufReader::new(file);
        let mut lines = Vec::with_capacity(LINES_PER_PAGE);
        let mut raw = Vec::new();
        let cap = Some(MAX_DISPLAY_LINE_BYTES);

        for _ in 0..LINES_PER_PAGE {
            raw.clear();
            let Some(truncated) = read_line_capped(&mut reader, &mut raw, cap)? else {
                break;
            };

            lines.push(DisplayLine::decode(&raw, truncated));
        }

        Ok(lines)
    }

    fn reset(&mut self) {
        if self.indexed_bytes > 0 {
            info!(path = %self.path.display(), "resetting file index");
            // Only discarding indexed content invalidates what callers have seen.
            self.generation += 1;
        }
        self.page_offsets = vec![0];
        self.total_lines = 0;
        self.indexed_bytes = 0;
        self.fingerprint.clear();
        self.last_line_start_offset = 0;
        self.last_line_terminated = true;
        self.cache.clear();
        self.lru_order.clear();
    }

    fn invalidate_page(&mut self, page_ix: usize) {
        self.cache.remove(&page_ix);
        self.lru_order.retain(|&p| p != page_ix);
    }

    fn touch_lru(&mut self, page_ix: usize) {
        self.lru_order.retain(|&p| p != page_ix);
        self.lru_order.push_back(page_ix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LineCopyError, MAX_COPY_BYTES};
    use std::fmt::Write as _;
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    /// A path for a test file named `name` in a new temporary folder, which
    /// is removed (with the file) when the returned guard is dropped.
    fn temp_file(name: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("create temporary folder");
        let path = dir.path().join(format!("{name}.log"));
        (dir, path)
    }

    #[test]
    fn paginates_and_evicts_lru_without_loading_full_file() {
        let (_path_dir, path) = temp_file("paginate");
        {
            let mut f = File::create(&path).expect("create file");
            for i in 0..2500 {
                writeln!(f, "line-{i:04} payload").expect("write line");
            }
        }

        let mut index = PagedFileIndex::open(path).expect("open index");
        assert_eq!(index.len(), 2500);

        // Read across >32 pages to trigger LRU eviction
        for page in 0..38 {
            let line_ix = page * LINES_PER_PAGE;
            let batch = index.read_range(line_ix..line_ix + 1);
            assert_eq!(batch[0], format!("line-{line_ix:04} payload"));
        }
        assert!(index.cache.len() <= MAX_CACHED_PAGES);

        let picked = index
            .line_copy([0..1, 64..66, 2499..2600])
            .read(MAX_COPY_BYTES)
            .expect("read copy");
        assert_eq!(
            picked,
            vec![
                "line-0000 payload",
                "line-0064 payload\nline-0065 payload",
                "line-2499 payload"
            ]
        );
        assert!(matches!(
            index.line_copy(std::iter::once(0..2500)).read(1000),
            Err(LineCopyError::TooLarge { limit: 1000 })
        ));
    }

    #[test]
    fn display_pages_load_off_the_index_and_stale_loads_are_dropped() {
        let (_path_dir, path) = temp_file("page-load");
        {
            let mut f = File::create(&path).expect("create file");
            for i in 0..100 {
                writeln!(f, "row {i}").expect("write line");
            }
            write!(f, "partial").expect("write partial line");
        }
        let mut index = PagedFileIndex::open(path.clone()).expect("open index");
        assert_eq!(index.page_count(), 2);

        let (lines, missing) = index.cached_range(60..70);
        assert!(lines.iter().all(Option::is_none));
        assert_eq!(missing, vec![0, 1]);

        // Pages past the end are not requested.
        let mut file = None;
        let load = index
            .page_request([0, 1, 9])
            .read(&mut file)
            .expect("read pages");
        assert!(file.is_some(), "the handle is kept for the next read");
        assert_eq!(index.insert_pages(load), 2);
        let (lines, missing) = index.cached_range(98..101);
        assert_eq!(missing, Vec::<usize>::new());
        let texts: Vec<Option<String>> = lines
            .into_iter()
            .map(|line| line.map(|line| line.text))
            .collect();
        assert_eq!(
            texts,
            vec![Some("row 98".into()), Some("row 99".into()), Some("partial".into())]
        );

        // A scan after the read changes the last page, so it is dropped; the
        // first page can't change without a reset, so it is kept.
        let load = index
            .page_request([0, 1])
            .read(&mut file)
            .expect("read pages");
        OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(b" line\n"))
            .expect("append");
        assert!(index.scan_new_bytes().expect("scan"));
        assert_eq!(index.insert_pages(load), 1);

        // After a reset nothing read before it is kept.
        let load = index.page_request([0]).read(&mut file).expect("read pages");
        fs::write(&path, "new\n").expect("truncate");
        assert!(index.scan_new_bytes().expect("scan"));
        assert_eq!(index.insert_pages(load), 0);
    }

    #[test]
    fn incremental_append_merges_partial_line_and_handles_truncation() {
        let (_path_dir, path) = temp_file("append-truncate");
        fs::write(&path, "first line\npartial").expect("seed file");

        let mut index = PagedFileIndex::open(path.clone()).expect("open index");
        assert_eq!(index.len(), 2);
        assert_eq!(index.read_range(0..2), vec!["first line", "partial"]);

        {
            let mut f = OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("open append");
            write!(f, " completed\nthird line\n").expect("append");
        }

        assert!(index.scan_new_bytes().expect("rescan"));
        assert_eq!(index.len(), 3);
        assert_eq!(index.generation(), 0, "appends keep the generation");
        assert_eq!(
            index.read_range(0..3),
            vec!["first line", "partial completed", "third line"]
        );

        // Truncate file to simulate log rotation
        fs::write(&path, "fresh\n").expect("truncate");
        assert!(index.scan_new_bytes().expect("rescan truncated"));
        assert_eq!(index.len(), 1);
        assert_eq!(index.generation(), 1, "truncation starts a new generation");
        assert_eq!(index.read_range(0..1), vec!["fresh"]);
    }

    #[test]
    fn truncation_to_empty_reports_change_and_clears_cache() {
        let (_path_dir, path) = temp_file("empty-truncation");
        fs::write(&path, "old line\n").unwrap();
        let mut index = PagedFileIndex::open(path.clone()).unwrap();
        assert_eq!(index.read_range(0..1), vec!["old line"]);
        fs::write(&path, "").unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert!(index.is_empty());
    }

    #[test]
    fn replacement_and_regrowth_rebuild_cached_pages() {
        let (_path_dir, path) = temp_file("replacement");
        let (_replacement_dir, replacement) = temp_file("replacement-new");
        fs::write(&path, "old line\nsecond\n").unwrap();
        let mut index = PagedFileIndex::open(path.clone()).unwrap();
        assert_eq!(index.read_range(0..2), vec!["old line", "second"]);
        fs::write(&replacement, "new line\nthird!\n").unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.read_range(0..2), vec!["new line", "third!"]);
        fs::write(&path, "rewritten\nwith more lines\nextra\n").unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(
            index.read_range(0..3),
            vec!["rewritten", "with more lines", "extra"]
        );
        assert_eq!(
            index.line_copy([0..1, 2..3]).read(MAX_COPY_BYTES).unwrap(),
            vec!["rewritten", "extra"]
        );
    }

    #[test]
    fn decodes_invalid_utf8_lossily() {
        let (_path_dir, path) = temp_file("lossy");
        fs::write(&path, b"ok \xff\xfe bytes\n").expect("write raw bytes");

        let mut index = PagedFileIndex::open(path).expect("open");
        assert_eq!(index.len(), 1);
        let lines = index.read_range(0..1);
        assert!(lines[0].starts_with("ok "));
        assert!(lines[0].ends_with(" bytes"));
    }

    #[test]
    fn capped_line_reads_skip_long_lines_without_buffering_them() {
        let data = format!("short\r\n{}\n{}\nlast", "x".repeat(10), "y".repeat(8));
        let mut reader = BufReader::with_capacity(4, data.as_bytes());
        let mut raw = Vec::new();
        let mut next = |raw: &mut Vec<u8>| {
            raw.clear();
            read_line_capped(&mut reader, raw, Some(8)).unwrap()
        };
        assert_eq!(next(&mut raw), Some(false));
        assert_eq!(raw, b"short");
        assert_eq!(next(&mut raw), Some(true));
        assert_eq!(raw, b"xxxxxxxx");
        assert_eq!(next(&mut raw), Some(false));
        assert_eq!(raw, b"yyyyyyyy");
        assert_eq!(next(&mut raw), Some(false));
        assert_eq!(raw, b"last");
        assert_eq!(next(&mut raw), None);
    }

    #[test]
    fn page_offsets_stay_correct_across_many_incremental_scans() {
        let (_path_dir, path) = temp_file("many-appends");
        fs::write(&path, "").unwrap();
        let mut index = PagedFileIndex::open(path.clone()).unwrap();
        let mut expected = Vec::new();
        for i in 0..300 {
            let mut f = OpenOptions::new().append(true).open(&path).unwrap();
            // Write each line in two parts so scans see partial lines.
            write!(f, "line-{i:03}").unwrap();
            index.scan_new_bytes().unwrap();
            writeln!(f, " end").unwrap();
            index.scan_new_bytes().unwrap();
            expected.push(format!("line-{i:03} end"));
        }
        assert_eq!(index.len(), 300);
        let mut fresh = PagedFileIndex::open(path).unwrap();
        assert_eq!(index.page_offsets, fresh.page_offsets);
        assert_eq!(index.read_range(0..300), expected);
        assert_eq!(fresh.read_range(250..252), expected[250..252]);
    }

    #[test]
    fn a_partial_line_on_a_page_boundary_completes_into_that_page() {
        let (_path_dir, path) = temp_file("boundary");
        let mut full = String::new();
        for i in 0..LINES_PER_PAGE {
            writeln!(full, "line {i}").unwrap();
        }
        fs::write(&path, format!("{full}tail")).unwrap();
        let mut index = PagedFileIndex::open(path.clone()).unwrap();
        assert_eq!(index.len(), LINES_PER_PAGE + 1);
        assert_eq!(
            index.read_range(LINES_PER_PAGE..LINES_PER_PAGE + 1),
            ["tail"]
        );

        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, " end").unwrap();
        index.scan_new_bytes().unwrap();
        assert_eq!(index.len(), LINES_PER_PAGE + 1);
        assert_eq!(
            index.read_range(LINES_PER_PAGE - 1..LINES_PER_PAGE + 1),
            ["line 63", "tail end"]
        );
        assert_eq!(
            index.page_offsets,
            PagedFileIndex::open(path).unwrap().page_offsets
        );
    }

    #[test]
    fn crlf_line_endings_are_not_shown() {
        let (_path_dir, path) = temp_file("crlf");
        fs::write(&path, "one\r\ntwo\r\n\r\nthree").unwrap();
        let mut index = PagedFileIndex::open(path).unwrap();
        assert_eq!(index.read_range(0..4), ["one", "two", "", "three"]);
    }

    /// Appending a file in random chunks and scanning after each gives the
    /// same index as opening the finished file.
    #[test]
    fn scanning_random_appends_matches_a_fresh_index() {
        // A small xorshift generator keeps the test deterministic without a dependency.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % bound).unwrap()
        };
        for round in 0..20 {
            let (_path_dir, path) = temp_file(&format!("random-{round}"));
            fs::write(&path, "").unwrap();
            let mut index = PagedFileIndex::open(path.clone()).unwrap();
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            for _ in 0..=next(60) {
                let chunk: String = (0..next(200))
                    .map(|_| match next(10) {
                        0 => '\n',
                        1 => '\r',
                        _ => 'x',
                    })
                    .collect();
                file.write_all(chunk.as_bytes()).unwrap();
                index.scan_new_bytes().unwrap();
            }
            let mut fresh = PagedFileIndex::open(path).unwrap();
            assert_eq!(index.len(), fresh.len(), "round {round}");
            assert_eq!(index.page_offsets, fresh.page_offsets, "round {round}");
            let len = fresh.len();
            assert_eq!(
                index.read_range(0..len),
                fresh.read_range(0..len),
                "round {round}"
            );
        }
    }
}
