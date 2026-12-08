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

//! The GPUI model of an open file, which follows the file as it grows. It runs
//! the scans and page reads that [`TailState`] asks for on the background executor.

use gpui_kit::{Context, Task};
use notify::RecommendedWatcher;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tracing::{debug, info, trace};
use watch_tower_tail::tail_state::{PageJob, TailState};
use watch_tower_tail::watcher::start_watcher;
use watch_tower_tail::{DisplayLine, LineCopy, ReadProblem};

/// How often change events are checked for, coalescing bursts of writes into one scan.
const POLL_COALESCE_INTERVAL: Duration = Duration::from_millis(100);

/// Every this many coalescing ticks (about a second), the file's size and
/// modification time are checked even without a change event, and a missing
/// watcher is created again. Change events don't arrive on network and FUSE
/// file systems, and the watcher can fail, for example at the inotify limit.
const METADATA_CHECK_TICKS: u32 = 10;

/// GPUI model of a tailed file: runs the scans and page reads its
/// [`TailState`] asks for on the background executor, and watches the file.
#[derive(Debug)]
pub struct FileBufferModel {
    state: TailState,
    watcher: Option<RecommendedWatcher>,
    /// Set by the watcher when the file may have changed.
    dirty: Arc<AtomicBool>,
    _poll_task: Option<Task<()>>,
}

impl FileBufferModel {
    /// Opens `path` and starts indexing it in the background. The model is
    /// empty until the first scan finishes; scan errors are kept in
    /// [`Self::last_error`].
    pub fn open(path: PathBuf, cx: &mut Context<Self>) -> Self {
        info!(path = %path.display(), "Opening file buffer model and starting live tail watcher");
        let dirty = Arc::new(AtomicBool::new(false));
        let watcher = start_watcher(&path, &dirty, false);
        let poll_task = Some(Self::start_coalesce_loop(
            Arc::clone(&dirty),
            path.clone(),
            cx,
        ));
        let mut model = Self {
            state: TailState::new(path),
            watcher,
            dirty,
            _poll_task: poll_task,
        };
        model.refresh_from_disk(cx);
        model
    }

    /// The file's size at the last scan, if it could be read.
    #[must_use]
    pub const fn file_len(&self) -> Option<u64> {
        self.state.file_len()
    }

    /// The file's modification time at the last scan, if it could be read.
    #[must_use]
    pub const fn modified(&self) -> Option<SystemTime> {
        self.state.modified()
    }

    /// What kind of problem the last read error was, for a friendlier message.
    #[must_use]
    pub const fn last_problem(&self) -> Option<ReadProblem> {
        self.state.last_problem()
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.state.path()
    }

