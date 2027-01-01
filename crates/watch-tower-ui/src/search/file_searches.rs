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

//! One search across several files.
//!
//! A few files are searched at a time, in tab order, and their matches go to
//! one results list in batches. What is found doesn't depend on which file
//! finishes first. While the files grow, each is searched and marked on its
//! own, as a tab's search is.

use crate::log_read::LogSearch;
use crate::search::file_search::{Contents, FileChangeAction, SearchCursor, SearchResume, file_change_action};
use crate::search::results::{ResultFile, SearchResultsView};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::SearchMatcher;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, EntityId, EventEmitter, SharedString, Subscription, Task};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, trace, warn};
use watch_tower_config::{MatchOptions, Toggle};
use watch_tower_search::{
    MAX_MATCH_TEXT_BYTES, MAX_SEARCH_RESULTS, SearchError, SearchMatch, SearchProgress, SearchStart, build_matcher,
    matches_per_file, share_match_text,
};
use watch_tower_tail::EncodingChoice;

/// The most files searched at once. More would only compete for the disk.
const MAX_PARALLEL: usize = 4;
/// How long found matches wait to be shown together with others.
const PUBLISH_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchesAdded(pub usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternProblem {
    pub message: String,
    /// The column of the problem, in characters from 0, when known.
    pub column: Option<usize>,
}

#[derive(Debug)]
enum Progress {
    Idle,
    /// Waiting for a turn, to search the whole file or what was added to it.
    Queued(Option<SearchResume>),
    /// Dropping the task cancels the search.
    Running {
        _search: Task<()>,
    },
}

#[derive(Debug)]
struct FileSearch {
    file: ResultFile,
    progress: Progress,
    cursor: Option<SearchCursor>,
    refresh_pending: bool,
    out_of_date: bool,
    /// The contents the last search couldn't read.
    failed: Option<Contents>,
    /// The log has stopped responding, and nothing was read from it since.
    /// Its search goes on, but the others don't wait for it.
    unresponsive: bool,
    _subscription: Subscription,
}

impl FileSearch {
    const fn is_idle(&self) -> bool {
        matches!(self.progress, Progress::Idle)
    }

    fn is_log_unresponsive(&self, cx: &gpui_kit::App) -> bool {
        self.file
            .buffer
            .upgrade()
            .is_some_and(|buffer| buffer.read(cx).is_unresponsive())
    }
}

/// Matches found but not shown yet.
#[derive(Debug)]
struct Arrival {
    file: EntityId,
    /// The line they replace those shown from, or `None` if they are all of the
    /// file's matches.
    from_line: Option<usize>,
    matches: Vec<SearchMatch>,
}

#[derive(Debug)]
pub struct FileSearches {
    files: Vec<FileSearch>,
    results: Entity<SearchResultsView>,
    parallel: usize,
    query: String,
    options: MatchOptions,
    live: Toggle,
    matcher: Option<SearchMatcher>,
    problem: Option<PatternProblem>,
    /// Whether the results are this query's, not still the last one's.
    shown: bool,
    waiting: Option<Task<()>>,
    arrived: Vec<Arrival>,
    publishing: Option<Task<()>>,
}

impl FileSearches {
    pub fn new(results: Entity<SearchResultsView>, live: Toggle) -> Self {
        let spare = std::thread::available_parallelism().map_or(1, |cpus| cpus.get().saturating_sub(1));
        Self {
            files: Vec::new(),
            results,
            parallel: spare.clamp(1, MAX_PARALLEL),
            query: String::new(),
            options: MatchOptions::default(),
            live,
            matcher: None,
            problem: None,
            shown: true,
            waiting: None,
            arrived: Vec::new(),
            publishing: None,
        }
    }

    #[must_use]
    pub const fn live(&self) -> Toggle {
        self.live
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.live.is_on()
    }

    #[must_use]
    pub const fn problem(&self) -> Option<&PatternProblem> {
        self.problem.as_ref()
    }

    /// Whether results are still to come from logs that respond.
    #[must_use]
    pub fn is_searching(&self) -> bool {
        self.waiting.is_some()
            || self
                .files
                .iter()
                .any(|search| !search.is_idle() && !search.unresponsive)
    }

    /// The files whose search waits for them to respond.
    #[must_use]
    pub fn unresponsive_files(&self) -> Vec<SharedString> {
        self.files
            .iter()
            .filter(|search| !search.is_idle() && search.unresponsive)
            .map(|search| search.file.label.clone())
            .collect()
    }

    #[must_use]
    pub const fn has_outcome(&self) -> bool {
        self.shown && !self.query.is_empty() && self.problem.is_none()
    }

    #[must_use]
    pub const fn file_count(&self) -> usize {
        self.files.len()
    }

    #[must_use]
    pub fn failed_files(&self) -> Vec<SharedString> {
        self.files
            .iter()
            .filter(|search| search.failed.is_some())
            .map(|search| search.file.label.clone())
            .collect()
    }

    #[must_use]
    pub fn out_of_date_count(&self) -> usize {
        self.files
            .iter()
            .filter(|search| search.out_of_date)
            .count()
    }

    #[must_use]
    pub fn limit_reached(&self) -> bool {
        self.files.iter().any(|search| {
            search
                .cursor
                .as_ref()
                .is_some_and(|cursor| cursor.limit_reached)
        })
    }

    #[must_use]
    pub fn skipped_text(&self) -> bool {
        self.files.iter().any(|search| {
            search
                .cursor
                .as_ref()
                .is_some_and(|cursor| cursor.skipped_text)
        })
    }

    /// Whether there is a query that can be searched for, now or after the
    /// pause in typing.
    const fn can_search(&self) -> bool {
        self.matcher.is_some()
    }

    /// Searches these files, in this order. Files already searched keep their
    /// results, and new ones are searched for the present query.
    pub fn set_files(&mut self, files: Vec<ResultFile>, cx: &mut Context<Self>) {
        let unchanged = files.len() == self.files.len()
            && files
                .iter()
                .zip(&self.files)
                .all(|(new, old)| new.id == old.file.id && new.label == old.file.label);

        if unchanged {
            return;
        }

        debug!(files = files.len(), "The files to search changed");
        let mut searched = std::mem::take(&mut self.files);
        for file in &files {
            if let Some(ix) = searched.iter().position(|search| search.file.id == file.id) {
                let search = searched.swap_remove(ix);
                self.files.push(FileSearch {
                    file: file.clone(),
                    ..search
                });
            } else if let Some(buffer) = file.buffer.upgrade() {
                self.files.push(self.new_search(file.clone(), &buffer, cx));
            }
        }

        // Dropping the closed files' searches cancels them.
        drop(searched);
        self.arrived
            .retain(|arrival| files.iter().any(|file| file.id == arrival.file));

        self.results
            .update(cx, |results, cx| results.set_files(files, cx));

        self.pump(cx);
        cx.notify();
    }

    fn new_search(&self, file: ResultFile, buffer: &Entity<FileBufferModel>, cx: &mut Context<Self>) -> FileSearch {
        let id = file.id;
        let started = self.can_search() && self.waiting.is_none();
        FileSearch {
            file,
            progress: if started {
                Progress::Queued(None)
            } else {
                Progress::Idle
            },
            cursor: None,
            refresh_pending: false,
            out_of_date: false,
            failed: None,
            unresponsive: false,
            _subscription: cx.observe(buffer, move |this, _, cx| this.on_file_changed(id, cx)),
        }
    }

    /// Searches all files again, after `delay`. Whatever was under way or
    /// waiting is cancelled at once; its results stay until there are new ones.
    pub fn search(&mut self, query: String, options: MatchOptions, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.waiting = None;
        self.publishing = None;
        self.arrived.clear();
        for search in &mut self.files {
            search.progress = Progress::Idle;
            search.cursor = None;
            search.refresh_pending = false;
            search.out_of_date = false;
            search.failed = None;
        }

        self.query = query;
        self.options = options;
        self.shown = false;
        self.matcher = None;
        cx.notify();

        if self.query.is_empty() {
            self.pump(cx);
            return;
        }

        match build_matcher(&self.options, &self.query) {
            Ok(matcher) => self.matcher = Some(Arc::new(matcher)),
            Err(SearchError::InvalidPattern { message, column }) => {
                self.problem = Some(PatternProblem { message, column });
                self.results
                    .update(cx, |results, cx| results.set_stale(true, cx));

                return;
            }
            Err(err) => {
                warn!(error = %err, "Couldn't prepare the search");
                return;
            }
        }

        match delay {
            Some(delay) => {
                self.waiting = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    this.update(cx, |this, cx| {
                        this.waiting = None;
                        this.search_all(cx);
                    })
                    .ok();
                }));
            }
            None => self.search_all(cx),
        }
    }

    fn search_all(&mut self, cx: &mut Context<Self>) {
        debug!(files = self.files.len(), options = %self.options, "Starting a search across files");
        for search in &mut self.files {
            search.progress = Progress::Queued(None);
        }

        self.pump(cx);
    }

    /// Turning live search on searches whatever arrived in the meantime.
    pub fn set_live(&mut self, live: Toggle, cx: &mut Context<Self>) {
        if self.live == live {
            return;
        }

        debug!(%live, "Toggled live search across files");
        self.live = live;
        if live.is_on() {
            let ids: Vec<EntityId> = self.files.iter().map(|search| search.file.id).collect();
            for search in &mut self.files {
                search.out_of_date = false;
            }

            for id in ids {
                self.on_file_changed(id, cx);
            }
        }

        cx.notify();
    }

    fn file_mut(&mut self, id: EntityId) -> Option<&mut FileSearch> {
        self.files.iter_mut().find(|search| search.file.id == id)
    }

    fn on_file_changed(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if !self.can_search() || self.waiting.is_some() {
            return;
        }

        let live = self.live;
        let Some(search) = self.file_mut(id) else {
            return;
        };

        if !search.is_idle() && !search.unresponsive && search.is_log_unresponsive(cx) {
            self.set_unresponsive(id, true, cx);
        }

        let Some(search) = self.file_mut(id) else {
            return;
        };

        let now = contents(&search.file, cx);
        let busy = !search.is_idle();
        let action = if let Some(failed) = search.failed {
            match (failed == now, live.is_on()) {
                (true, _) => FileChangeAction::Nothing,
                (false, false) => FileChangeAction::MarkOutOfDate,
                (false, true) if busy => FileChangeAction::Defer,
                (false, true) => FileChangeAction::Rerun,
            }
        } else {
            file_change_action(
                live,
                true,
                busy,
                search.cursor.as_ref(),
                now.encoding,
                now.generation,
                now.len,
            )
        };

        match action {
            FileChangeAction::Nothing => return,
            FileChangeAction::MarkOutOfDate => {
                if std::mem::replace(&mut search.out_of_date, true) {
                    return;
                }
            }
            FileChangeAction::Defer => {
                search.refresh_pending = true;
                return;
            }
            FileChangeAction::Extend => {
                let resume = search.cursor.as_ref().map(|cursor| SearchResume {
                    start: SearchStart {
                        byte: cursor.end_byte,
                        line: cursor.end_line,
                    },
                    match_count: cursor.match_count,
                });

                search.progress = Progress::Queued(resume);
                self.pump(cx);
            }
            FileChangeAction::Rerun => {
                search.cursor = None;
                search.progress = Progress::Queued(None);
                self.pump(cx);
            }
        }

        cx.notify();
    }

    fn set_unresponsive(&mut self, id: EntityId, unresponsive: bool, cx: &mut Context<Self>) {
        if let Some(search) = self.file_mut(id)
            && search.unresponsive != unresponsive
        {
            search.unresponsive = unresponsive;
            self.pump(cx);
            cx.notify();
        }
    }

    /// Starts as many waiting searches as may run, and shows what was found
    /// once none is left. A log that doesn't respond takes no other's turn.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let running = self
            .files
            .iter()
            .filter(|search| matches!(search.progress, Progress::Running { .. }) && !search.unresponsive)
            .count();

        let mut turns = self.parallel.saturating_sub(running);
        for search in &mut self.files {
            let Progress::Queued(resume) = &mut search.progress else {
                continue;
            };

            let resume = resume.take();
            search.unresponsive |= search.is_log_unresponsive(cx);
            if !search.unresponsive {
                if turns == 0 {
                    search.progress = Progress::Queued(resume);
                    continue;
                }

                turns -= 1;
            }

            search.progress = Progress::Running {
                _search: start_search(
                    &search.file,
                    resume,
                    self.query.clone(),
                    self.options.clone(),
                    cx,
                ),
            };
        }

        if self.is_searching() {
            if !self.arrived.is_empty() && self.publishing.is_none() {
                self.publishing = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PUBLISH_INTERVAL).await;
                    this.update(cx, Self::publish).ok();
                }));
            }
        } else if !self.arrived.is_empty() || (!self.shown && (self.can_search() || self.query.is_empty())) {
            self.publish(cx);
        }
    }

    fn finished(
        &mut self,
        id: EntityId,
        outcome: Result<SearchProgress, SearchError>,
        searched: Contents,
        resume: Option<&SearchResume>,
        cx: &mut Context<Self>,
    ) {
        let live = self.live;
        let Some(search) = self.file_mut(id) else {
            return;
        };

        search.progress = Progress::Idle;
        search.unresponsive = false;
        let skipped_before = resume.is_some()
            && search
                .cursor
                .as_ref()
                .is_some_and(|cursor| cursor.skipped_text);
        let mut arrival = None;
        match outcome {
            Ok(progress) => {
                trace!(
                    matches = progress.matches.len(),
                    whole_file = resume.is_none(),
                    "Searched a file"
                );

                search.failed = None;
                search.cursor = Some(SearchCursor {
                    encoding: searched.encoding,
                    content_generation: searched.generation,
                    end_byte: progress.end_byte,
                    end_line: progress.end_line,
                    match_count: resume.map_or(0, |resume| resume.match_count) + progress.settled_matches(),
                    limit_reached: progress.limit_reached,
                    skipped_text: progress.skipped_text || skipped_before,
                    file_len: searched.len,
                });

                arrival = Some(progress.matches);
            }
            Err(SearchError::Failed { message, kind }) => {
                if kind == Some(std::io::ErrorKind::NotFound) {
                    debug!(error = %message, "Can't search a file: it is gone");
                } else {
                    warn!(?kind, error = %message, "Couldn't search a file");
                }

                search.failed = Some(searched);
                search.cursor = None;
                // What was found before stays, as it does in the file's tab.
            }
            Err(err @ (SearchError::Cancelled | SearchError::InvalidPattern { .. })) => {
                debug!(error = %err, "A file's search stopped");
            }
        }

        let refresh = std::mem::take(&mut search.refresh_pending) || live.is_off();
        if let Some(matches) = arrival {
            self.arrive(id, resume.map(|resume| resume.start.line), matches);
        }

        if refresh {
            // With live search off this only checks whether the file changed
            // while it was searched.
            self.on_file_changed(id, cx);
        }

        self.pump(cx);
        cx.notify();
    }

    fn arrive(&mut self, file: EntityId, from_line: Option<usize>, matches: Vec<SearchMatch>) {
        let earlier = self.arrived.iter_mut().find(|arrival| arrival.file == file);
        match (earlier, from_line) {
            (Some(arrival), Some(line)) => {
                let kept = arrival
                    .matches
                    .partition_point(|found| found.line_index < line);

                arrival.matches.truncate(kept);
                arrival.matches.extend(matches);
            }
            (Some(arrival), None) => {
                *arrival = Arrival {
                    file,
                    from_line,
                    matches,
                }
            }
            (None, _) => self.arrived.push(Arrival {
                file,
                from_line,
                matches,
            }),
        }

        share_match_text(
            self.arrived.iter_mut().map(|arrival| &mut arrival.matches),
            MAX_MATCH_TEXT_BYTES,
        );

        // Don't hold matches that can't be listed anyway.
        let counts = self.arrived.iter().map(|arrival| arrival.matches.len());
        if let Some(limit) = matches_per_file(counts, MAX_SEARCH_RESULTS) {
            let mut cut = Vec::new();
            for arrival in &mut self.arrived {
                if arrival.matches.len() > limit {
                    arrival.matches.truncate(limit);
                    cut.push(arrival.file);
                }
            }

            self.note_cut(&cut);
        }
    }

    fn note_cut(&mut self, files: &[EntityId]) {
        for id in files {
            if let Some(cursor) = self.file_mut(*id).and_then(|search| search.cursor.as_mut()) {
                cursor.limit_reached = true;
            }
        }
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        self.publishing = None;
        let arrived = std::mem::take(&mut self.arrived);
        let first = !std::mem::replace(&mut self.shown, true);
        let matcher = self.matcher.clone();
        let mut added = 0;
        let cut = self.results.update(cx, |results, cx| {
            if first {
                let found = arrived
                    .into_iter()
                    .map(|arrival| (arrival.file, arrival.matches));

                results.set_matches(found, matcher, cx);
            } else {
                for arrival in arrived {
                    if let Some(line) = arrival.from_line {
                        added += results
                            .append_matches(arrival.file, line, arrival.matches, cx)
                            .added;
                    } else {
                        results.replace_matches(arrival.file, arrival.matches, cx);
                    }
                }
            }

            results.share_limit(MAX_SEARCH_RESULTS, cx)
        });

        self.note_cut(&cut);
        self.problem = None;
        if added > 0 {
            cx.emit(MatchesAdded(added));
        }

        cx.notify();
    }
}

