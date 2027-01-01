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

use crate::decoding_reader::DecodingReader;
use crate::encoding::{DETECTION_BYTES, EncodingChoice, TextEncoding, read_start};
use crate::error_field;
use crate::line_copy::{LineCopy, LineSpan};
use crate::line_ends::LineEnds;
use crate::line_text::{DisplayLine, MAX_DISPLAY_LINE_BYTES, trim_line_ending};
use crate::source::{LogSource, SourceReader};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tracing::{debug, trace};

const LINES_PER_PAGE: usize = 64;
const MAX_CACHED_PAGES: usize = 32;
const FINGERPRINT_BYTES: usize = 4096;

/// The volume (or device) a file is on and its number there.
type FileIdentity = (u64, u64);

#[cfg(unix)]
fn file_identity(file: &File) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    file.metadata()
        .inspect_err(|err| {
            trace!(
                error = error_field(err),
                "Failed to read the file's identity"
            );
        })
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(file: &File) -> Option<FileIdentity> {
    // Without it, a replacement that is not shorter and matches the old fingerprint goes unnoticed.
    winapi_util::file::information(file)
        .inspect_err(|err| {
            trace!(
                error = error_field(err),
                "Failed to read the file's identity"
            );
        })
        .ok()
        .map(|info| (info.volume_serial_number(), info.file_index()))
}

fn read_before(file: &mut File, end: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(end - super::to_offset(len)))?;
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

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

/// Where an index's last scan ended: everything a scan needs, so it can run
/// on a background thread while the index stays on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCursor {
    source: LogSource,
    choice: EncodingChoice,
    scanned_choice: EncodingChoice,
    encoding: TextEncoding,
    indexed_bytes: u64,
    total_lines: usize,
    page_offsets_len: usize,
    identity: Option<FileIdentity>,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    open_page_offset: u64,
    generation: u64,
    scans: u64,
}

impl ScanCursor {
    /// The file to scan.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.source.path()
    }

    /// The log to scan.
    #[must_use]
    pub const fn source(&self) -> &LogSource {
        &self.source
    }

    fn start_over(&self) -> Self {
        Self {
            source: self.source.clone(),
            choice: self.choice,
            scanned_choice: self.choice,
            encoding: self.encoding,
            indexed_bytes: 0,
            total_lines: 0,
            page_offsets_len: 1,
            identity: None,
            fingerprint: Vec::new(),
            last_line_start_offset: 0,
            last_line_terminated: true,
            open_page_offset: 0,
            // Only discarding indexed content invalidates what callers have seen.
            generation: self.generation + u64::from(self.indexed_bytes > 0),
            scans: self.scans,
        }
    }

    /// The first bytes of the log, if its encoding has to be found out again.
    fn read_start_if_needed(&self, file: &mut File, rewritten: bool) -> io::Result<Option<Vec<u8>>> {
        // A log this short may have been read in the middle of its byte order mark.
        let short = self.indexed_bytes < super::to_offset(DETECTION_BYTES);
        if rewritten || short || self.choice != self.scanned_choice {
            read_start(file).map(Some)
        } else {
            Ok(None)
        }
    }
}

/// Shared with a running scan, to stop it and to tell a slow scan from one
/// that is stuck in a read.
#[derive(Debug, Default)]
pub struct ScanControl {
    cancelled: AtomicBool,
    bytes_read: AtomicU64,
}

impl ScanControl {
    /// Stops the scan at its next read.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// How many bytes the scan has read so far.
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub(super) fn add_read(&self, bytes: usize) {
        self.bytes_read
            .fetch_add(super::to_offset(bytes), Ordering::Relaxed);
    }
}

/// The result of a scan, applied to the index with [`PagedFileIndex::apply_scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDelta {
    reset: bool,
    has_new_data: bool,
    choice: EncodingChoice,
    encoding: TextEncoding,
    identity: Option<FileIdentity>,
    first_changed_line: usize,
    page_offsets_len: usize,
    new_offsets: Vec<u64>,
    total_lines: usize,
    indexed_bytes: u64,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    open_page_offset: u64,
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
    pub fn changed_pages(&self, source: &LogSource, max_pages: usize) -> Option<PageRequest> {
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
            source: source.clone(),
            encoding: self.encoding,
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
    source: LogSource,
    encoding: TextEncoding,
    pages: Vec<(usize, u64)>,
    stamp: PageStamp,
}

