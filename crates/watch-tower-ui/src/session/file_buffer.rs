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

use crate::log_read;
use gpui_kit::Task;
use gpui_kit::prelude::*;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tracing::{debug, trace};
use watch_tower_tail::tail_state::{PageJob, TailState};
use watch_tower_tail::watcher::LogWatcher;
use watch_tower_tail::{
    DisplayLine, EncodingChoice, LineCopy, LogReads, LogSource, ReadKind, ReadProblem, TextEncoding,
};

const POLL_COALESCE_INTERVAL: Duration = Duration::from_millis(100);
/// Network shares send few change events or none, so the file is also scanned on this beat.
const RECHECK_TICKS: u32 = 10;

#[derive(Debug)]
pub struct FileBufferModel {
    state: TailState,
    watcher: Option<LogWatcher>,
    watcher_starting: bool,
    watcher_task: Option<Task<()>>,
    watcher_failed: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    _poll_task: Option<Task<()>>,
}

impl FileBufferModel {
    #[cfg(test)]
    pub fn open(path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::open_in(path, EncodingChoice::Detect, cx)
    }

    pub fn open_in(path: PathBuf, encoding: EncodingChoice, cx: &mut Context<Self>) -> Self {
        debug!(path = %path.display(), "Opening the file and watching it for changes");
        let dirty = Arc::new(AtomicBool::new(false));
        let poll_task = Some(Self::start_coalesce_loop(Arc::clone(&dirty), cx));
        let mut model = Self {
            state: TailState::new(path).with_encoding(encoding),
            watcher: None,
            watcher_starting: false,
            watcher_task: None,
            watcher_failed: Arc::new(AtomicBool::new(false)),
            dirty,
            _poll_task: poll_task,
        };

        model.start_watcher(false, cx);
        model.refresh_from_disk(cx);
        model
    }

    #[must_use]
    pub const fn file_len(&self) -> Option<u64> {
        self.state.file_len()
    }

    #[must_use]
    pub const fn modified(&self) -> Option<SystemTime> {
        self.state.modified()
    }

    #[must_use]
    pub const fn last_problem(&self) -> Option<ReadProblem> {
        self.state.last_problem()
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        self.state.path()
    }

    #[must_use]
    pub const fn source(&self) -> &LogSource {
        self.state.source()
    }

    /// The slots for reading the log.
    #[must_use]
    pub const fn reads(&self) -> &LogReads {
        self.state.reads()
    }

    /// Whether reads of the log are stuck, as when its network share is gone.
    #[must_use]
    pub const fn is_unresponsive(&self) -> bool {
        self.state.is_unresponsive()
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.state.len()
    }

    #[must_use]
    pub const fn is_indexing(&self) -> bool {
        self.state.is_indexing()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    #[must_use]
    pub const fn content_generation(&self) -> u64 {
        self.state.content_generation()
    }

    #[must_use]
    pub const fn is_tailing(&self) -> bool {
        self.state.is_tailing()
    }

    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.state.last_error()
    }

    #[must_use]
    pub const fn encoding(&self) -> TextEncoding {
        self.state.encoding()
    }

    #[must_use]
    pub const fn encoding_choice(&self) -> EncodingChoice {
        self.state.encoding_choice()
    }

    /// The choice the lines shown were read with, for a search to use the same.
    #[must_use]
    pub const fn scanned_encoding_choice(&self) -> EncodingChoice {
        self.state.scanned_encoding_choice()
    }

    pub fn set_encoding(&mut self, encoding: EncodingChoice, cx: &mut Context<Self>) {
        if self.state.set_encoding(encoding) {
            self.refresh_from_disk(cx);
            cx.notify();
        }
    }

    pub fn set_tailing(&mut self, tailing: bool, cx: &mut Context<Self>) {
        debug!(path = %self.path().display(), is_tailing = tailing, "Setting tailing state");
        self.state.set_tailing(tailing);
        if tailing {
            self.refresh_from_disk(cx);
        } else {
            cx.notify();
        }
    }

    pub fn display_lines(&mut self, range: Range<usize>, cx: &Context<Self>) -> Vec<Option<DisplayLine>> {
        let display = self
            .state
            .display_lines(range, cx.background_executor().now());
        if let Some(job) = display.job {
            self.load_pages(job, cx);
        }

        display.lines
    }