impl EventEmitter<MatchesAdded> for FileSearches {}

fn contents(file: &ResultFile, cx: &gpui_kit::App) -> Contents {
    file.buffer.upgrade().map_or(
        Contents {
            encoding: EncodingChoice::Detect,
            generation: 0,
            len: None,
        },
        |buffer| {
            let buffer = buffer.read(cx);
            Contents {
                encoding: buffer.scanned_encoding_choice(),
                generation: buffer.content_generation(),
                len: buffer.file_len(),
            }
        },
    )
}

fn start_search(
    file: &ResultFile,
    resume: Option<SearchResume>,
    query: String,
    options: MatchOptions,
    cx: &Context<FileSearches>,
) -> Task<()> {
    let id = file.id;
    let searched = contents(file, cx);
    let start = resume
        .as_ref()
        .map_or(SearchStart::BEGINNING, |resume| resume.start.clone());

    let limit = MAX_SEARCH_RESULTS.saturating_sub(resume.as_ref().map_or(0, |resume| resume.match_count));
    trace!(path = %file.source.path().display(), start.byte, "Searching a file");
    let search = LogSearch {
        source: file.source.clone(),
        encoding: searched.encoding,
        query,
        options,
        start,
        limit,
    };

    cx.spawn(async move |this, cx| {
        let responding = this.clone();
        let async_cx = cx.clone();
        let outcome = search
            .run(cx.background_executor().clone(), move |responds| {
                responding
                    .update(&mut async_cx.clone(), |this, cx| {
                        this.set_unresponsive(id, !responds, cx);
                    })
                    .ok();
            })
            .await;

        let updated = this.update(cx, |this, cx| {
            this.finished(id, outcome, searched, resume.as_ref(), cx);
        });

        if updated.is_err() {
            trace!("The search across files closed before a file was searched");
        }
    })
}
