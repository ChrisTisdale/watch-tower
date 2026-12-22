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

use crate::commands::actions::{DismissSearch, NextMatch, PreviousMatch};
use crate::commands::registry::SEARCH_PANE_CONTEXT;
use crate::controls::{display_file_name, toggle_button, toolbar_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::results::{OpenResult, ResultFile, SearchResultsView};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::{LogOutputView, SearchMatcher};
use crate::state::AppState;
use crate::style::{
    MATCH_COUNT_WIDTH, NARROW_MATCH_COUNT_WIDTH, NARROW_WINDOW_WIDTH, SEARCH_STATUS_HEIGHT, TOOLBAR_HEIGHT,
};
use crate::theme::desktop::bar_background;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, WeakEntity, Window, div, prelude::*, px,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tracing::{debug, trace, warn};
use watch_tower_config::{MatchOptions, error_field};
use watch_tower_localization::{isolate, translate};
use watch_tower_search::{MAX_SEARCH_RESULTS, SearchError, SearchProgress, SearchStart, search_file_from};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);
/// How long the "+N new" tag stays after live search finds matches out of view.
const NEW_MATCHES_VISIBLE: Duration = Duration::from_secs(3);
const NEW_MATCHES_FADE_IN: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
struct SearchCursor {
    content_generation: u64,
    end_byte: u64,
    end_line: usize,
    match_count: usize,
    limit_reached: bool,
    file_len: Option<u64>,
}