    fn load_pages(&self, job: PageJob, cx: &Context<Self>) {
        let control = Arc::clone(job.control());
        let executor = cx.background_executor();
        let read = log_read::start(self.path(), &control, executor, move || job.read());
        cx.spawn(async move |this, cx| {
            let Ok(read) = read.recv().await else {
                return;
            };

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

    #[must_use]
    pub fn line_copy(&self, ranges: impl IntoIterator<Item = Range<usize>>) -> LineCopy {
        self.state.line_copy(ranges)
    }

    /// Indexes bytes appended since the last scan on a thread of its own,
    /// so large files and slow disks never block the UI.
    pub fn refresh_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.state.begin_scan(cx.background_executor().now()) else {
            return;
        };

        let control = Arc::clone(job.control());
        let executor = cx.background_executor();
        let result = log_read::start(self.path(), &control, executor, move || job.run());
        cx.spawn(async move |this, cx| {
            let Ok(result) = result.recv().await else {
                return;
            };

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

    fn start_coalesce_loop(dirty: Arc<AtomicBool>, cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut tick = 0_u32;
            loop {
                cx.background_executor().timer(POLL_COALESCE_INTERVAL).await;
                tick = (tick + 1) % RECHECK_TICKS;
                let event = dirty.swap(false, Ordering::AcqRel);
                let recheck = tick == 0;
                if !event && !recheck {
                    continue;
                }

                // Never wait on the disk here: a dead network share can block a read for minutes.
                let ok = this
                    .update(cx, |model, cx| {
                        if recheck {
                            model.check_watcher(cx);
                            model.check_reads(cx);
                        }

                        // Scan rather than compare size and time, which a network client may serve from its cache.
                        if model.state.is_tailing() {
                            trace!(event, "Rescanning file");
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

    /// Notices reads that have stopped and starts what had to wait for them,
    /// also for a log that isn't followed.
    fn check_reads(&mut self, cx: &mut Context<Self>) {
        let check = self.state.check_reads(cx.background_executor().now());
        if check.changed {
            cx.notify();
        }

        if check.rescan {
            self.refresh_from_disk(cx);
        }
    }

    fn check_watcher(&mut self, cx: &Context<Self>) {
        if self.watcher_starting {
            return;
        }

        let failed = self.watcher_failed.swap(false, Ordering::AcqRel);
        if failed || self.watcher.is_none() {
            self.start_watcher(true, cx);
        }
    }

    /// Replaces the watcher if there is one.
    fn start_watcher(&mut self, retry: bool, cx: &Context<Self>) {
        let old = self.watcher.take();
        let slot = if old.is_some() {
            debug!(path = %self.path().display(), "Replacing a failed filesystem watcher");
            None
        } else {
            // Without a slot the file is still scanned on every recheck.
            let Some(slot) = self.reads().try_slot(ReadKind::Watch) else {
                return;
            };

            Some(slot)
        };

        self.watcher_starting = true;
        let path = self.path().to_path_buf();
        let dirty = Arc::clone(&self.dirty);
        let failed = Arc::clone(&self.watcher_failed);
        let starting = log_read::on_own_thread(&path.clone(), cx, move || {
            let slot = old.and_then(LogWatcher::stop).or(slot)?;
            LogWatcher::start(&path, &dirty, &failed, retry, slot)
        });

        self.watcher_task = Some(cx.spawn(async move |this, cx| {
            let watcher = starting.await.flatten();
            let updated = this.update(cx, |model, _| {
                model.watcher_starting = false;
                model.watcher = watcher;
            });

            if updated.is_err() {
                trace!("File closed before its watcher started; dropping it");
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_read::held;
    use crate::test_support::{outlast_stall, settle};
    use gpui_kit::TestAppContext;
    use std::io::Write as _;
    use watch_tower_tail::log_reads::READS_PER_KIND;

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

        append(&path, "two\n");
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 2);

        model.update(cx, |model, cx| model.set_tailing(false, cx));
        append(&path, "three\n");
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS * 2);

        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 2, "paused");

        model.update(cx, |model, cx| model.set_tailing(true, cx));
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |model, _| model.len()), 3, "resumed");
    }

    #[gpui_kit::test]
    fn choosing_an_encoding_reads_the_file_again_even_while_paused(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, b"\xe9t\xe9\n").unwrap();
        let model = cx.new(|cx| FileBufferModel::open(path, cx));
        cx.run_until_parked();
        let western = TextEncoding::from_name("windows-1252").expect("known");
        model.update(cx, |model, cx| {
            model.set_tailing(false, cx);
            model.set_encoding(EncodingChoice::Use(western), cx);
            assert!(model.is_indexing());
            assert_eq!(model.len(), 1, "the lines stay meanwhile");
        });

        cx.run_until_parked();
        model.update(cx, |model, cx| {
            assert!(!model.is_indexing());
            assert_eq!(model.encoding(), western);
            model.display_lines(0..1, cx);
        });

        cx.run_until_parked();
        let lines = model.update(cx, |model, cx| model.display_lines(0..1, cx));
        assert_eq!(
            lines[0].as_ref().map(|line| line.text.as_str()),
            Some("été")
        );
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
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert_eq!(model.last_error(), None);
            assert_eq!(model.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_deleted_file_is_followed_again_once_it_is_created_again(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.display_lines(0..3, cx);
        });

        cx.run_until_parked();

        std::fs::remove_file(&path).unwrap();
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |model, _| model.last_problem()),
            Some(ReadProblem::NotFound)
        );

        std::fs::write(&path, "alpha\nbeta\n").unwrap();
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        append(&path, "gamma\n");
        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.display_lines(0..3, cx);
        });

        cx.run_until_parked();
        let lines = model.update(cx, |model, cx| model.display_lines(0..3, cx));
        let text: Vec<_> = lines
            .into_iter()
            .map(|line| line.map(|line| line.text))
            .collect();

        assert_eq!(
            text,
            ["alpha", "beta", "gamma"].map(|text| Some(text.to_string()))
        );
        assert_eq!(
            model.read_with(cx, |model, _| model.last_error().map(str::to_string)),
            None
        );
    }

    #[gpui_kit::test]
    fn a_failed_watcher_is_replaced(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").unwrap();
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        cx.run_until_parked();
        assert!(model.read_with(cx, |model, _| model.watcher.is_some()));

        model.update(cx, |model, _| {
            model.watcher_failed.store(true, Ordering::Release);
        });

        cx.executor()
            .advance_clock(POLL_COALESCE_INTERVAL * RECHECK_TICKS);

        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert!(model.watcher.is_some(), "a new watcher started");
            assert!(!model.watcher_failed.load(Ordering::Acquire));
        });
    }

    #[gpui_kit::test]
    fn a_log_that_stops_responding_says_so_until_it_is_read_again(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").unwrap();
        held::stop_responding(&path);
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        model.update(cx, |model, cx| model.set_tailing(false, cx));
        settle(cx);
        let unresponsive = |cx: &TestAppContext| model.read_with(cx, |model, _| model.is_unresponsive());
        assert!(!unresponsive(cx));

        outlast_stall(cx);
        assert!(unresponsive(cx), "also while it isn't followed");
        for _ in 0..3 {
            outlast_stall(cx);
            assert!(unresponsive(cx), "no retry has read anything");
        }

        // The watcher and the scans.
        assert_eq!(held::stuck(&path), 1 + READS_PER_KIND);
        held::respond(&path);
        settle(cx);
        settle(cx);
        assert!(!unresponsive(cx));
        model.read_with(cx, |model, _| {
            assert_eq!(model.len(), 1);
            assert!(model.watcher.is_some());
        });
    }

    #[gpui_kit::test]
    fn lines_refused_while_reads_are_stuck_are_read_later(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").unwrap();
        let model = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        settle(cx);
        model.update(cx, |model, cx| model.set_tailing(false, cx));
        settle(cx);

        // As the log view does: drawing asks for the missing lines.
        let shown = Arc::new(std::sync::Mutex::new(Vec::new()));
        let drawn = Arc::clone(&shown);
        let draw = move |model: &mut FileBufferModel, cx: &mut Context<FileBufferModel>| {
            *drawn.lock().unwrap() = model.display_lines(0..1, cx);
        };

        held::stop_responding(&path);
        model.update(cx, &draw);
        let _view = cx.update(|cx| cx.observe(&model, move |model, cx| model.update(cx, &draw)));
        for _ in 0..4 {
            outlast_stall(cx);
        }

        assert_eq!(held::stuck(&path), READS_PER_KIND);
        assert!(model.read_with(cx, |model, _| model.is_unresponsive()));
        assert_eq!(*shown.lock().unwrap(), [None]);

        held::respond(&path);
        settle(cx);
        settle(cx);
        assert!(!model.read_with(cx, |model, _| model.is_unresponsive()));
        let text = shown.lock().unwrap()[0]
            .as_ref()
            .map(|line| line.text.clone());

        assert_eq!(text.as_deref(), Some("one"));
    }

    #[gpui_kit::test]
    fn opening_a_dead_log_again_and_again_adds_no_more_reads(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        held::stop_responding(&path);
        for _ in 0..4 {
            let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
            settle(cx);
            drop(buffer);
            cx.update(|_| {});
            settle(cx);
        }

        // Scans and watchers.
        assert_eq!(held::stuck(&path), 2 * READS_PER_KIND);
    }
}
