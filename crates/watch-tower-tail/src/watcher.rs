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

//! Watches a file for changes with `notify`.

use crate::error_field;
use crate::log_reads::{self, ReadSlot};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{debug, warn};

/// Watches `path` for changes, marking it `dirty` when it may have changed.
///
/// The directory of `path` is watched and, when `path` is a symbolic link,
/// the directory of the file it points to, because change events name the
/// file that was written. Any event for either name, and any watcher
/// error, marks the file `dirty`. A watcher error also sets `failed`, because
/// on Windows it ends the watch for good and the caller must start a new one.
/// A `retry` logs failures only at the debug level, because it repeats about
/// every second.
pub fn start_watcher(
    path: &Path,
    dirty: &Arc<AtomicBool>,
    failed: &Arc<AtomicBool>,
    retry: bool,
) -> Option<RecommendedWatcher> {
    let mut targets = vec![path.to_path_buf()];
    if let Ok(resolved) = std::fs::canonicalize(path)
        && resolved != path
    {
        targets.push(resolved);
    }

    let mut watch_dirs: Vec<PathBuf> = targets
        .iter()
        .filter_map(|target| watch_dir(target))
        .collect();

    watch_dirs.dedup();
    if watch_dirs.is_empty() {
        return None;
    }

    let target_names: Vec<std::ffi::OsString> = targets
        .iter()
        .filter_map(|target| target.file_name().map(std::ffi::OsStr::to_os_string))
        .collect();

    let dirty_flag = Arc::clone(dirty);
    let failed_flag = Arc::clone(failed);

    let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let event = match res {
            Ok(event) => event,
            Err(err) => {
                // Events may have been lost, for example on overflow: rescan.
                warn!(
                    error = error_field(&err),
                    "Filesystem watcher error; rescanning the file and restarting the watcher"
                );

                failed_flag.store(true, Ordering::Release);
                dirty_flag.store(true, Ordering::Release);
                return;
            }
        };

        let relevant_kind = event.need_rescan()
            || matches!(
                event.kind,
                EventKind::Any | EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            );

        if !relevant_kind {
            return;
        }

        let matches_file = target_names.is_empty()
            || event.paths.is_empty()
            || event.paths.iter().any(|p| {
                p.file_name()
                    .is_some_and(|name| target_names.iter().any(|target| target == name))
            });

        if matches_file {
            dirty_flag.store(true, Ordering::Release);
        }
    });

    let mut watcher = match watcher_res {
        Ok(w) => w,
        Err(err) => {
            if retry {
                debug!(path = %path.display(), error = error_field(&err), "Still unable to start the filesystem watcher");
            } else {
                warn!(path = %path.display(), error = error_field(&err), "Couldn't start the filesystem watcher; will retry");
            }

            return None;
        }
    };

    for dir in &watch_dirs {
        if let Err(err) = watcher.watch(dir, RecursiveMode::NonRecursive) {
            if is_not_found(&err) {
                if !retry {
                    debug!(path = %dir.display(), "Folder doesn't exist yet; will retry");
                }
            } else if retry {
                debug!(path = %dir.display(), error = error_field(&err), "Still unable to watch the folder");
            } else {
                warn!(path = %dir.display(), error = error_field(&err), "Couldn't watch the folder; will retry");
            }

            return None;
        }
    }

    debug!(path = %path.display(), watch_dirs = ?watch_dirs, "Watching the file for changes");
    Some(watcher)
}

/// A log being watched for changes.
///
/// It holds the log's slot as long as the watch exists, also while it starts
/// and stops. Both can block on a network share, so dropping it stops the
/// watch on a thread of its own.
#[derive(Debug)]
pub struct LogWatcher {
    running: Option<(RecommendedWatcher, ReadSlot)>,
}

impl LogWatcher {
    /// Starts watching as [`start_watcher`] does, which can block.
    pub fn start(
        path: &Path,
        dirty: &Arc<AtomicBool>,
        failed: &Arc<AtomicBool>,
        retry: bool,
        slot: ReadSlot,
    ) -> Option<Self> {
        start_watcher(path, dirty, failed, retry).map(|watcher| Self {
            running: Some((watcher, slot)),
        })
    }

    /// Stops watching on this thread, which can block, and returns the slot.
    #[must_use]
    pub fn stop(mut self) -> Option<ReadSlot> {
        let (watcher, slot) = self.running.take()?;
        drop(watcher);
        Some(slot)
    }
}

impl Drop for LogWatcher {
    fn drop(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };

        if let Err(stop) = log_reads::start("stop-watch", &Arc::default(), move || drop(running)) {
            // Stopping here could block the UI for good; a watch left over does no harm.
            std::mem::forget(stop);
        }
    }
}

fn is_not_found(err: &notify::Error) -> bool {
    match &err.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(io) => io.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

fn watch_dir(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    Some(if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    })
}

#[cfg(test)]
mod tests {
    use super::watch_dir;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_file_is_watched_through_its_directory() {
        assert_eq!(
            watch_dir(Path::new("/var/log/app.log")),
            Some(PathBuf::from("/var/log"))
        );
        assert_eq!(watch_dir(Path::new("app.log")), Some(PathBuf::from(".")));
        assert_eq!(watch_dir(Path::new("/")), None);
    }
}