/// Where a search that extends the last one starts.
#[derive(Debug)]
struct SearchResume {
    start: SearchStart,
    match_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileChangeAction {
    Nothing,
    MarkOutOfDate,
    Defer,
    /// Search the lines added after the current cursor.
    Extend,
    Rerun,
}

/// Live search is the pane's own toggle; following the tail in the log plays
/// no part here.
fn file_change_action(
    live: bool,
    has_query: bool,
    running: bool,
    cursor: Option<&SearchCursor>,
    content_generation: u64,
    file_len: Option<u64>,
) -> FileChangeAction {
    if !has_query {
        return FileChangeAction::Nothing;
    }
    if !live {
        // The search may have read lines the file's reported length didn't
        // count yet, so reaching the length it searched to is no change.
        let changed = cursor.is_some_and(|c| {
            c.content_generation != content_generation || (c.file_len != file_len && Some(c.end_byte) != file_len)
        });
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
    match cursor {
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

#[derive(Debug)]
struct RunningSearch {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for RunningSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum QueryError {
    Pattern {
        message: String,
        column: Option<usize>,
    },
    Failed,
}

#[must_use]
pub fn mode_text(options: &MatchOptions) -> String {
    let kind = if options.is_regex {
        translate!("search-scope-regex")
    } else {
        translate!("search-scope-literal")
    };
    let case = if options.case_sensitive {
        translate!("search-scope-case")
    } else {
        translate!("search-scope-ignore-case")
    };
    format!("{kind} · {case}")
}

#[must_use]
/// A tab's search as it is saved with the window's tabs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSearch {
    pub query: String,
    pub options: MatchOptions,
    pub results: SavedResults,
}

/// Whether a saved search kept up with the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SavedResults {
    /// Lines added to the file weren't searched.
    #[default]
    Paused,
    /// Lines added to the file were searched as they arrived.
    Live,
    /// As live, and the results followed the newest match.
    Tailing,
}

pub fn placeholder_for(use_regex: bool) -> String {
    if use_regex {
        translate!("search-placeholder-regex")
    } else {
        translate!("search-placeholder-literal")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountLabel {
    None,
    Searching,
    NoMatches,
    Matches {
        count: usize,
        current: Option<usize>,
        limit_reached: bool,
    },
}

impl CountLabel {
    #[must_use]
    /// `hidden` is set without a query, and while the query has an error:
    /// the error has its own message under the field, and a count beside it
    /// would only describe the previous query's results.
    pub const fn new(hidden: bool, searching: bool, count: usize, current: Option<usize>, limit_reached: bool) -> Self {
        if hidden {
            Self::None
        } else if searching && count == 0 {
            Self::Searching
        } else if count == 0 {
            Self::NoMatches
        } else {
            Self::Matches {
                count,
                current,
                limit_reached,
            }
        }
    }

    fn text(&self) -> Option<String> {
        match *self {
            Self::None => None,
            Self::Searching => Some(translate!("search-searching")),
            Self::NoMatches => Some(translate!("search-match-none")),
            Self::Matches {
                count,
                current: Some(current),
                limit_reached,
            } if current < count => Some(if limit_reached {
                translate!("search-match-position-limit", { "current" => current + 1, "count" => count })
            } else {
                translate!("search-match-position", { "current" => current + 1, "count" => count })
            }),
            Self::Matches {
                count,
                limit_reached: true,
                ..
            } => Some(translate!("search-match-count-limit", { "count" => count })),
            Self::Matches { count, .. } => Some(translate!("search-match-count", { "count" => count })),
        }
    }

    const fn tone(&self) -> CountTone {
        match *self {
            Self::NoMatches => CountTone::Danger,
            Self::Matches {
                limit_reached: true,
                ..
            } => CountTone::Warning,
            _ => CountTone::Muted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CountTone {
    Muted,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Live,
    Paused,
    OutOfDate,
}

impl Freshness {
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusLine {
    Error(String),
    OutOfDate,
    LiveOff,
    NoMatches(String),
    Limit(usize),
    Scope,
}

impl StatusLine {
    /// An error wins, then whether the results may be out of date, then the
    /// outcome, then the scope.
    #[must_use]
    pub fn new(
        error: Option<String>,
        searched_query: Option<&str>,
        freshness: Freshness,
        idle: bool,
        count: usize,
        limit_reached: bool,
    ) -> Self {
        if let Some(error) = error {
            return Self::Error(error);
        }
        let Some(query) = searched_query else {
            return Self::Scope;
        };
        match freshness {
            Freshness::OutOfDate => Self::OutOfDate,
            Freshness::Paused => Self::LiveOff,
            Freshness::Live if idle && count == 0 => Self::NoMatches(query.to_owned()),
            Freshness::Live if limit_reached => Self::Limit(count),
            Freshness::Live => Self::Scope,
        }
    }
}

#[derive(Debug)]
pub struct SearchPane {
    file_path: PathBuf,
    file_name: SharedString,
    buffer: WeakEntity<FileBufferModel>,
    log_view: WeakEntity<LogOutputView>,
    query_input: Entity<InputState>,
    options: MatchOptions,
    error: Option<QueryError>,
    launched_query: String,
    unconfirmed: bool,
    searched_query: Option<String>,
    results_view: Entity<SearchResultsView>,
    search_generation: u64,
    running: Option<RunningSearch>,
    cursor: Option<SearchCursor>,
    refresh_pending: bool,
    freshness: Freshness,
    /// Matches live search appended out of view recently, shown as "+N new"
    /// for a moment.
    new_matches: usize,
    /// Restarts the tag's fade-in each time more matches arrive.
    new_matches_batch: usize,
    hide_new_matches: Option<Task<()>>,
}

impl SearchPane {
    pub fn new(
        buffer: &Entity<FileBufferModel>,
        log_view: WeakEntity<LogOutputView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_path = buffer.read(cx).path().to_path_buf();
        let file_name: SharedString = display_file_name(&file_path).into();
        let defaults = AppState::search(cx).clone();

        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder_for(defaults.regex)));
        let file = ResultFile {
            id: buffer.entity_id(),
            buffer: buffer.downgrade(),
        };
        let results_view = cx.new(|cx| SearchResultsView::new(vec![file], cx));

        debug!(path = %file_path.display(), %defaults, "Creating the search pane");

        cx.subscribe(
            &query_input,
            |this, _, event: &InputEvent, cx| match event {
                // Enter can arrive as typed text too; the field drops it but
                // still reports a change, which must not reset the results.
                InputEvent::Change if this.query_input.read(cx).value() != this.launched_query => {
                    this.unconfirmed = true;
                    this.start_search(Some(SEARCH_DEBOUNCE), cx);
                }
                InputEvent::PressEnter { shift: true, .. } => this.step(false, cx),
                InputEvent::PressEnter { shift: false, .. } => this.submit(cx),
                _ => {}
            },
        )
        .detach();
        cx.observe(buffer, |this, _, cx| this.on_file_changed(cx))
            .detach();
        cx.observe(&results_view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&results_view, |this, _, result: &OpenResult, cx| {
            let line_index = result.line_index;
            if let Err(err) = this
                .log_view
                .update(cx, |view, cx| view.jump_to_line(line_index, cx))
            {
                debug!(
                    line_number = line_index + 1,
                    error = error_field(&*err),
                    "Log view is no longer available"
                );
            }
        })
        .detach();

        Self {
            file_path,
            file_name,
            buffer: buffer.downgrade(),
            log_view,
            query_input,
            options: MatchOptions {
                is_regex: defaults.regex,
                case_sensitive: false,
            },
            error: None,
            launched_query: String::new(),
            unconfirmed: false,
            searched_query: None,
            results_view,
            search_generation: 0,
            running: None,
            cursor: None,
            refresh_pending: false,
            freshness: if defaults.live {
                Freshness::Live
            } else {
                Freshness::Paused
            },
            new_matches: 0,
            new_matches_batch: 0,
            hide_new_matches: None,
        }
    }

    /// The search to save with the tab.
    pub fn saved(&self, cx: &App) -> SavedSearch {
        let results = if self.is_tailing_results(cx) {
            SavedResults::Tailing
        } else if self.is_live() {
            SavedResults::Live
        } else {
            SavedResults::Paused
        };
        SavedSearch {
            query: self.query_input.read(cx).value().to_string(),
            options: self.options.clone(),
            results,
        }
    }

    /// Takes back a saved search and runs it again.
    pub fn restore(&mut self, saved: SavedSearch, window: &mut Window, cx: &mut Context<Self>) {
        // Never log the query: it can hold secrets such as tokens.
        debug!(
            path = %self.file_path.display(),
            query_len = saved.query.len(),
            options = %saved.options,
            "Restoring the tab's search"
        );
        let SavedSearch {
            query,
            options,
            results,
        } = saved;
        let use_regex = options.is_regex;
        self.options = options;
        self.freshness = match results {
            SavedResults::Paused => Freshness::Paused,
            SavedResults::Live | SavedResults::Tailing => Freshness::Live,
        };
        self.query_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder_for(use_regex), window, cx);
            input.set_value(query, window, cx);
        });
        let tailing = results == SavedResults::Tailing;
        self.results_view
            .update(cx, |view, cx| view.set_following(tailing, cx));
        self.start_search(None, cx);
        cx.notify();
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.focus_handle(cx).focus(window, cx);
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.freshness.is_live()
    }

    /// Turning live search on searches whatever arrived in the meantime.
    pub fn set_live(&mut self, live: bool, cx: &mut Context<Self>) {
        if self.is_live() == live {
            return;
        }
        debug!(path = %self.file_path.display(), live, "Toggled live search");
        if live {
            self.freshness = Freshness::Live;
            self.on_file_changed(cx);
        } else {
            self.freshness = Freshness::Paused;
        }
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.start_search(None, cx);
        self.focus_input(window, cx);
    }

    #[must_use]
    pub const fn options(&self) -> &MatchOptions {
        &self.options
    }

    /// The results, for tests that drive a whole tab.
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn results_view(&self) -> &Entity<SearchResultsView> {
        &self.results_view
    }

    #[must_use]
    pub fn has_query(&self, cx: &App) -> bool {
        !self.query_input.read(cx).value().is_empty()
    }

    pub fn step(&self, forward: bool, cx: &mut Context<Self>) {
        self.results_view
            .update(cx, |view, cx| view.step(forward, cx));
    }

    /// Clears the query and its results, and returns focus to the log.
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_query(cx) {
            self.query_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.start_search(None, cx);
        }
        if let Some(view) = self.log_view.upgrade() {
            view.focus_handle(cx).focus(window, cx);
        }
    }

    fn set_regex(&mut self, use_regex: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.options.is_regex = use_regex;
        self.query_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder_for(use_regex), window, cx);
        });
        self.start_search(None, cx);
    }