    /// The number of lines.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.state.len()
    }

    /// True until the first scan of the file has finished.
    #[must_use]
    pub const fn is_indexing(&self) -> bool {
        self.state.is_indexing()
    }

    /// Whether the file has no lines.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    /// Identifies the current contents of the file. It changes when the file
    /// is truncated or replaced, so content seen before is no longer valid;
    /// appends alone do not change it.
    #[must_use]
    pub const fn content_generation(&self) -> u64 {
        self.state.content_generation()
    }

    /// Whether new lines are followed as they are written.
    #[must_use]
    pub const fn is_tailing(&self) -> bool {
        self.state.is_tailing()
    }

    /// Why the last read failed, if it did.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.state.last_error()
    }

    /// Starts or stops following new lines; starting reads what was written meanwhile.
    pub fn set_tailing(&mut self, tailing: bool, cx: &mut Context<Self>) {
        debug!(path = %self.path().display(), is_tailing = tailing, "Setting tailing state");
        self.state.set_tailing(tailing);
        if tailing {
            self.refresh_from_disk(cx);
        } else {
            cx.notify();
        }
    }

    /// The display lines of `range` that are cached, `None` for the rest.
    /// Missing pages, and a page on each side, are read on the background
    /// executor; the model notifies when they arrive, so the caller draws
    /// again. Nothing is read on the calling thread.
    pub fn display_lines(&mut self, range: Range<usize>, cx: &Context<Self>) -> Vec<Option<DisplayLine>> {
        let (lines, job) = self.state.display_lines(range);
        if let Some(job) = job {
            Self::load_pages(job, cx);
        }
        lines
    }

    fn load_pages(job: PageJob, cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { job.read() })
                .await;
            let updated = this.update(cx, |model, cx| {
                if model.state.finish_page_load(read) {
                    cx.notify();
                }
            });
            if updated.is_err() {
                trace!("File closed before its pages were read; dropping them");
            }
        })
        .detach();
    }

    /// Plans reading the whole text of `ranges` for the clipboard; see
    /// [`watch_tower_tail::PagedFileIndex::line_copy`].
    #[must_use]
    pub fn line_copy(&self, ranges: impl IntoIterator<Item = Range<usize>>) -> LineCopy {
        self.state.line_copy(ranges)
    }

    /// Indexes bytes appended since the last scan on the background executor,
    /// so large files and slow disks never block the UI.
    pub fn refresh_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.state.begin_scan() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            let updated = this.update(cx, |model, cx| {
                let finish = model.state.finish_scan(result);
                if finish.changed {
                    cx.notify();
                }
                if finish.rescan {
                    model.refresh_from_disk(cx);
                }
            });
            if updated.is_err() {
                trace!("File closed before its scan finished; dropping the result");
            }
        })
        .detach();
    }

    /// Rescans when the watcher reported a change and, every
    /// [`METADATA_CHECK_TICKS`], when the file's size or modification time
    /// changed without an event. A missing watcher is created again then too.
    fn start_coalesce_loop(dirty: Arc<AtomicBool>, path: PathBuf, cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut tick = 0_u32;
            loop {
                cx.background_executor().timer(POLL_COALESCE_INTERVAL).await;
                tick = (tick + 1) % METADATA_CHECK_TICKS;
                let event = dirty.swap(false, Ordering::AcqRel);
                let metadata = if tick == 0 {
                    let path = path.clone();
                    Some(
                        cx.background_executor()
                            .spawn(async move { std::fs::metadata(path).ok() })
                            .await,
                    )
                } else {
                    None
                };
                if !event && metadata.is_none() {
                    continue;
                }
                let ok = this
                    .update(cx, |model, cx| {
                        if metadata.is_some() {
                            model.ensure_watcher();
                        }
                        let changed = metadata
                            .as_ref()
                            .is_some_and(|metadata| model.state.metadata_changed(metadata.as_ref()));
                        if (event || changed) && model.state.is_tailing() {
                            trace!(event, changed, "Rescanning file after a change");
                            model.refresh_from_disk(cx);
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
    }

    /// Creates the watcher again if it couldn't be created before.
    fn ensure_watcher(&mut self) {
        if self.watcher.is_none() {
            self.watcher = start_watcher(self.state.path(), &self.dirty, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::io::Write as _;

    fn append(path: &Path, text: &str) {
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[gpui_kit::test]
    fn appends_are_indexed_while_tailing_and_not_while_paused(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").unwrap();
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |model, _| (model.len(), model.is_indexing())),
            (1, false)
        );

        // The periodic size check finds the append even without a change event.
        append(&path, "two\n");
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * METADATA_CHECK_TICKS);
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 2);

        model.update(cx, |model, cx| model.set_tailing(false, cx));
        append(&path, "three\n");
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * METADATA_CHECK_TICKS * 2);
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 2, "paused");

        model.update(cx, |model, cx| model.set_tailing(true, cx));
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 3, "resumed");
    }

    #[gpui_kit::test]
    fn a_missing_file_reports_an_error_until_it_appears(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("later.log");
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |model, _| model.last_problem()),
            Some(ReadProblem::NotFound)
        );

        std::fs::write(&path, "here\n").unwrap();
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * METADATA_CHECK_TICKS);
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert_eq!(model.last_error(), None);
            assert_eq!(model.len(), 1);
        });
    }
}
