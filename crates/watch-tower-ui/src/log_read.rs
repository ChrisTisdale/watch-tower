/*
 * watch-tower
 * Copyright (C) 2027 Chris Tisdale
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

//! Running file work for the UI on threads of its own.
//!
//! GPUI's background executor is one pool for the whole app, and its timers
//! need it too. Work that can hang on a network share must stay off it, or a
//! few blocked calls would stop every tab.

use async_channel::Receiver;
use gpui_kit::{App, BackgroundExecutor, FutureExt as _, Task};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;
use watch_tower_config::MatchOptions;
use watch_tower_search::{SearchError, SearchProgress, SearchStart, search_file_from};
use watch_tower_tail::log_reads::{ReadProgress, StallWatch};
use watch_tower_tail::{
    EncodingChoice, LineCopyError, LogReads, LogSource, ReadControl, ReadGuard, ReadKind, ReadSlot, STALLED_AFTER,
};

/// How often a read is looked at while it runs.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// The read made no progress for [`STALLED_AFTER`] and was given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stalled;

impl From<Stalled> for LineCopyError {
    fn from(_: Stalled) -> Self {
        Self::Io {
            source: std::io::ErrorKind::TimedOut.into(),
        }
    }
}

/// Runs `job`, which reads the log at `path`, on a thread of its own, or on
/// the background executor if the system can't start one.
#[cfg(not(test))]
pub fn start<T: Send + 'static>(
    path: &Path,
    control: &Arc<ReadControl>,
    executor: &BackgroundExecutor,
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    watch_tower_tail::log_reads::start("read-log", control, job).unwrap_or_else(|job| {
        debug!(path = %path.display(), "Reading on the background executor");
        let (sender, receiver) = async_channel::bounded(1);
        executor
            .spawn(async move { sender.try_send(job()).ok() })
            .detach();

        receiver
    })
}

/// Runs `job` on GPUI's test executor, so tests are deterministic, or keeps it
/// until it is released if [`held`] holds the reads of `path`.
#[cfg(test)]
pub fn start<T: Send + 'static>(
    path: &Path,
    _control: &Arc<ReadControl>,
    executor: &BackgroundExecutor,
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = async_channel::bounded(1);
    let run = Box::new(move || {
        sender.try_send(job()).ok();
    });

    if let Some(run) = held::hold(path, run) {
        executor.spawn(async move { run() }).detach();
    }

    receiver
}

/// Runs `job` on a thread of its own, without a limit on how long it takes.
/// Dropping the task cancels it. The result is `None` only if it panicked.
pub fn on_own_thread<T: Send + 'static>(
    path: &Path,
    cx: &App,
    job: impl FnOnce() -> T + Send + 'static,
) -> Task<Option<T>> {
    let executor = cx.background_executor();
    let guard = ReadGuard::default();
    let result = start(path, guard.control(), executor, job);
    executor.spawn(async move {
        let _guard = guard;
        result.recv().await.ok()
    })
}

/// Waits for a slot of `log`, unless every one is taken by a stuck read.
async fn wait_for_slot(log: &LogReads, kind: ReadKind, executor: &BackgroundExecutor) -> Result<ReadSlot, Stalled> {
    loop {
        if let Ok(slot) = log.slot(kind).with_timeout(STALLED_AFTER, executor).await {
            return Ok(slot);
        }

        // A search of a large log may just take this long; a check never does.
        if kind == ReadKind::Check || log.has_cancelled(kind) {
            debug!(?kind, "No read of the log has returned");
            return Err(Stalled);
        }
    }
}

/// Runs `job`, which reads the logs at `paths`, on a thread of its own once
/// each has a slot for it, and gives it up when it has stopped reading.
/// Dropping the future does too. Calls `on_progress` about every second in
/// which it has read more.
pub async fn read_in_slot<T: Send + 'static>(
    paths: &[PathBuf],
    kind: ReadKind,
    executor: &BackgroundExecutor,
    mut on_progress: impl FnMut(),
    job: impl FnOnce(&ReadControl) -> T + Send + 'static,
) -> Result<T, Stalled> {
    let guard = ReadGuard::default();
    let mut slots = Vec::with_capacity(paths.len());
    for path in paths {
        let mut slot = wait_for_slot(&LogReads::of(path), kind, executor).await?;
        slot.hold_for(guard.control());
        slots.push(slot);
    }

    let path = paths
        .first()
        .map_or_else(|| Path::new(""), PathBuf::as_path);
    let control = Arc::clone(guard.control());
    let result = start(path, guard.control(), executor, move || {
        let _slots = slots;
        job(&control)
    });

    let mut watch = StallWatch::new(executor.now());
    loop {
        match result.recv().with_timeout(CHECK_INTERVAL, executor).await {
            Ok(Ok(result)) => return Ok(result),
            // The job panicked: nothing will come, which ends as a stall.
            Ok(Err(_)) => executor.timer(CHECK_INTERVAL).await,
            Err(_) => {}
        }

        match watch.check(guard.control(), executor.now()) {
            ReadProgress::Advanced => on_progress(),
            ReadProgress::Waiting => {}
            ReadProgress::Stalled(elapsed) => {
                debug!(path = %path.display(), ?elapsed, "A read has stopped; giving it up");
                return Err(Stalled);
            }
        }
    }
}

/// Whether `path` is a file that exists.
pub async fn is_file(path: &Path, executor: &BackgroundExecutor) -> Result<bool, Stalled> {
    let file = path.to_path_buf();
    read_in_slot(
        &[path.to_path_buf()],
        ReadKind::Check,
        executor,
        || {},
        move |_| file.is_file(),
    )
    .await
}

/// A search of one log.
#[derive(Clone)]
pub struct LogSearch {
    pub source: LogSource,
    pub encoding: EncodingChoice,
    pub query: String,
    pub options: MatchOptions,
    pub start: SearchStart,
    pub limit: usize,
}

impl LogSearch {
    /// Searches the log once it has a slot for that, and again if the search
    /// gets stuck. Tells `on_response` whenever the log has stopped responding
    /// (`false`) or responds (`true`).
    pub async fn run(
        self,
        executor: BackgroundExecutor,
        mut on_response: impl FnMut(bool),
    ) -> Result<SearchProgress, SearchError> {
        let path = [self.source.path().to_path_buf()];
        loop {
            let search = self.clone();
            let found = read_in_slot(
                &path,
                ReadKind::Search,
                &executor,
                || on_response(true),
                move |control| {
                    search_file_from(
                        &search.source,
                        search.encoding,
                        &search.query,
                        &search.options,
                        &search.start,
                        search.limit,
                        control,
                    )
                },
            )
            .await;

            match found {
                Ok(outcome) => return outcome,
                Err(Stalled) => on_response(false),
            }
        }
    }
}

/// Lets a test stand in for a network share that stops responding.
#[cfg(test)]
pub mod held {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    type Job = Box<dyn FnOnce() + Send>;

    thread_local! {
        static HELD: RefCell<Vec<(PathBuf, Vec<Job>)>> = const { RefCell::new(Vec::new()) };
    }

    /// Keeps the reads of `path` that start from now on, as if they were stuck.
    pub fn stop_responding(path: &Path) {
        HELD.with_borrow_mut(|held| held.push((path.to_path_buf(), Vec::new())));
    }

    /// How many reads of `path` are stuck.
    pub fn stuck(path: &Path) -> usize {
        HELD.with_borrow(|held| {
            held.iter()
                .filter(|(stuck, _)| stuck == path)
                .map(|(_, jobs)| jobs.len())
                .sum()
        })
    }

    /// Lets the stuck reads of `path` go on, and later ones run.
    pub fn respond(path: &Path) {
        let held = HELD.with_borrow_mut(|held| {
            held.extract_if(.., |(stuck, _)| stuck == path)
                .collect::<Vec<_>>()
        });

        for job in held.into_iter().flat_map(|(_, jobs)| jobs) {
            job();
        }
    }

    pub(super) fn hold(path: &Path, job: Job) -> Option<Job> {
        HELD.with_borrow_mut(|held| {
            if let Some((_, jobs)) = held.iter_mut().find(|(stuck, _)| stuck == path) {
                jobs.push(job);
                None
            } else {
                Some(job)
            }
        })
    }
}