    pub fn toggle_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_regex(!self.options.is_regex, window, cx);
        cx.notify();
    }

    pub fn toggle_case_sensitive(&mut self, cx: &mut Context<Self>) {
        self.set_case_sensitive(!self.options.case_sensitive, cx);
        cx.notify();
    }

    pub fn toggle_live(&mut self, cx: &mut Context<Self>) {
        self.set_live(!self.is_live(), cx);
    }

    #[must_use]
    pub fn is_tailing_results(&self, cx: &App) -> bool {
        self.is_live() && self.results_view.read(cx).is_following()
    }

    /// Tailing turns live search on; stopping leaves it on.
    pub fn toggle_tail_results(&mut self, cx: &mut Context<Self>) {
        let tail = !self.is_tailing_results(cx);
        debug!(path = %self.file_path.display(), tail, "Toggled tailing search results");
        self.results_view
            .update(cx, |view, cx| view.set_following(tail, cx));
        if tail {
            self.clear_new_matches();
            self.set_live(true, cx);
        }
        cx.notify();
    }

    pub fn copy_all_results(&self, window: &Window, cx: &mut Context<Self>) {
        self.results_view
            .update(cx, |results, cx| results.copy_all(window, cx));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        // Typing already searched, so the first Enter only confirms the
        // query; stepping to a match would stop the tail.
        let confirms = std::mem::take(&mut self.unconfirmed) && self.is_tailing_results(cx);
        if self.freshness == Freshness::OutOfDate {
            self.start_search(None, cx);
        } else if self.cursor.is_some() {
            if !confirms {
                self.step(true, cx);
            }
        } else if self.running.is_none() && self.has_query(cx) {
            self.start_search(None, cx);
        }
    }

    fn set_case_sensitive(&mut self, case_sensitive: bool, cx: &mut Context<Self>) {
        self.options.case_sensitive = case_sensitive;
        self.start_search(None, cx);
    }

    fn content_generation(&self, cx: &App) -> u64 {
        self.buffer
            .upgrade()
            .map_or(0, |buffer| buffer.read(cx).content_generation())
    }

    fn file_len(&self, cx: &App) -> Option<u64> {
        self.buffer
            .upgrade()
            .and_then(|buffer| buffer.read(cx).file_len())
    }

    fn on_file_changed(&mut self, cx: &mut Context<Self>) {
        let action = file_change_action(
            self.is_live(),
            self.has_query(cx),
            self.running.is_some(),
            self.cursor.as_ref(),
            self.content_generation(cx),
            self.file_len(cx),
        );
        match action {
            FileChangeAction::Nothing => {}
            FileChangeAction::MarkOutOfDate => {
                if self.freshness != Freshness::OutOfDate {
                    self.freshness = Freshness::OutOfDate;
                    cx.notify();
                }
            }
            FileChangeAction::Defer => self.refresh_pending = true,
            FileChangeAction::Extend => {
                let resume = self.cursor.as_ref().map(|c| SearchResume {
                    start: SearchStart {
                        byte: c.end_byte,
                        line: c.end_line,
                    },
                    match_count: c.match_count,
                });
                self.launch(resume, None, cx);
            }
            FileChangeAction::Rerun => self.start_search(None, cx),
        }
    }

    fn start_search(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.cursor = None;
        self.clear_new_matches();
        self.refresh_pending = false;
        if self.freshness == Freshness::OutOfDate {
            self.freshness = Freshness::Paused;
        }
        self.launch(None, delay, cx);
    }

    fn share_matcher(&self, matcher: Option<&SearchMatcher>, cx: &mut Context<Self>) {
        if let Some(view) = self.log_view.upgrade() {
            view.update(cx, |view, cx| view.set_search_matcher(matcher.cloned(), cx));
        }
    }

    /// With a cursor only the lines after it are searched and their matches
    /// appended; otherwise the results are replaced.
    fn launch(&mut self, resume: Option<SearchResume>, delay: Option<Duration>, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).value().to_string();
        self.launched_query.clone_from(&query);
        self.search_generation += 1;
        let generation = self.search_generation;
        // Dropping the previous search cancels it.
        self.running = None;

        if query.is_empty() {
            self.error = None;
            self.searched_query = None;
            self.results_view
                .update(cx, |view, cx| view.set_matches([], None, cx));
            self.share_matcher(None, cx);
            cx.notify();
            return;
        }

        if let Err(SearchError::InvalidPattern { message, column }) =
            watch_tower_search::build_matcher(&self.options, &query)
        {
            self.set_error(QueryError::Pattern { message, column }, cx);
            cx.notify();
            return;
        }

        let path = self.file_path.clone();
        let options = self.options.clone();
        let content_generation = self.content_generation(cx);
        let file_len = self.file_len(cx);
        let appending = resume.is_some();
        let SearchResume { start, match_count } = resume.unwrap_or(SearchResume {
            start: SearchStart::BEGINNING,
            match_count: 0,
        });
        let limit = MAX_SEARCH_RESULTS.saturating_sub(match_count);
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = Arc::clone(&cancel);

        if appending {
            trace!(path = %path.display(), generation, start.byte, "Searching the new lines");
        } else {
            debug!(path = %path.display(), %options, generation, "Starting a search");
        }

        let task = cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            let search_query = query.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { search_file_from(&path, &search_query, &options, &start, limit, &task_cancel) })
                .await;

            let updated = this.update(cx, |pane, cx| {
                if pane.search_generation != generation {
                    trace!(generation, "Ignoring an outdated search outcome");
                    return;
                }
                pane.running = None;
                pane.apply_outcome(
                    outcome,
                    &query,
                    appending,
                    (content_generation, file_len),
                    match_count,
                    cx,
                );
                // With live search off this only checks whether the file
                // changed while searching; it never starts another search.
                if std::mem::take(&mut pane.refresh_pending) || !pane.is_live() {
                    pane.on_file_changed(cx);
                }
                cx.notify();
            });
            if updated.is_err() {
                trace!("Search pane closed before its search finished");
            }
        });
        self.running = Some(RunningSearch {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    /// Keeps the last good results, dimmed.
    fn set_error(&mut self, error: QueryError, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.cursor = None;
        self.results_view
            .update(cx, |view, cx| view.set_stale(true, cx));
    }

    fn apply_outcome(
        &mut self,
        outcome: Result<SearchProgress, SearchError>,
        query: &str,
        appending: bool,
        (content_generation, file_len): (u64, Option<u64>),
        previous_count: usize,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(progress) => {
                if appending {
                    trace!(path = %self.file_path.display(), matches = progress.matches.len(), "Search found new matches");
                } else {
                    debug!(
                        path = %self.file_path.display(),
                        matches = progress.matches.len(),
                        limit_reached = progress.limit_reached,
                        "Search finished"
                    );
                }
                self.error = None;
                self.searched_query = Some(query.to_owned());
                self.cursor = Some(SearchCursor {
                    content_generation,
                    end_byte: progress.end_byte,
                    end_line: progress.end_line,
                    match_count: previous_count + progress.matches.len(),
                    limit_reached: progress.limit_reached,
                    file_len,
                });
                let file = self.buffer.entity_id();
                if appending {
                    if !progress.matches.is_empty() {
                        let added = progress.matches.len();
                        let followed = self.results_view.update(cx, |view, cx| {
                            view.append_matches(file, progress.matches, cx)
                        });
                        if followed {
                            self.clear_new_matches();
                        } else {
                            self.note_new_matches(added, cx);
                        }
                    }
                } else {
                    let matcher = watch_tower_search::build_matcher(&self.options, query)
                        .ok()
                        .map(Arc::new);
                    self.results_view.update(cx, |view, cx| {
                        view.set_matches([(file, progress.matches)], matcher.clone(), cx);
                    });
                    self.share_matcher(matcher.as_ref(), cx);
                }
            }
            Err(SearchError::Cancelled) => {}
            Err(SearchError::InvalidPattern { message, column }) => {
                debug!(path = %self.file_path.display(), column, error = %message, "Search pattern isn't a valid regex");
                self.set_error(QueryError::Pattern { message, column }, cx);
            }
            Err(SearchError::Failed { message, kind }) => {
                if kind == Some(std::io::ErrorKind::NotFound) {
                    debug!(path = %self.file_path.display(), error = %message, "Can't search: the file is gone");
                } else {
                    warn!(path = %self.file_path.display(), ?kind, error = %message, "Search failed");
                }
                self.set_error(QueryError::Failed, cx);
            }
        }
    }

    /// Shows "+N new" beside the count, adding to it while more arrive, and
    /// hides it once no more have arrived for a moment.
    fn note_new_matches(&mut self, added: usize, cx: &Context<Self>) {
        self.new_matches += added;
        self.new_matches_batch += 1;
        // Replacing the task cancels the previous timer.
        self.hide_new_matches
            .replace(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NEW_MATCHES_VISIBLE).await;
                this.update(cx, |pane, cx| {
                    pane.new_matches = 0;
                    cx.notify();
                })
                .ok();
            }));
    }

    fn clear_new_matches(&mut self) {
        self.new_matches = 0;
        self.hide_new_matches.take();
    }

    fn render_new_matches(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.new_matches == 0 {
            return None;
        }
        let theme = cx.theme();
        Some(
            div()
                .flex_shrink_0()
                .px_1p5()
                .rounded_full()
                .bg(theme.primary)
                .text_color(ensure_contrast(
                    theme.primary_foreground,
                    theme.primary,
                    MIN_TEXT_CONTRAST,
                ))
                .text_xs()
                .whitespace_nowrap()
                .child(translate!("search-match-new", { "count" => self.new_matches }))
                .with_animation(
                    ("search-new-matches", self.new_matches_batch),
                    Animation::new(NEW_MATCHES_FADE_IN),
                    Styled::opacity,
                ),
        )
    }

    fn error_text(&self) -> Option<String> {
        self.error.as_ref().map(|error| match error {
            QueryError::Pattern {
                message,
                column: Some(column),
            } => translate!("search-pattern-error-at", {
                "message" => message.clone(),
                "position" => column + 1,
            }),
            QueryError::Pattern {
                message,
                column: None,
            } => message.clone(),
            QueryError::Failed => translate!("search-error"),
        })
    }

    fn render_query_field(&self, window: &Window, cx: &Context<Self>) -> Input {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        let results = self.results_view.read(cx);
        let has_query = self.has_query(cx);
        let label = CountLabel::new(
            !has_query || self.error.is_some(),
            self.running.is_some(),
            results.len(),
            results.current(),
            self.cursor.as_ref().is_some_and(|c| c.limit_reached),
        );
        let label_text = label.text().unwrap_or_default();
        let label_color = match label.tone() {
            CountTone::Muted => muted,
            CountTone::Warning => ensure_contrast(theme.warning, theme.background, MIN_TEXT_CONTRAST),
            CountTone::Danger => ensure_contrast(theme.danger, theme.background, MIN_TEXT_CONTRAST),
        };
        let count_width = if window.viewport_size().width < NARROW_WINDOW_WIDTH {
            NARROW_MATCH_COUNT_WIDTH
        } else {
            MATCH_COUNT_WIDTH
        };

        // The spinner, count and clear button have fixed widths and the
        // spinner keeps its slot when idle, so nothing moves while typing.
        Input::new(&self.query_input)
            .small()
            .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
            .suffix(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .size(px(12.0))
                            .flex_shrink_0()
                            .when(
                                label != CountLabel::Searching && self.running.is_none(),
                                Styled::invisible,
                            )
                            .child(Spinner::new().xsmall().color(muted)),
                    )
                    .children(self.render_new_matches(cx))
                    .child(
                        LiveRegion::new("search-match-count", label_text)
                            .w(count_width)
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_right()
                            .text_xs()
                            .text_color(label_color),
                    )
                    .child(
                        Button::new("search-clear")
                            .icon(IconName::Close)
                            .xsmall()
                            .text()
                            .tab_stop(false)
                            .disabled(!has_query)
                            .accessibility_label(translate!("search-clear"))
                            .tooltip(translate!("search-clear"))
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                    ),
            )
            .when(self.error.is_some(), |input| {
                input.border_color(theme.danger)
            })
    }

    fn render_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        // `.*` in the mono font matches the weight of the `Aa` icon beside it.
        let mono = cx.theme().mono_font_family.clone();
        let can_step = !self.results_view.read(cx).is_empty() && self.error.is_none();

        h_flex()
            .bg(bar_background(cx))
            .w_full()
            .h(TOOLBAR_HEIGHT)
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mr_1()
                    .child(self.render_query_field(window, cx)),
            )
            .child(
                toggle_button(Button::new("toggle-regex"), self.options.is_regex, cx)
                    .label(translate!("toggle-regex-label"))
                    .font_family(mono)
                    .text_size(px(12.0))
                    .accessibility_label(translate!("search-regex-tooltip"))
                    .tooltip(translate!("search-regex-tooltip"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_regex(window, cx))),
            )
            .child(
                toggle_button(Button::new("toggle-case"), self.options.case_sensitive, cx)
                    .icon(IconName::CaseSensitive)
                    .accessibility_label(translate!("search-case-tooltip"))
                    .tooltip(translate!("search-case-tooltip"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_case_sensitive(cx))),
            )
            .child(
                toolbar_button(Button::new("search-previous"))
                    .icon(IconName::ChevronUp)
                    .disabled(!can_step)
                    .accessibility_label(translate!("search-previous-tooltip"))
                    .tooltip_with_action(translate!("search-previous-tooltip"), &PreviousMatch, None)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(
                toolbar_button(Button::new("search-next"))
                    .icon(IconName::ChevronDown)
                    .disabled(!can_step)
                    .accessibility_label(translate!("search-next-tooltip"))
                    .tooltip_with_action(translate!("search-next-tooltip"), &NextMatch, None)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .child(
                toggle_button(Button::new("toggle-live-search"), self.is_live(), cx)
                    .icon(IconName::RefreshCw)
                    .accessibility_label(translate!("search-live-label"))
                    .tooltip(translate!("search-live-tooltip"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_live(cx))),
            )
            .child(
                toggle_button(Button::new("tail-results"), self.is_tailing_results(cx), cx)
                    .icon(IconName::ArrowDown)
                    .accessibility_label(translate!("search-tail-label"))
                    .tooltip(translate!("search-tail-tooltip"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_tail_results(cx))),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.tab_bar, MIN_TEXT_CONTRAST);
        let results = self.results_view.read(cx);
        let has_matches = !results.is_empty();
        let status = StatusLine::new(
            self.error_text(),
            self.searched_query.as_deref(),
            self.freshness,
            self.running.is_none(),
            results.len(),
            self.cursor.as_ref().is_some_and(|c| c.limit_reached),
        );
        let (text, color) = match status {
            StatusLine::Error(error) => (error, theme.danger),
            StatusLine::OutOfDate => (
                translate!("search-out-of-date"),
                ensure_contrast(theme.warning, theme.tab_bar, MIN_TEXT_CONTRAST),
            ),
            StatusLine::LiveOff => (translate!("search-live-off"), muted),
            StatusLine::NoMatches(query) => (translate!("search-no-matches", { "query" => query }), muted),
            StatusLine::Limit(count) => (translate!("search-limit-note", { "count" => count }), muted),
            StatusLine::Scope => (self.scope_text(), muted),
        };

        h_flex()
            .w_full()
            .h(SEARCH_STATUS_HEIGHT)
            .flex_shrink_0()
            .px_2()
            .gap_2()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.tab_bar)
            .text_xs()
            .child(
                div()
                    .id("search-status")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(color)
                    .tooltip({
                        let text = text.clone();
                        move |window, cx| Tooltip::new(text.clone()).build(window, cx)
                    })
                    .child(text),
            )
            .child(
                Button::new("copy-all-results")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Copy)
                    .label(translate!("search-copy-all"))
                    .disabled(!has_matches)
                    .tooltip(translate!("search-copy-all-tooltip"))
                    .on_click(cx.listener(|this, _, window, cx| this.copy_all_results(window, cx))),
            )
    }

    fn scope_text(&self) -> String {
        format!(
            "{} · {}",
            translate!("search-scope", { "file" => isolate(&self.file_name) }),
            mode_text(&self.options)
        )
    }
}