/// Pages read for display, put in the cache with [`PagedFileIndex::insert_pages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLoad {
    pages: Vec<(usize, Vec<DisplayLine>)>,
    stamp: PageStamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PageStamp {
    generation: u64,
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
    pub fn read(&self, file: &mut Option<SourceReader>) -> io::Result<PageLoad> {
        let result = self.read_with(file);
        if result.is_err() {
            *file = None;
        }

        result
    }

    fn read_with(&self, file: &mut Option<SourceReader>) -> io::Result<PageLoad> {
        let file = match file {
            Some(file) => file,
            None => file.insert(self.source.open()?),
        };

        let mut pages = Vec::with_capacity(self.pages.len());
        for &(page_ix, start_byte) in &self.pages {
            trace!(path = %self.source.path().display(), page_ix, start_byte, "Loading page from disk");
            pages.push((
                page_ix,
                PagedFileIndex::read_page_from_file(file, self.encoding, start_byte)?,
            ));
        }

        Ok(PageLoad {
            pages,
            stamp: self.stamp.clone(),
        })
    }
}

/// What [`PagedFileIndex::cached_range`] found in the page cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedRange {
    /// The display lines of the range, `None` for those not in the cache.
    pub lines: Vec<Option<DisplayLine>>,
    /// The pages that hold the missing lines.
    pub missing_pages: Vec<usize>,
}

/// Disk-backed sparse line index with a bounded LRU page cache.
///
/// Only byte-offset checkpoints (every 64 lines) and a small window of
/// recently viewed pages are held in RAM, allowing multi-gigabyte log files
/// to be opened, scrolled, and tailed without loading the entire file.
#[derive(Debug)]
pub struct PagedFileIndex {
    source: LogSource,
    choice: EncodingChoice,
    scanned_choice: EncodingChoice,
    encoding: TextEncoding,
    page_offsets: Vec<u64>,
    total_lines: usize,
    indexed_bytes: u64,
    identity: Option<FileIdentity>,
    fingerprint: Vec<u8>,
    last_line_start_offset: u64,
    last_line_terminated: bool,
    cache: HashMap<usize, Vec<DisplayLine>>,
    lru_order: VecDeque<usize>,
    generation: u64,
    scans: u64,
}

