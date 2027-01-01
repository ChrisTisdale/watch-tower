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

//! What a search of one file keeps, and what it does when the file changes.

use gpui_kit::Task;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use watch_tower_config::Toggle;
use watch_tower_search::SearchStart;
use watch_tower_tail::EncodingChoice;

/// What identifies a file's contents when it was searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contents {
    pub encoding: EncodingChoice,
    pub generation: u64,
    pub len: Option<u64>,
}

/// How far a search has read its file, to search only new lines later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchCursor {
    pub encoding: EncodingChoice,
    pub content_generation: u64,
    pub end_byte: u64,
    pub end_line: usize,
    /// The matches before `end_line`, which a resumed search doesn't find again.
    pub match_count: usize,
    pub limit_reached: bool,
    pub skipped_text: bool,
    pub file_len: Option<u64>,
}

/// Where a search that extends the last one starts.
#[derive(Clone, Debug)]
pub struct SearchResume {
    pub start: SearchStart,
    pub match_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileChangeAction {
    Nothing,
    MarkOutOfDate,
    Defer,
    /// Search the lines added after the current cursor.
    Extend,
    Rerun,
}

/// Live search is the pane's own toggle; following the tail in the log plays
/// no part here. `encoding` is the choice the file's lines were read with.
#[must_use]
pub fn file_change_action(
    live: Toggle,
    has_query: bool,
    running: bool,
    cursor: Option<&SearchCursor>,
    encoding: EncodingChoice,
    content_generation: u64,
    file_len: Option<u64>,
) -> FileChangeAction {
    if !has_query {
        return FileChangeAction::Nothing;
    }

    // Unlike a change to the file, this is the user's: the results follow it.
    let new_encoding = cursor.is_some_and(|c| c.encoding != encoding && c.content_generation != content_generation);
    if new_encoding && !running {
        return FileChangeAction::Rerun;
    }

    // The search may have read lines the file's reported length didn't count
    // yet, so reaching the length it searched to is no change.
    let changed = cursor.is_some_and(|c| {
        c.content_generation != content_generation || (c.file_len != file_len && Some(c.end_byte) != file_len)
    });

    if live.is_off() {
        // A running search is checked against the file when it ends.
        return if changed && !running {
            FileChangeAction::MarkOutOfDate
        } else {
            FileChangeAction::Nothing
        };
    }

    if running {
        return FileChangeAction::Defer;
    }

    match cursor.filter(|_| changed) {
        Some(cursor) if cursor.content_generation == content_generation => {
            if cursor.limit_reached {
                FileChangeAction::Nothing
            } else {
                FileChangeAction::Extend
            }
        }
        Some(_) => FileChangeAction::Rerun,
        None => FileChangeAction::Nothing,
    }
}

/// A search under way, which is cancelled when this is dropped.
#[derive(Debug)]
pub struct RunningSearch {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl RunningSearch {
    #[must_use]
    pub const fn new(cancel: Arc<AtomicBool>, task: Task<()>) -> Self {
        Self {
            cancel,
            _task: task,
        }
    }
}

impl Drop for RunningSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
