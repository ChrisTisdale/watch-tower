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

use gpui_kit::Task;
use gpui_kit::prelude::*;
use notify::RecommendedWatcher;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tracing::{debug, trace};
use watch_tower_tail::tail_state::{PageJob, TailState};
use watch_tower_tail::watcher::start_watcher;
use watch_tower_tail::{DisplayLine, EncodingChoice, LineCopy, LogSource, ReadProblem, TextEncoding};

const POLL_COALESCE_INTERVAL: Duration = Duration::from_millis(100);
/// Network shares send few change events or none, so the file is also scanned on this beat.
const RECHECK_TICKS: u32 = 10;

#[derive(Debug)]
pub struct FileBufferModel {
    state: TailState,
    watcher: Option<RecommendedWatcher>,
    watcher_starting: bool,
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
        let display = self.state.display_lines(range);
        if let Some(job) = display.job {
            Self::load_pages(job, cx);
        }

        display.lines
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

    fn check_watcher(&mut self, cx: &Context<Self>) {
        if self.watcher_starting {
            return;
        }

        if self.watcher_failed.swap(false, Ordering::AcqRel)
            && let Some(watcher) = self.watcher.take()
        {
            debug!(path = %self.path().display(), "Replacing a failed filesystem watcher");
            // Stopping a watch on Windows can block on a network share.
            cx.background_executor()
                .spawn(async move { drop(watcher) })
                .detach();
        }

        if self.watcher.is_none() {
            self.start_watcher(true, cx);
        }
    }

    fn start_watcher(&mut self, retry: bool, cx: &Context<Self>) {
        if self.watcher_starting {
            return;
        }

        self.watcher_starting = true;
        let path = self.state.path().to_path_buf();
        let dirty = Arc::clone(&self.dirty);
        let failed = Arc::clone(&self.watcher_failed);
        cx.spawn(async move |this, cx| {
            let watcher = cx
                .background_executor()
                .spawn(async move { start_watcher(&path, &dirty, &failed, retry) })
                .await;

            let updated = this.update(cx, |model, _| {
                model.watcher_starting = false;
                model.watcher = watcher;
            });

            if updated.is_err() {
                trace!("File closed before its watcher started; dropping it");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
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
}