impl PagedFileIndex {
    /// Creates an empty index for `source`; [`Self::scan`] and
    /// [`Self::apply_scan`] fill it.
    #[must_use]
    pub fn new(source: impl Into<LogSource>) -> Self {
        Self {
            source: source.into(),
            choice: EncodingChoice::Detect,
            scanned_choice: EncodingChoice::Detect,
            encoding: TextEncoding::Utf8,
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

    /// Opens `source` and builds the initial sparse byte-offset index on the
    /// calling thread. The app scans in the background ([`Self::scan`]);
    /// tests use this.
    ///
    /// # Errors
    /// Returns [`io::Error`] if the file cannot be opened or read.
    pub fn open(source: impl Into<LogSource>) -> io::Result<Self> {
        let started = std::time::Instant::now();
        let mut index = Self::new(source);
        index.scan_new_bytes()?;
        debug!(
            path = %index.source.path().display(),
            lines = index.total_lines,
            bytes = index.indexed_bytes,
            elapsed = ?started.elapsed(),
            "Indexed the file"
        );

        Ok(index)
    }

    /// The indexed file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.source.path()
    }

    /// Where the log's text comes from.
    #[must_use]
    pub const fn source(&self) -> &LogSource {
        &self.source
    }

    /// Reads the log in `choice` from now on. A log already indexed keeps its
    /// lines until the next scan, which starts over if the encoding differs.
    #[must_use]
    pub const fn with_encoding(mut self, choice: EncodingChoice) -> Self {
        self.set_encoding(choice);
        self
    }

    /// See [`Self::with_encoding`].
    pub const fn set_encoding(&mut self, choice: EncodingChoice) {
        self.choice = choice;
        if self.indexed_bytes == 0 {
            self.scanned_choice = choice;
        }
    }

    /// The encoding chosen for the log.
    #[must_use]
    pub const fn encoding_choice(&self) -> EncodingChoice {
        self.choice
    }

    /// The choice the indexed lines were read with, which is an earlier one
    /// until the scan after [`Self::set_encoding`].
    #[must_use]
    pub const fn scanned_encoding_choice(&self) -> EncodingChoice {
        self.scanned_choice
    }

    /// The encoding the indexed lines were read in.
    #[must_use]
    pub const fn encoding(&self) -> TextEncoding {
        self.encoding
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
    pub fn scan_new_bytes(&mut self) -> io::Result<bool> {
        let delta = Self::scan(&self.scan_cursor(), &ScanControl::default())?;
        Ok(self.apply_scan(delta))
    }

    /// Returns where the last scan ended, for [`Self::scan`].
    #[must_use]
    pub fn scan_cursor(&self) -> ScanCursor {
        ScanCursor {
            source: self.source.clone(),
            choice: self.choice,
            scanned_choice: self.scanned_choice,
            encoding: self.encoding,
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
    /// background thread; apply the result with [`Self::apply_scan`]. It stops
    /// when `control` is cancelled.
    ///
    /// # Errors
    /// Returns [`io::Error`] if opening, seeking, or reading fails, or if the
    /// scan was cancelled.
    pub fn scan(cursor: &ScanCursor, control: &ScanControl) -> io::Result<ScanDelta> {
        let path = cursor.path();
        trace!(path = %path.display(), indexed_bytes = cursor.indexed_bytes, "Scanning for new file bytes");
        let file = super::open_regular_file(path).inspect_err(
            |err| trace!(path = %path.display(), error = error_field(err), "Couldn't open the file to scan it"),
        )?;

        let file_len = file.metadata()?.len();
        let identity = file_identity(&file);
        Self::scan_file(cursor, file, file_len, identity, control)
    }

    fn scan_file(
        cursor: &ScanCursor,
        mut file: File,
        file_len: u64,
        identity: Option<FileIdentity>,
        control: &ScanControl,
    ) -> io::Result<ScanDelta> {
        let path = cursor.path();
        let replaced = matches!((cursor.identity, identity), (Some(known), Some(current)) if known != current);
        let mut rewritten = replaced || file_len < cursor.indexed_bytes;
        if !rewritten && !cursor.fingerprint.is_empty() {
            let len = cursor.fingerprint.len();
            rewritten = read_before(&mut file, cursor.indexed_bytes, len)? != cursor.fingerprint;
        }

        let start = cursor.read_start_if_needed(&mut file, rewritten)?;
        let encoding = start
            .as_deref()
            .map_or(cursor.encoding, |start| cursor.choice.resolve(start));

        rewritten |= cursor.indexed_bytes > 0 && encoding != cursor.encoding;

        let fresh;
        let base = if rewritten {
            if cursor.indexed_bytes > 0 {
                debug!(path = %path.display(), old_bytes = cursor.indexed_bytes, new_bytes = file_len, "File truncated, replaced or read in another encoding; indexing it again");
            }

            fresh = cursor.start_over();
            &fresh
        } else {
            cursor
        };

        let mut delta = ScanDelta {
            reset: rewritten,
            has_new_data: false,
            choice: cursor.choice,
            encoding,
            identity: identity.or(base.identity),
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

        let mark = encoding.byte_order_mark();
        let scan_start = if scan_start == 0 && start.is_some_and(|start| start.starts_with(mark)) {
            super::to_offset(mark.len())
        } else {
            scan_start
        };

        delta.first_changed_line = delta.total_lines;

        file.seek(SeekFrom::Start(scan_start))?;
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut line_ends = LineEnds::new(encoding, scan_start);
        let mut line_start = scan_start;
        // Only newline positions are recorded, so memory use does not depend on line length.
        loop {
            if control.is_cancelled() {
                return Err(io::Error::other("scan cancelled"));
            }

            let chunk = reader.fill_buf()?;
            if chunk.is_empty() {
                break;
            }

            line_ends.scan(chunk, |next_line_start| {
                delta.total_lines += 1;
                delta.last_line_start_offset = line_start;
                delta.last_line_terminated = true;
                if delta.total_lines.is_multiple_of(LINES_PER_PAGE) {
                    delta.new_offsets.push(next_line_start);
                }

                line_start = next_line_start;
            });

            let len = chunk.len();
            reader.consume(len);
            control.add_read(len);
        }

        let offset = line_ends.offset();
        if line_start < offset {
            delta.total_lines += 1;
            delta.last_line_start_offset = line_start;
            delta.last_line_terminated = false;
        }

        let mut file = reader.into_inner();
        // An offset too large for usize is certainly past the fingerprint length.
        let fingerprint_len = usize::try_from(offset).map_or(FINGERPRINT_BYTES, |offset| offset.min(FINGERPRINT_BYTES));
        delta.fingerprint = read_before(&mut file, offset, fingerprint_len)?;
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
        self.encoding = delta.encoding;
        self.scanned_choice = delta.choice;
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
        trace!(
            path = %self.source.path().display(),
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
    pub fn cached_range(&mut self, range: Range<usize>) -> CachedRange {
        let end = range.end.min(self.total_lines);
        let start = range.start.min(end);
        let mut missing_pages = Vec::new();
        let lines = (start..end)
            .map(|line_ix| {
                let page_ix = line_ix / LINES_PER_PAGE;
                let line = self
                    .cache
                    .get(&page_ix)
                    .and_then(|page| page.get(line_ix % LINES_PER_PAGE).cloned());

                if line.is_none() && missing_pages.last() != Some(&page_ix) {
                    missing_pages.push(page_ix);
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

        CachedRange {
            lines,
            missing_pages,
        }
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
            source: self.source.clone(),
            encoding: self.encoding,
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
            trace!(path = %self.source.path().display(), "File replaced since the pages were read; dropping them");
            return 0;
        }

        let mut inserted = 0;
        for (page_ix, lines) in load.pages {
            if page_ix >= stamp.stable_pages && stamp.scans != self.scans {
                trace!(path = %self.source.path().display(), page_ix, "Page changed since it was read; dropping it");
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
            trace!(path = %self.source.path().display(), evicted_page = evict, "Evicting page from LRU cache");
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
        trace!(path = %self.source.path().display(), start, end, total_lines = self.total_lines, "Reading line range from index");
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
            source: self.source.clone(),
            encoding: self.encoding,
            spans,
        }
    }

    #[cfg(test)]
    fn get_display_line(&mut self, line_ix: usize) -> Option<DisplayLine> {
        if line_ix >= self.total_lines {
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

    fn read_page_from_file(
        file: &mut SourceReader,
        encoding: TextEncoding,
        start_byte: u64,
    ) -> io::Result<Vec<DisplayLine>> {
        file.seek(SeekFrom::Start(start_byte))?;
        let mut reader = BufReader::new(DecodingReader::new(file, encoding, start_byte));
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
    use std::path::PathBuf;

    struct TempFile {
        _dir: tempfile::TempDir,
        path: PathBuf,
    }

    fn temp_file(name: &str) -> TempFile {
        let dir = tempfile::tempdir().expect("create temporary folder");
        let path = dir.path().join(format!("{name}.log"));
        TempFile { _dir: dir, path }
    }

    #[test]
    fn paginates_and_evicts_lru_without_loading_full_file() {
        let temp = temp_file("paginate");
        {
            let mut f = File::create(&temp.path).expect("create file");
            for i in 0..2500 {
                writeln!(f, "line-{i:04} payload").expect("write line");
            }
        }

        let mut index = PagedFileIndex::open(temp.path).expect("open index");
        assert_eq!(index.len(), 2500);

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
        let temp = temp_file("page-load");
        {
            let mut f = File::create(&temp.path).expect("create file");
            for i in 0..100 {
                writeln!(f, "row {i}").expect("write line");
            }

            write!(f, "partial").expect("write partial line");
        }

        let mut index = PagedFileIndex::open(temp.path.clone()).expect("open index");
        assert_eq!(index.page_count(), 2);

        let cached = index.cached_range(60..70);
        assert!(cached.lines.iter().all(Option::is_none));
        assert_eq!(cached.missing_pages, vec![0, 1]);

        let mut file = None;
        let load = index
            .page_request([0, 1, 9])
            .read(&mut file)
            .expect("read pages");

        assert!(file.is_some(), "the handle is kept for the next read");
        assert_eq!(index.insert_pages(load), 2);
        let cached = index.cached_range(98..101);
        assert_eq!(cached.missing_pages, Vec::<usize>::new());
        let texts: Vec<Option<String>> = cached
            .lines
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
            .open(&temp.path)
            .and_then(|mut f| f.write_all(b" line\n"))
            .expect("append");

        assert!(index.scan_new_bytes().expect("scan"));
        assert_eq!(index.insert_pages(load), 1);

        let load = index.page_request([0]).read(&mut file).expect("read pages");
        fs::write(&temp.path, "new\n").expect("truncate");
        assert!(index.scan_new_bytes().expect("scan"));
        assert_eq!(index.insert_pages(load), 0);
    }

    #[test]
    fn incremental_append_merges_partial_line_and_handles_truncation() {
        let temp = temp_file("append-truncate");
        fs::write(&temp.path, "first line\npartial").expect("seed file");

        let mut index = PagedFileIndex::open(temp.path.clone()).expect("open index");
        assert_eq!(index.len(), 2);
        assert_eq!(index.read_range(0..2), vec!["first line", "partial"]);

        {
            let mut f = OpenOptions::new()
                .append(true)
                .open(&temp.path)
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

        fs::write(&temp.path, "fresh\n").expect("truncate");
        assert!(index.scan_new_bytes().expect("rescan truncated"));
        assert_eq!(index.len(), 1);
        assert_eq!(index.generation(), 1, "truncation starts a new generation");
        assert_eq!(index.read_range(0..1), vec!["fresh"]);
    }

    #[test]
    fn truncation_to_empty_reports_change_and_clears_cache() {
        let temp = temp_file("empty-truncation");
        fs::write(&temp.path, "old line\n").unwrap();
        let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
        assert_eq!(index.read_range(0..1), vec!["old line"]);
        fs::write(&temp.path, "").unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert!(index.is_empty());
    }

    #[test]
    fn replacement_and_regrowth_rebuild_cached_pages() {
        let temp = temp_file("replacement.path");
        let replacement = temp_file("replacement.path-new");
        fs::write(&temp.path, "old line\nsecond\n").unwrap();
        let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
        assert_eq!(index.read_range(0..2), vec!["old line", "second"]);
        fs::write(&replacement.path, "new line\nthird!\n").unwrap();
        fs::rename(&replacement.path, &temp.path).unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.read_range(0..2), vec!["new line", "third!"]);
        fs::write(&temp.path, "rewritten\nwith more lines\nextra\n").unwrap();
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
    fn an_unreadable_identity_does_not_reset_and_a_later_replacement_is_noticed() {
        fn scan_as(index: &mut PagedFileIndex, identity: Option<FileIdentity>) -> bool {
            let file = File::open(index.path()).unwrap();
            let file_len = file.metadata().unwrap().len();
            let delta = PagedFileIndex::scan_file(
                &index.scan_cursor(),
                file,
                file_len,
                identity,
                &ScanControl::default(),
            )
            .unwrap();
            index.apply_scan(delta)
        }

        let temp = temp_file("unreadable-identity");
        fs::write(&temp.path, "one\n").unwrap();
        let mut index = PagedFileIndex::new(temp.path.clone());

        assert!(scan_as(&mut index, None));
        assert!(
            !scan_as(&mut index, Some((1, 1))),
            "first read of the identity"
        );
        assert!(!scan_as(&mut index, None), "failed read");
        assert!(
            !scan_as(&mut index, Some((1, 1))),
            "same file after a failed read"
        );

        let mut file = OpenOptions::new().append(true).open(&temp.path).unwrap();
        writeln!(file, "two").unwrap();
        assert!(scan_as(&mut index, None), "appends are still read");
        assert_eq!(index.read_range(0..2), vec!["one", "two"]);
        assert_eq!(index.generation(), 0);

        assert!(scan_as(&mut index, Some((1, 2))), "replaced file");
        assert_eq!(index.generation(), 1);
    }

    #[test]
    fn decodes_invalid_utf8_lossily() {
        let temp = temp_file("lossy");
        fs::write(&temp.path, b"ok \xff\xfe bytes\n").expect("write raw bytes");

        let mut index = PagedFileIndex::open(temp.path).expect("open");
        assert_eq!(index.len(), 1);
        let lines = index.read_range(0..1);
        assert!(lines[0].starts_with("ok "));
        assert!(lines[0].ends_with(" bytes"));
    }

    #[test]
    fn logs_with_a_byte_order_mark_are_followed_when_writes_end_anywhere() {
        let text = "INFO café\r\n日本語 🚀\n\n\u{a05}\u{10a}\u{a0a}\nend";
        for encoding in TextEncoding::UNICODE {
            let raw = encoding.encode(&format!("\u{feff}{text}"));
            for step in [1, 3, 5, raw.len()] {
                let temp = temp_file("followed");
                fs::write(&temp.path, "").unwrap();
                let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
                let mut file = OpenOptions::new().append(true).open(&temp.path).unwrap();
                for chunk in raw.chunks(step) {
                    file.write_all(chunk).unwrap();
                    index.scan_new_bytes().unwrap();
                }

                assert_eq!(index.encoding(), encoding);
                assert_eq!(
                    index.read_range(0..index.len()),
                    ["INFO café", "日本語 🚀", "", "\u{a05}\u{10a}\u{a0a}", "end"],
                    "{encoding:?} in writes of {step}"
                );
                assert_eq!(
                    index.line_copy([0..2, 4..5]).read(MAX_COPY_BYTES).unwrap(),
                    ["INFO café\n日本語 🚀", "end"],
                    "{encoding:?} in writes of {step}"
                );
            }
        }
    }

    #[test]
    fn pages_past_the_first_are_decoded_from_their_own_offset() {
        let text: String = (0..200).fold(String::new(), |mut text, line| {
            writeln!(text, "行 {line}").unwrap();
            text
        });

        for encoding in TextEncoding::UNICODE {
            let temp = temp_file("pages");
            fs::write(&temp.path, encoding.encode(&format!("\u{feff}{text}"))).unwrap();
            let mut index = PagedFileIndex::open(temp.path).unwrap();
            assert_eq!(index.len(), 200);
            assert_eq!(
                index.read_range(127..130),
                ["行 127", "行 128", "行 129"],
                "{encoding:?}"
            );
        }
    }

    #[test]
    fn a_log_with_only_a_byte_order_mark_has_no_lines() {
        for encoding in TextEncoding::UNICODE {
            let temp = temp_file("mark");
            fs::write(&temp.path, encoding.byte_order_mark()).unwrap();
            let index = PagedFileIndex::open(temp.path).unwrap();
            assert!(index.is_empty(), "{encoding:?}");
            assert_eq!(index.encoding(), encoding);
        }
    }

    #[test]
    fn a_replaced_or_truncated_log_has_its_encoding_detected_again() {
        let temp = temp_file("redetected");
        fs::write(&temp.path, "plain text\nsecond\n").unwrap();
        let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
        assert_eq!(index.encoding(), TextEncoding::Utf8);

        fs::write(&temp.path, TextEncoding::Utf16Le.encode("\u{feff}wide\n")).unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.encoding(), TextEncoding::Utf16Le);
        assert_eq!(index.generation(), 1);
        assert_eq!(index.read_range(0..1), ["wide"]);

        fs::write(&temp.path, "short\n").unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.encoding(), TextEncoding::Utf8);
        assert_eq!(index.generation(), 2);
        assert_eq!(index.read_range(0..1), ["short"]);
    }

    #[test]
    fn choosing_an_encoding_reads_the_log_again_only_if_it_differs() {
        let temp = temp_file("chosen");
        fs::write(&temp.path, b"\xc3\xa9\nnext\n").unwrap();
        let mut index = PagedFileIndex::open(temp.path).unwrap();
        index.set_encoding(EncodingChoice::Use(TextEncoding::Utf8));
        assert!(!index.scan_new_bytes().unwrap(), "already read as UTF-8");
        assert_eq!(index.generation(), 0);

        let western = TextEncoding::from_name("windows-1252").unwrap();
        index.set_encoding(EncodingChoice::Use(western));
        assert_eq!(index.encoding(), TextEncoding::Utf8, "until the scan");
        assert_eq!(index.read_range(0..2), ["é", "next"]);
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.encoding(), western);
        assert_eq!(index.generation(), 1);
        assert_eq!(index.read_range(0..2), ["Ã©", "next"]);
        assert!(!index.scan_new_bytes().unwrap());

        index.set_encoding(EncodingChoice::Detect);
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.encoding(), TextEncoding::Utf8);
        assert_eq!(index.generation(), 2);
    }

    #[test]
    fn a_chosen_encoding_stays_when_the_log_is_replaced() {
        let utf16 = EncodingChoice::Use(TextEncoding::Utf16Le);
        let temp = temp_file("kept");
        fs::write(&temp.path, TextEncoding::Utf16Le.encode("no mark\n")).unwrap();
        let mut index = PagedFileIndex::new(temp.path.clone()).with_encoding(utf16);
        index.scan_new_bytes().unwrap();
        assert_eq!(index.generation(), 0);
        assert_eq!(index.read_range(0..1), ["no mark"]);

        fs::write(&temp.path, TextEncoding::Utf16Le.encode("new\n")).unwrap();
        assert!(index.scan_new_bytes().unwrap());
        assert_eq!(index.encoding_choice(), utf16);
        assert_eq!(index.read_range(0..1), ["new"]);
    }

    #[test]
    fn long_lines_are_cut_at_the_same_length_in_every_encoding() {
        let long = "é".repeat(MAX_DISPLAY_LINE_BYTES);
        for encoding in TextEncoding::UNICODE {
            let temp = temp_file("long");
            fs::write(
                &temp.path,
                encoding.encode(&format!("\u{feff}{long}\nnext\n")),
            )
            .unwrap();
            let mut index = PagedFileIndex::open(temp.path).unwrap();
            let lines = index.read_range(0..2);
            assert_eq!(lines[0], long[..MAX_DISPLAY_LINE_BYTES], "{encoding:?}");
            assert_eq!(lines[1], "next");
        }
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
        let temp = temp_file("many-appends");
        fs::write(&temp.path, "").unwrap();
        let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
        let mut expected = Vec::new();
        for i in 0..300 {
            let mut f = OpenOptions::new().append(true).open(&temp.path).unwrap();
            write!(f, "line-{i:03}").unwrap();
            index.scan_new_bytes().unwrap();
            writeln!(f, " end").unwrap();
            index.scan_new_bytes().unwrap();
            expected.push(format!("line-{i:03} end"));
        }

        assert_eq!(index.len(), 300);
        let mut fresh = PagedFileIndex::open(temp.path).unwrap();
        assert_eq!(index.page_offsets, fresh.page_offsets);
        assert_eq!(index.read_range(0..300), expected);
        assert_eq!(fresh.read_range(250..252), expected[250..252]);
    }

    #[test]
    fn a_partial_line_on_a_page_boundary_completes_into_that_page() {
        let temp = temp_file("boundary");
        let mut full = String::new();
        for i in 0..LINES_PER_PAGE {
            writeln!(full, "line {i}").unwrap();
        }

        fs::write(&temp.path, format!("{full}tail")).unwrap();
        let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
        assert_eq!(index.len(), LINES_PER_PAGE + 1);
        assert_eq!(
            index.read_range(LINES_PER_PAGE..LINES_PER_PAGE + 1),
            ["tail"]
        );

        let mut file = OpenOptions::new().append(true).open(&temp.path).unwrap();
        writeln!(file, " end").unwrap();
        index.scan_new_bytes().unwrap();
        assert_eq!(index.len(), LINES_PER_PAGE + 1);
        assert_eq!(
            index.read_range(LINES_PER_PAGE - 1..LINES_PER_PAGE + 1),
            ["line 63", "tail end"]
        );
        assert_eq!(
            index.page_offsets,
            PagedFileIndex::open(temp.path).unwrap().page_offsets
        );
    }

    #[test]
    fn crlf_line_endings_are_not_shown() {
        let temp = temp_file("crlf");
        fs::write(&temp.path, "one\r\ntwo\r\n\r\nthree").unwrap();
        let mut index = PagedFileIndex::open(temp.path).unwrap();
        assert_eq!(index.read_range(0..4), ["one", "two", "", "three"]);
    }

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
            let temp = temp_file(&format!("random-{round}"));
            fs::write(&temp.path, "").unwrap();
            let mut index = PagedFileIndex::open(temp.path.clone()).unwrap();
            let mut file = OpenOptions::new().append(true).open(&temp.path).unwrap();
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

            let mut fresh = PagedFileIndex::open(temp.path).unwrap();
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