impl Render for SearchPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        v_flex()
            .id("search-pane")
            .key_context(SEARCH_PANE_CONTEXT)
            .size_full()
            .bg(theme.background)
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &DismissSearch, window, cx| this.dismiss(window, cx)))
            .child(self.render_bar(window, cx))
            .child(self.render_status(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.results_view.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::log_output_view::follow_target;
    use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{Bounds, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};
    use std::io::Write as _;

    fn cursor(generation: u64, len: u64, limit_reached: bool) -> SearchCursor {
        SearchCursor {
            content_generation: generation,
            end_byte: len,
            end_line: 10,
            match_count: 3,
            limit_reached,
            file_len: Some(len),
        }
    }

    #[gpui_kit::test]
    fn tailing_results_shows_the_newest_match_and_follows_new_ones(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "match\n".repeat(500)).expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });
        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));
        let append_match = |cx: &mut VisualTestContext| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("open file");
            file.write_all(b"match\n").expect("append to file");
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };
        let results = |pane: &SearchPane, cx: &App| {
            (
                pane.results_view.read(cx).len(),
                pane.results_view.read(cx).current(),
            )
        };

        pane.update_in(cx, |pane, window, cx| {
            pane.query_input
                .update(cx, |input, cx| input.set_value("match", window, cx));
            pane.start_search(None, cx);
            pane.set_live(true, cx);
        });
        cx.run_until_parked();
        pane.update(cx, |pane, cx| pane.step(true, cx));
        append_match(cx);
        pane.read_with(cx, |pane, cx| {
            assert_eq!(results(pane, cx), (501, Some(0)));
            assert_eq!(pane.new_matches, 1, "added out of view");
        });

        pane.update(cx, |pane, cx| {
            pane.set_live(false, cx);
            assert!(!pane.is_tailing_results(cx));
            pane.toggle_tail_results(cx);
            assert_eq!(pane.new_matches, 0);
            assert!(pane.is_live() && pane.is_tailing_results(cx));
        });
        cx.run_until_parked();
        for count in [502, 503] {
            append_match(cx);
            pane.read_with(cx, |pane, cx| {
                assert_eq!(results(pane, cx), (count, None));
                assert_eq!(pane.new_matches, 0, "added in view");
                assert!(pane.is_tailing_results(cx));
            });
        }

        let scroll = |cx: &mut VisualTestContext, lines: f32| {
            let bounds = cx.update(|window, _| window.viewport_size());
            cx.simulate_event(ScrollEvent {
                position: point(bounds.width / 2.0, bounds.height / 2.0),
                delta: ScrollDelta::Lines(point(0.0, lines)),
                ..Default::default()
            });
            cx.run_until_parked();
        };
        scroll(cx, 20.0);
        assert!(
            !pane.read_with(cx, SearchPane::is_tailing_results),
            "scrolled up"
        );
        append_match(cx);
        assert_eq!(pane.read_with(cx, |pane, _| pane.new_matches), 1);
        scroll(cx, -100.0);
        assert!(
            pane.read_with(cx, SearchPane::is_tailing_results),
            "scrolled back"
        );

        pane.update(cx, |pane, cx| {
            pane.toggle_tail_results(cx);
            assert!(pane.is_live() && !pane.is_tailing_results(cx));
        });
    }

    #[gpui_kit::test]
    fn tailing_turned_on_before_searching_tails_the_search(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "match\nmatch\n").expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });
        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));
        let state = |cx: &mut VisualTestContext| {
            pane.read_with(cx, |pane, cx| {
                let results = pane.results_view.read(cx);
                (
                    results.len(),
                    results.current(),
                    pane.is_tailing_results(cx),
                )
            })
        };
        assert_eq!(state(cx), (0, None, false), "off by default");

        pane.update_in(cx, |pane, window, cx| {
            pane.toggle_tail_results(cx);
            assert!(pane.is_live() && pane.is_tailing_results(cx));
            pane.toggle_tail_results(cx);
            assert!(!pane.is_tailing_results(cx), "turned off again");
            pane.toggle_tail_results(cx);
            pane.focus_input(window, cx);
        });
        cx.simulate_input("match");
        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(state(cx), (2, None, true));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(state(cx), (2, None, true), "Enter keeps the tail");

        std::fs::write(&path, "match\nmatch\nmatch\n").expect("write file");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(state(cx), (3, None, true));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(state(cx), (3, Some(0), false), "Enter steps once confirmed");
    }

    #[gpui_kit::test]
    fn enter_searches_again_when_out_of_date_and_steps_otherwise(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "match\nmatch\n").expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });
        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));
        let press = |cx: &mut VisualTestContext, keys: &str| {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            pane.read_with(cx, |pane, cx| {
                let results = pane.results_view.read(cx);
                (results.len(), results.current())
            })
        };
        pane.update_in(cx, |pane, window, cx| {
            pane.focus_input(window, cx);
            pane.query_input
                .update(cx, |input, cx| input.set_value("match", window, cx));
            pane.start_search(None, cx);
        });
        cx.run_until_parked();
        assert_eq!(press(cx, "enter"), (2, Some(0)), "up to date");
        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        assert_eq!(press(cx, "enter"), (2, Some(1)), "still stepping");

        std::fs::write(&path, "match\nmatch\nmatch\n").expect("write file");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(
            pane.read_with(cx, |pane, _| pane.freshness),
            Freshness::OutOfDate
        );
        assert_eq!(press(cx, "enter"), (3, None), "searched again");
        assert_eq!(
            pane.read_with(cx, |pane, _| pane.freshness),
            Freshness::Paused
        );
        assert_eq!(press(cx, "enter"), (3, Some(0)));
        assert_eq!(press(cx, "shift-enter"), (3, Some(2)));
    }

    /// Opens a search pane over a file holding `contents`, with its query
    /// field focused. The folder holding the file goes with the returned guard.
    fn open_pane<'a>(
        cx: &'a mut TestAppContext,
        contents: &str,
    ) -> (
        tempfile::TempDir,
        Entity<SearchPane>,
        &'a mut VisualTestContext,
    ) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, contents).expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });
        let buffer = cx.new(|cx| FileBufferModel::open(path, cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));
        pane.update_in(cx, |pane, window, cx| pane.focus_input(window, cx));
        cx.run_until_parked();
        (tmp, pane, cx)
    }

    /// Types into the focused field and lets the debounced search finish.
    fn type_and_search(cx: &mut VisualTestContext, text: &str) {
        cx.update(|window, cx| window.input(text, cx));
        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
    }

    fn control(cx: &mut VisualTestContext, id: &'static str) -> ElementSnapshot {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id)
        })
    }

    fn is_disabled(cx: &mut VisualTestContext, id: &'static str) -> bool {
        control(cx, id).disabled() == Some(true)
    }

    fn result_count(pane: &Entity<SearchPane>, cx: &VisualTestContext) -> usize {
        pane.read_with(cx, |pane, cx| pane.results_view.read(cx).len())
    }

    /// Every control the pane draws, by its id, with where it is drawn. The
    /// result rows are content, not controls, and are left out.
    fn layout(cx: &mut VisualTestContext) -> Vec<(String, Bounds<Pixels>)> {
        let rows = gpui_kit::ElementId::from("search-result-rows");
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .elements()
                .iter()
                .filter(|element| !element.path().contains(&rows))
                .map(|element| (format!("{:?}", element.path().last()), element.bounds()))
                .collect()
        })
    }

    #[gpui_kit::test]
    fn search_bar_layout_stays_fixed_while_typing(cx: &mut TestAppContext) {
        let (_tmp, pane, cx) = open_pane(cx, "match\nother\n");
        let empty = layout(cx);
        assert!(
            empty.len() >= 9,
            "the bar's controls are observed: {empty:?}"
        );

        cx.update(|window, cx| window.input("mat", cx));
        assert!(
            pane.read_with(cx, |pane, _| pane.running.is_some()),
            "waiting to search"
        );
        assert_eq!(layout(cx), empty, "while searching");

        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(result_count(&pane, cx), 1);
        assert_eq!(layout(cx), empty, "with matches");

        type_and_search(cx, "zzz");
        assert_eq!(result_count(&pane, cx), 0);
        assert_eq!(layout(cx), empty, "with no matches");

        click(cx, "toggle-regex");
        type_and_search(cx, "(");
        assert!(pane.read_with(cx, |pane, _| pane.error.is_some()));
        assert_eq!(layout(cx), empty, "with an invalid pattern");
    }

    #[gpui_kit::test]
    fn every_search_control_has_an_accessible_name(cx: &mut TestAppContext) {
        let (_tmp, _pane, cx) = open_pane(cx, "match\nmatch\n");
        type_and_search(cx, "match");
        let checked = cx.update(crate::test_support::assert_controls_are_named);
        assert!(checked >= 9, "checked {checked} controls");
    }

    #[gpui_kit::test]
    fn copy_all_puts_every_match_on_the_clipboard(cx: &mut TestAppContext) {
        let (_tmp, _pane, cx) = open_pane(cx, "error one\nfine\nerror two\n");
        assert!(is_disabled(cx, "copy-all-results"), "nothing to copy yet");
        type_and_search(cx, "error");
        click(cx, "copy-all-results");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(
            copied
                .as_deref()
                .map(str::lines)
                .map(Iterator::collect::<Vec<_>>),
            Some(vec!["error one", "error two"])
        );
    }

    #[gpui_kit::test]
    fn typing_searches_once_typing_pauses(cx: &mut TestAppContext) {
        let (_tmp, pane, cx) = open_pane(cx, "match\nmatch\nother\n");
        for character in ["m", "a", "t"] {
            cx.update(|window, cx| window.input(character, cx));
            cx.executor().advance_clock(SEARCH_DEBOUNCE / 2);
            cx.run_until_parked();
            assert_eq!(result_count(&pane, cx), 0, "no search while typing");
        }
        cx.executor().advance_clock(SEARCH_DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(result_count(&pane, cx), 2);
        assert_eq!(
            pane.read_with(cx, |pane, _| pane.searched_query.clone()),
            Some("mat".to_owned())
        );
        assert!(!is_disabled(cx, "search-clear"));

        click(cx, "search-clear");
        pane.read_with(cx, |pane, cx| {
            assert!(!pane.has_query(cx));
            assert!(pane.searched_query.is_none());
            assert!(pane.running.is_none(), "clearing cancels the search");
            assert!(pane.results_view.read(cx).is_empty());
        });
        assert!(is_disabled(cx, "search-clear"));
    }

    #[gpui_kit::test]
    fn match_toggles_search_again_and_show_whether_they_are_on(cx: &mut TestAppContext) {
        let (_tmp, pane, cx) = open_pane(cx, "Match\nmatch\nmaxch\n");
        type_and_search(cx, "match");
        assert_eq!(result_count(&pane, cx), 2, "case ignored");
        assert_eq!(control(cx, "toggle-case").checked(), Some(false));

        click(cx, "toggle-case");
        assert_eq!(result_count(&pane, cx), 1, "case matched");
        assert_eq!(control(cx, "toggle-case").checked(), Some(true));
        click(cx, "toggle-case");
        assert_eq!(result_count(&pane, cx), 2);

        pane.update_in(cx, |pane, window, cx| {
            pane.query_input
                .update(cx, |input, cx| input.set_value("ma.ch", window, cx));
            pane.start_search(None, cx);
        });
        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(result_count(&pane, cx), 0, "the dot is literal");
        click(cx, "toggle-regex");
        assert_eq!(result_count(&pane, cx), 3, "the dot matches anything");
        assert_eq!(control(cx, "toggle-regex").checked(), Some(true));
        assert_eq!(
            control(cx, "input-state").label(),
            Some(placeholder_for(true).as_str())
        );
    }

    #[gpui_kit::test]
    fn live_and_tail_toggles_show_their_state(cx: &mut TestAppContext) {
        let (_tmp, pane, cx) = open_pane(cx, "match\n");
        let toggles = |cx: &mut VisualTestContext| {
            (
                control(cx, "toggle-live-search").checked(),
                control(cx, "tail-results").checked(),
            )
        };
        assert_eq!(toggles(cx), (Some(false), Some(false)));
        click(cx, "toggle-live-search");
        assert_eq!(
            toggles(cx),
            (Some(true), Some(false)),
            "turning live search on doesn't tail"
        );
        click(cx, "toggle-live-search");

        click(cx, "tail-results");
        assert_eq!(
            toggles(cx),
            (Some(true), Some(true)),
            "tailing turns live search on"
        );
        click(cx, "tail-results");
        assert_eq!(
            toggles(cx),
            (Some(true), Some(false)),
            "and stopping leaves it on"
        );
        click(cx, "toggle-live-search");
        assert!(!pane.read_with(cx, |pane, _| pane.is_live()));
        assert_eq!(toggles(cx), (Some(false), Some(false)));
        click(cx, "toggle-live-search");
        assert_eq!(
            toggles(cx),
            (Some(true), Some(false)),
            "live search alone doesn't tail"
        );

        click(cx, "tail-results");
        click(cx, "toggle-live-search");
        assert_eq!(
            toggles(cx),
            (Some(false), Some(false)),
            "results can't tail without live search"
        );
    }

    #[gpui_kit::test]
    fn an_invalid_pattern_shows_its_error_and_keeps_the_last_results(cx: &mut TestAppContext) {
        let (_tmp, pane, cx) = open_pane(cx, "match\nmatch\n");
        click(cx, "toggle-regex");
        type_and_search(cx, "match");
        assert_eq!(result_count(&pane, cx), 2);
        assert!(!is_disabled(cx, "search-next"));

        type_and_search(cx, "(");
        let error = pane.read_with(cx, |pane, _| pane.error_text());
        assert!(
            error.as_deref().is_some_and(|error| !error.is_empty()),
            "{error:?}"
        );
        assert_eq!(result_count(&pane, cx), 2, "the last results stay");
        assert!(is_disabled(cx, "search-previous"));
        assert!(is_disabled(cx, "search-next"));
        assert!(!is_disabled(cx, "copy-all-results"));

        cx.update(|window, cx| window.press("backspace", cx));
        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(pane.read_with(cx, |pane, _| pane.error_text()), None);
        assert!(!is_disabled(cx, "search-next"));
    }

    #[test]
    fn live_search_extends_results_when_lines_arrive() {
        let c = cursor(1, 100, false);
        assert_eq!(
            file_change_action(true, true, false, Some(&c), 1, Some(150)),
            FileChangeAction::Extend
        );
        assert_eq!(
            file_change_action(true, true, true, Some(&c), 1, Some(150)),
            FileChangeAction::Defer
        );
        assert_eq!(
            file_change_action(true, true, false, Some(&c), 2, Some(10)),
            FileChangeAction::Rerun
        );
        assert_eq!(
            file_change_action(true, true, false, Some(&cursor(1, 100, true)), 1, Some(150)),
            FileChangeAction::Nothing
        );
        assert_eq!(
            file_change_action(true, false, false, Some(&c), 1, Some(150)),
            FileChangeAction::Nothing
        );
    }

    #[test]
    fn with_live_search_off_results_stay_and_are_marked_out_of_date() {
        let c = cursor(1, 100, false);
        assert_eq!(
            file_change_action(false, true, false, Some(&c), 1, Some(100)),
            FileChangeAction::Nothing
        );
        assert_eq!(
            file_change_action(false, true, false, Some(&c), 1, Some(150)),
            FileChangeAction::MarkOutOfDate
        );
        assert_eq!(
            file_change_action(false, true, false, Some(&c), 2, Some(10)),
            FileChangeAction::MarkOutOfDate
        );
        assert_eq!(
            file_change_action(false, true, true, Some(&c), 1, Some(150)),
            FileChangeAction::Nothing
        );
        let read_ahead = SearchCursor {
            file_len: Some(80),
            ..c
        };
        assert_eq!(
            file_change_action(false, true, false, Some(&read_ahead), 1, Some(100)),
            FileChangeAction::Nothing
        );
    }

    #[test]
    fn following_the_tail_and_live_search_are_independent() {
        let c = cursor(1, 100, false);
        for follow in [false, true] {
            for live in [false, true] {
                assert_eq!(follow_target(follow, 120).is_some(), follow);
                let expected = if live {
                    FileChangeAction::Extend
                } else {
                    FileChangeAction::MarkOutOfDate
                };
                assert_eq!(
                    file_change_action(live, true, false, Some(&c), 1, Some(150)),
                    expected,
                    "follow={follow}"
                );
            }
        }
    }

    #[test]
    fn status_line_puts_errors_first_then_staleness_then_outcome() {
        let err = Some("bad".to_owned());
        assert_eq!(
            StatusLine::new(err, Some("q"), Freshness::OutOfDate, true, 0, false),
            StatusLine::Error("bad".to_owned())
        );
        assert_eq!(
            StatusLine::new(None, None, Freshness::OutOfDate, true, 0, false),
            StatusLine::Scope
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::OutOfDate, true, 4, false),
            StatusLine::OutOfDate
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Paused, true, 4, false),
            StatusLine::LiveOff
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, true, 0, false),
            StatusLine::NoMatches("q".to_owned())
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, false, 0, false),
            StatusLine::Scope
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, true, 50_000, true),
            StatusLine::Limit(50_000)
        );
    }

    #[test]
    fn placeholder_follows_the_regex_toggle() {
        assert_eq!(placeholder_for(false), "Search text");
        assert_eq!(placeholder_for(true), "Search regular expression");
    }

    #[test]
    fn count_is_hidden_without_a_query() {
        assert_eq!(
            CountLabel::new(true, false, 0, None, false),
            CountLabel::None
        );
        assert_eq!(CountLabel::None.text(), None);
    }

    #[test]
    fn count_shows_searching_then_matches() {
        assert_eq!(
            CountLabel::new(false, true, 0, None, false),
            CountLabel::Searching
        );
        let done = CountLabel::new(false, false, 109, None, false);
        assert_eq!(done.text().as_deref(), Some("109 matches"));
    }

    #[test]
    fn count_shows_position_while_navigating() {
        let label = CountLabel::new(false, false, 109, Some(11), false);
        assert_eq!(label.text().as_deref(), Some("12 of 109"));
    }

    #[test]
    fn count_marks_the_result_limit() {
        let label = CountLabel::new(false, false, 50_000, None, true);
        assert!(label.text().is_some_and(|text| text.ends_with("+ matches")));
        assert_eq!(label.tone(), CountTone::Warning);
        let stepping = CountLabel::new(false, false, 50_000, Some(0), true);
        assert!(
            stepping
                .text()
                .is_some_and(|text| text.starts_with("1 of ") && text.ends_with('+'))
        );
    }

    #[test]
    fn count_says_no_matches_when_a_search_finds_nothing() {
        let label = CountLabel::new(false, false, 0, None, false);
        assert_eq!(label, CountLabel::NoMatches);
        assert_eq!(label.text().as_deref(), Some("No matches"));
        assert_eq!(label.tone(), CountTone::Danger);
    }

    #[test]
    fn count_is_hidden_while_the_query_has_an_error() {
        assert_eq!(
            CountLabel::new(true, false, 0, None, false),
            CountLabel::None
        );
        assert_eq!(
            CountLabel::new(true, false, 183, Some(2), false),
            CountLabel::None
        );
    }
}
