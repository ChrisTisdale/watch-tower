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

use crate::commands::actions::{DismissSearch, NextMatch, PreviousMatch};
use crate::commands::registry::SEARCH_PANE_CONTEXT;
use crate::controls::{display_file_name, toggle_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::log_read::LogSearch;
use crate::search::bar::{self, NewMatches, QueryField, SearchScope};
use crate::search::file_search::{Contents, FileChangeAction, SearchCursor, SearchResume, file_change_action};
use crate::search::results::{Appended, OpenResult, ResultFile, SearchResultsView};
use crate::session::file_buffer::FileBufferModel;
use crate::session::log_output_view::{LogOutputView, SearchMatcher};
use crate::state::AppState;
use crate::style::TOOLBAR_HEIGHT;
use crate::theme::desktop::bar_background;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, Focusable as _, SharedString, Task, WeakEntity, Window, div};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, trace, warn};
use watch_tower_config::{MatchOptions, Toggle, error_field};
use watch_tower_localization::{isolate, translate};
use watch_tower_search::{MAX_SEARCH_RESULTS, MAX_SEARCHED_LINE_BYTES, SearchError, SearchProgress, SearchStart};
use watch_tower_tail::{EncodingChoice, LogSource};

pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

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
    let kind = if options.is_regex.is_on() {
        translate!("search-scope-regex")
    } else {
        translate!("search-scope-literal")
    };

    let case = if options.case_sensitive.is_on() {
        translate!("search-scope-case")
    } else {
        translate!("search-scope-ignore-case")
    };

    format!("{kind} · {case}")
}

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

#[must_use]
pub fn pattern_error_text(message: &str, column: Option<usize>) -> String {
    column.map_or_else(
        || message.to_owned(),
        |column| {
            translate!("search-pattern-error-at", {
                "message" => message.to_owned(),
                "position" => column + 1,
            })
        },
    )
}

#[must_use]
pub fn skipped_text_note() -> String {
    translate!("search-skipped-text", { "size" => MAX_SEARCHED_LINE_BYTES / (1024 * 1024) })
}

#[must_use]
pub fn placeholder_for(use_regex: Toggle) -> String {
    if use_regex.is_on() {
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

    #[must_use]
    pub fn text(&self) -> Option<String> {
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

    #[must_use]
    pub const fn tone(&self) -> CountTone {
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
pub enum CountTone {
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
    NotResponding,
    OutOfDate,
    LiveOff,
    SkippedText,
    NoMatches(String),
    Limit(usize),
    Scope,
}

impl StatusLine {
    /// An error wins, then whether the results may be out of date or are
    /// incomplete, then the outcome, then the scope.
    #[must_use]
    pub fn new(
        error: Option<String>,
        searched_query: Option<&str>,
        freshness: Freshness,
        idle: bool,
        count: usize,
        limit_reached: bool,
        skipped_text: bool,
    ) -> Self {
        if let Some(error) = error {
            return Self::Error(error);
        }

        let Some(query) = searched_query else {
            return Self::Scope;
        };

        match freshness {
            Freshness::OutOfDate => Self::OutOfDate,
            _ if skipped_text => Self::SkippedText,
            Freshness::Paused => Self::LiveOff,
            Freshness::Live if idle && count == 0 => Self::NoMatches(query.to_owned()),
            Freshness::Live if limit_reached => Self::Limit(count),
            Freshness::Live => Self::Scope,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllFilesToggled;

#[derive(Debug)]
pub struct SearchPane {
    source: LogSource,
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
    /// The search under way. Dropping it cancels the search.
    running: Option<Task<()>>,
    /// The last search got stuck, and none has read anything since.
    unresponsive: bool,
    cursor: Option<SearchCursor>,
    refresh_pending: bool,
    freshness: Freshness,
    new_matches: NewMatches,
    all_files: Toggle,
}

impl SearchPane {
    pub fn new(
        buffer: &Entity<FileBufferModel>,
        log_view: WeakEntity<LogOutputView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = buffer.read(cx).source().clone();
        let file_name: SharedString = display_file_name(source.path()).into();
        let defaults = AppState::search(cx).clone();

        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder_for(defaults.regex)));
        let file = ResultFile {
            id: buffer.entity_id(),
            source: source.clone(),
            label: file_name.clone(),
            buffer: buffer.downgrade(),
        };

        let results_view = cx.new(|cx| SearchResultsView::new(file, cx));

        debug!(path = %source.path().display(), %defaults, "Creating the search pane");

        cx.subscribe(
            &query_input,
            |this, _, event: &InputEvent, cx| match event {
                // Enter can arrive as typed text too; the field drops it but
                // still reports a change, which must not reset the results.
                InputEvent::Change if this.query_input.read(cx).value() != this.launched_query => {
                    this.unconfirmed = true;
                    this.highlight(cx);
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
            this.highlight(cx);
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
            source,
            file_name,
            buffer: buffer.downgrade(),
            log_view,
            query_input,
            options: MatchOptions {
                is_regex: defaults.regex,
                case_sensitive: Toggle::Off,
            },
            error: None,
            launched_query: String::new(),
            unconfirmed: false,
            searched_query: None,
            results_view,
            search_generation: 0,
            running: None,
            unresponsive: false,
            cursor: None,
            refresh_pending: false,
            freshness: if defaults.live.is_on() {
                Freshness::Live
            } else {
                Freshness::Paused
            },
            new_matches: NewMatches::default(),
            all_files: Toggle::Off,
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
            path = %self.source.path().display(),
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

        let tailing = Toggle::from(results == SavedResults::Tailing);
        self.results_view
            .update(cx, |view, cx| view.set_following(tailing, cx));

        self.start_search(None, cx);
        cx.notify();
    }

    pub fn search_for(&mut self, query: String, options: MatchOptions, window: &mut Window, cx: &mut Context<Self>) {
        let search = SavedSearch {
            query,
            options,
            ..self.saved(cx)
        };

        self.restore(search, window, cx);
    }

    pub fn set_all_files_toggle(&mut self, on: Toggle, cx: &mut Context<Self>) {
        if self.all_files != on {
            self.all_files = on;
            cx.notify();
        }
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.focus_handle(cx).focus(window, cx);
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.freshness.is_live()
    }

    /// Turning live search on searches whatever arrived in the meantime.
    pub fn set_live(&mut self, live: Toggle, cx: &mut Context<Self>) {
        if self.is_live() == live.is_on() {
            return;
        }

        debug!(path = %self.source.path().display(), %live, "Toggled live search");
        if live.is_on() {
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
    pub fn query(&self, cx: &App) -> SharedString {
        self.query_input.read(cx).value()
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

    fn set_regex(&mut self, use_regex: Toggle, window: &mut Window, cx: &mut Context<Self>) {
        self.highlight(cx);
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
        self.set_live(Toggle::from(!self.is_live()), cx);
    }

    #[must_use]
    pub fn is_tailing_results(&self, cx: &App) -> bool {
        self.is_live() && self.results_view.read(cx).is_following()
    }

    /// Tailing turns live search on; stopping leaves it on.
    pub fn toggle_tail_results(&mut self, cx: &mut Context<Self>) {
        let tail = Toggle::from(!self.is_tailing_results(cx));
        debug!(path = %self.source.path().display(), %tail, "Toggled tailing search results");
        self.results_view
            .update(cx, |view, cx| view.set_following(tail, cx));

        if tail.is_on() {
            self.new_matches.clear();
            self.set_live(Toggle::On, cx);
        }

        cx.notify();
    }

    pub fn copy_all_results(&self, window: &Window, cx: &mut Context<Self>) {
        self.results_view
            .update(cx, |results, cx| results.copy_all(window, cx));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        self.highlight(cx);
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

    fn set_case_sensitive(&mut self, case_sensitive: Toggle, cx: &mut Context<Self>) {
        self.highlight(cx);
        self.options.case_sensitive = case_sensitive;
        self.start_search(None, cx);
    }

    fn content_generation(&self, cx: &App) -> u64 {
        self.buffer
            .upgrade()
            .map_or(0, |buffer| buffer.read(cx).content_generation())
    }

    fn encoding(&self, cx: &App) -> EncodingChoice {
        self.buffer
            .upgrade()
            .map_or(EncodingChoice::Detect, |buffer| {
                buffer.read(cx).scanned_encoding_choice()
            })
    }

    fn file_len(&self, cx: &App) -> Option<u64> {
        self.buffer
            .upgrade()
            .and_then(|buffer| buffer.read(cx).file_len())
    }

    fn on_file_changed(&mut self, cx: &mut Context<Self>) {
        let action = file_change_action(
            self.is_live().into(),
            self.has_query(cx),
            self.running.is_some(),
            self.cursor.as_ref(),
            self.encoding(cx),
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
        self.new_matches.clear();
        self.refresh_pending = false;
        if self.freshness == Freshness::OutOfDate {
            self.freshness = Freshness::Paused;
        }

        self.launch(None, delay, cx);
    }

    /// Has the log highlight this search, not the one across files, as it is
    /// being used.
    fn highlight(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.log_view.upgrade() {
            view.update(cx, |view, cx| view.highlight_search(SearchScope::File, cx));
        }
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
        self.running = None;

        if query.is_empty() {
            self.error = None;
            self.unresponsive = false;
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

        let searched = Contents {
            encoding: self.encoding(cx),
            generation: self.content_generation(cx),
            len: self.file_len(cx),
        };

        let start = resume
            .as_ref()
            .map_or(SearchStart::BEGINNING, |resume| resume.start.clone());

        let limit = MAX_SEARCH_RESULTS.saturating_sub(resume.as_ref().map_or(0, |resume| resume.match_count));
        let search = LogSearch {
            source: self.source.clone(),
            encoding: searched.encoding,
            query: query.clone(),
            options: self.options.clone(),
            start,
            limit,
        };

        if resume.is_some() {
            trace!(path = %search.source.path().display(), generation, search.start.byte, "Searching the new lines");
        } else {
            debug!(path = %search.source.path().display(), options = %search.options, generation, "Starting a search");
        }

        self.running = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }

            let responding = this.clone();
            let async_cx = cx.clone();
            let outcome = search
                .run(cx.background_executor().clone(), move |responds| {
                    responding
                        .update(&mut async_cx.clone(), |pane, cx| {
                            pane.set_unresponsive(!responds, cx);
                        })
                        .ok();
                })
                .await;

            let updated = this.update(cx, |pane, cx| {
                if pane.search_generation != generation {
                    trace!(generation, "Ignoring an outdated search outcome");
                    return;
                }

                pane.running = None;
                pane.unresponsive = false;
                pane.apply_outcome(outcome, &query, resume.as_ref(), searched, cx);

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
        }));

        cx.notify();
    }

    fn set_unresponsive(&mut self, unresponsive: bool, cx: &mut Context<Self>) {
        if self.unresponsive != unresponsive {
            self.unresponsive = unresponsive;
            cx.notify();
        }
    }

    /// Whether the search waits for a log that doesn't respond.
    fn is_stuck(&self, cx: &App) -> bool {
        self.running.is_some()
            && (self.unresponsive
                || self
                    .buffer
                    .upgrade()
                    .is_some_and(|buffer| buffer.read(cx).is_unresponsive()))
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
        resume: Option<&SearchResume>,
        searched: Contents,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(progress) => {
                if resume.is_some() {
                    trace!(path = %self.source.path().display(), matches = progress.matches.len(), "Search found new matches");
                } else {
                    debug!(
                        path = %self.source.path().display(),
                        matches = progress.matches.len(),
                        limit_reached = progress.limit_reached,
                        "Search finished"
                    );
                }

                let skipped_before = resume.is_some() && self.skipped_text();
                self.error = None;
                self.searched_query = Some(query.to_owned());
                self.cursor = Some(SearchCursor {
                    encoding: searched.encoding,
                    content_generation: searched.generation,
                    end_byte: progress.end_byte,
                    end_line: progress.end_line,
                    match_count: resume.map_or(0, |resume| resume.match_count) + progress.settled_matches(),
                    limit_reached: progress.limit_reached,
                    skipped_text: progress.skipped_text || skipped_before,
                    file_len: searched.len,
                });

                let file = self.buffer.entity_id();
                if let Some(resume) = resume {
                    let Appended { added, followed } = self.results_view.update(cx, |view, cx| {
                        view.append_matches(file, resume.start.line, progress.matches, cx)
                    });

                    if added > 0 {
                        if followed {
                            self.new_matches.clear();
                        } else {
                            self.new_matches
                                .note(added, |pane: &mut Self| &mut pane.new_matches, cx);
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
                debug!(path = %self.source.path().display(), column, error = %message, "Search pattern isn't a valid regex");
                self.set_error(QueryError::Pattern { message, column }, cx);
            }
            Err(SearchError::Failed { message, kind }) => {
                if kind == Some(std::io::ErrorKind::NotFound) {
                    debug!(path = %self.source.path().display(), error = %message, "Can't search: the file is gone");
                } else {
                    warn!(path = %self.source.path().display(), ?kind, error = %message, "Search failed");
                }

                self.set_error(QueryError::Failed, cx);
            }
        }
    }

    fn skipped_text(&self) -> bool {
        self.cursor
            .as_ref()
            .is_some_and(|cursor| cursor.skipped_text)
    }

    fn error_text(&self) -> Option<String> {
        self.error.as_ref().map(|error| match error {
            QueryError::Pattern { message, column } => pattern_error_text(message, *column),
            QueryError::Failed => translate!("search-error"),
        })
    }

    fn render_query_field(&self, window: &Window, cx: &Context<Self>) -> Input {
        let results = self.results_view.read(cx);
        QueryField {
            scope: SearchScope::File,
            input: &self.query_input,
            count: CountLabel::new(
                !self.has_query(cx) || self.error.is_some(),
                self.running.is_some(),
                results.len(),
                results.current(),
                self.cursor.as_ref().is_some_and(|c| c.limit_reached),
            ),
            searching: self.running.is_some(),
            has_error: self.error.is_some(),
            new_matches: &self.new_matches,
        }
        .render(
            cx.listener(|this, _, window, cx| this.clear(window, cx)),
            window,
            cx,
        )
    }

    fn render_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let scope = SearchScope::File;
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
                bar::regex_toggle(scope, self.options.is_regex, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_regex(window, cx))),
            )
            .child(
                bar::case_toggle(scope, self.options.case_sensitive, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_case_sensitive(cx))),
            )
            .child(
                bar::all_files_toggle(scope, self.all_files, window, cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AllFilesToggled))),
            )
            .child(bar::previous_button(scope, can_step).on_click(cx.listener(|this, _, _, cx| this.step(false, cx))))
            .child(bar::next_button(scope, can_step).on_click(cx.listener(|this, _, _, cx| this.step(true, cx))))
            .child(
                bar::live_toggle(scope, self.is_live().into(), cx)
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
        let warning = ensure_contrast(theme.warning, theme.tab_bar, MIN_TEXT_CONTRAST);
        let status = if self.is_stuck(cx) {
            StatusLine::NotResponding
        } else {
            StatusLine::new(
                self.error_text(),
                self.searched_query.as_deref(),
                self.freshness,
                self.running.is_none(),
                results.len(),
                self.cursor.as_ref().is_some_and(|c| c.limit_reached),
                self.skipped_text(),
            )
        };

        let (text, color) = match status {
            StatusLine::Error(error) => (
                error,
                ensure_contrast(theme.danger, theme.tab_bar, MIN_TEXT_CONTRAST),
            ),
            StatusLine::NotResponding => (
                translate!("search-not-responding", { "file" => isolate(&self.file_name) }),
                warning,
            ),
            StatusLine::OutOfDate => (translate!("search-out-of-date"), warning),
            StatusLine::SkippedText => (skipped_text_note(), warning),
            StatusLine::LiveOff => (translate!("search-live-off"), muted),
            StatusLine::NoMatches(query) => (translate!("search-no-matches", { "query" => query }), muted),
            StatusLine::Limit(count) => (translate!("search-limit-note", { "count" => count }), muted),
            StatusLine::Scope => (self.scope_text(), muted),
        };

        let copy_all = bar::copy_all_button(SearchScope::File, has_matches)
            .on_click(cx.listener(|this, _, window, cx| this.copy_all_results(window, cx)));

        bar::status_row(SearchScope::File, text, color, copy_all, cx)
    }

    fn scope_text(&self) -> String {
        format!(
            "{} · {}",
            translate!("search-scope", { "file" => isolate(&self.file_name) }),
            mode_text(&self.options)
        )
    }
}

impl EventEmitter<AllFilesToggled> for SearchPane {}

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

    use crate::log_read::held;
    use crate::session::log_output_view::follow_target;
    use crate::test_support::{outlast_stall, settle};
    use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{Bounds, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};
    use std::io::Write as _;
    use watch_tower_tail::TextEncoding;
    use watch_tower_tail::log_reads::READS_PER_KIND;

    fn cursor(generation: u64, len: u64, limit_reached: bool) -> SearchCursor {
        SearchCursor {
            encoding: EncodingChoice::Detect,
            content_generation: generation,
            end_byte: len,
            end_line: 10,
            match_count: 3,
            limit_reached,
            skipped_text: false,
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

        cx.simulate_accessibility_activation();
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
            pane.set_live(Toggle::On, cx);
        });

        cx.run_until_parked();
        pane.update(cx, |pane, cx| pane.step(true, cx));
        append_match(cx);
        pane.read_with(cx, |pane, cx| {
            assert_eq!(results(pane, cx), (501, Some(0)));
            assert_eq!(pane.new_matches.count(), 1, "added out of view");
        });

        pane.update(cx, |pane, cx| {
            pane.set_live(Toggle::Off, cx);
            assert!(!pane.is_tailing_results(cx));
            pane.toggle_tail_results(cx);
            assert_eq!(pane.new_matches.count(), 0);
            assert!(pane.is_live() && pane.is_tailing_results(cx));
        });

        cx.run_until_parked();
        for count in [502, 503] {
            append_match(cx);
            pane.read_with(cx, |pane, cx| {
                assert_eq!(results(pane, cx), (count, None));
                assert_eq!(pane.new_matches.count(), 0, "added in view");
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
        assert_eq!(pane.read_with(cx, |pane, _| pane.new_matches.count()), 1);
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
    fn loading_lines_of_an_unchanged_file_starts_no_search(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, format!("panic\n{}", "line\n".repeat(200_000))).expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));

        pane.update_in(cx, |pane, window, cx| {
            pane.set_live(Toggle::On, cx);
            pane.query_input
                .update(cx, |input, cx| input.set_value("panic", window, cx));

            pane.start_search(None, cx);
        });

        let searches = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            pane.read_with(cx, |pane, _| pane.search_generation)
        };

        let before = searches(cx);
        let updates = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = std::rc::Rc::clone(&updates);
        let _subscription = cx.update(|_, cx| cx.observe(&buffer, move |_, _| counted.set(counted.get() + 1)));
        for first in [50_000, 100_000, 150_000] {
            buffer.update(cx, |buffer, cx| {
                buffer.display_lines(first..first + 10, cx);
            });

            assert_eq!(searches(cx), before);
        }

        assert!(updates.get() >= 3, "the lines were loaded");
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open the log");

        std::io::Write::write_all(&mut log, b"more\n").expect("write file");
        assert!(searches(cx) > before, "new lines are searched");
    }

    #[gpui_kit::test]
    fn a_line_still_being_written_is_found_and_listed_once(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "start\npanic: bo").expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));

        pane.update_in(cx, |pane, window, cx| {
            pane.set_live(Toggle::On, cx);
            pane.query_input
                .update(cx, |input, cx| input.set_value("panic", window, cx));

            pane.start_search(None, cx);
        });

        cx.run_until_parked();
        let state = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            pane.read_with(cx, |pane, cx| {
                (pane.results_view.read(cx).shown(), pane.new_matches.count())
            })
        };

        let at = |line: usize| ("app.log".to_owned(), line);
        assert_eq!(state(cx), (vec![at(1)], 0));
        for written in ["start\npanic: boom", "start\npanic: boom\n"] {
            std::fs::write(&path, written).expect("write file");
            assert_eq!(state(cx), (vec![at(1)], 0), "{written:?}");
        }

        std::fs::write(&path, "start\npanic: boom\npanic: again").expect("write file");
        assert_eq!(state(cx), (vec![at(1), at(2)], 1));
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

        cx.simulate_accessibility_activation();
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

        cx.simulate_accessibility_activation();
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

        cx.simulate_accessibility_activation();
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
    fn only_a_running_search_keeps_the_window_redrawing(cx: &mut TestAppContext) {
        fn frames_requested(cx: &mut VisualTestContext) -> usize {
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
                window.simulate_next_frame(cx)
            })
        }

        let (_tmp, pane, cx) = open_pane(cx, "match\nother\n");
        assert_eq!(frames_requested(cx), 0, "before a search");

        cx.update(|window, cx| window.input("mat", cx));
        assert!(pane.read_with(cx, |pane, _| pane.running.is_some()));
        assert!(frames_requested(cx) > 0, "the spinner turns");

        cx.executor().advance_clock(SEARCH_DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(result_count(&pane, cx), 1);
        assert_eq!(frames_requested(cx), 0, "after the search");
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
            Some(placeholder_for(Toggle::On).as_str())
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
            file_change_action(
                Toggle::On,
                true,
                false,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::Extend
        );
        assert_eq!(
            file_change_action(
                Toggle::On,
                true,
                true,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::Defer
        );
        assert_eq!(
            file_change_action(
                Toggle::On,
                true,
                false,
                Some(&c),
                EncodingChoice::Detect,
                2,
                Some(10)
            ),
            FileChangeAction::Rerun
        );
        assert_eq!(
            file_change_action(
                Toggle::On,
                true,
                false,
                Some(&cursor(1, 100, true)),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::Nothing
        );
        assert_eq!(
            file_change_action(
                Toggle::On,
                false,
                false,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::Nothing
        );
    }

    #[test]
    fn live_search_ignores_updates_that_leave_the_file_unchanged() {
        let searched = cursor(1, 100, false);
        let read_ahead = SearchCursor {
            file_len: Some(80),
            ..cursor(1, 100, false)
        };

        for cursor in [searched, read_ahead] {
            let action = |len| {
                file_change_action(
                    Toggle::On,
                    true,
                    false,
                    Some(&cursor),
                    EncodingChoice::Detect,
                    1,
                    Some(len),
                )
            };

            assert_eq!(action(100), FileChangeAction::Nothing);
            assert_eq!(action(101), FileChangeAction::Extend);
        }
    }

    #[test]
    fn choosing_an_encoding_searches_again_even_with_live_search_off() {
        let c = cursor(1, 100, false);
        let chosen = EncodingChoice::Use(TextEncoding::Utf16Le);
        for live in [Toggle::On, Toggle::Off] {
            assert_eq!(
                file_change_action(live, true, false, Some(&c), chosen, 2, Some(100)),
                FileChangeAction::Rerun
            );
            assert_ne!(
                file_change_action(live, true, false, Some(&c), chosen, 1, Some(100)),
                FileChangeAction::Rerun,
                "the text is the same"
            );
        }
    }

    #[test]
    fn with_live_search_off_results_stay_and_are_marked_out_of_date() {
        let c = cursor(1, 100, false);
        assert_eq!(
            file_change_action(
                Toggle::Off,
                true,
                false,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(100)
            ),
            FileChangeAction::Nothing
        );
        assert_eq!(
            file_change_action(
                Toggle::Off,
                true,
                false,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::MarkOutOfDate
        );
        assert_eq!(
            file_change_action(
                Toggle::Off,
                true,
                false,
                Some(&c),
                EncodingChoice::Detect,
                2,
                Some(10)
            ),
            FileChangeAction::MarkOutOfDate
        );
        assert_eq!(
            file_change_action(
                Toggle::Off,
                true,
                true,
                Some(&c),
                EncodingChoice::Detect,
                1,
                Some(150)
            ),
            FileChangeAction::Nothing
        );

        let read_ahead = SearchCursor {
            file_len: Some(80),
            ..c
        };

        assert_eq!(
            file_change_action(
                Toggle::Off,
                true,
                false,
                Some(&read_ahead),
                EncodingChoice::Detect,
                1,
                Some(100)
            ),
            FileChangeAction::Nothing
        );
    }

    #[test]
    fn following_the_tail_and_live_search_are_independent() {
        let c = cursor(1, 100, false);
        for follow in [false, true] {
            for live in [Toggle::Off, Toggle::On] {
                assert_eq!(follow_target(follow, 120).is_some(), follow);
                let expected = if live.is_on() {
                    FileChangeAction::Extend
                } else {
                    FileChangeAction::MarkOutOfDate
                };

                assert_eq!(
                    file_change_action(
                        live,
                        true,
                        false,
                        Some(&c),
                        EncodingChoice::Detect,
                        1,
                        Some(150)
                    ),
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
            StatusLine::new(err, Some("q"), Freshness::OutOfDate, true, 0, false, true),
            StatusLine::Error("bad".to_owned())
        );
        assert_eq!(
            StatusLine::new(None, None, Freshness::OutOfDate, true, 0, false, false),
            StatusLine::Scope
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::OutOfDate, true, 4, false, false),
            StatusLine::OutOfDate
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Paused, true, 4, false, false),
            StatusLine::LiveOff
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, true, 0, false, false),
            StatusLine::NoMatches("q".to_owned())
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, false, 0, false, false),
            StatusLine::Scope
        );
        assert_eq!(
            StatusLine::new(None, Some("q"), Freshness::Live, true, 50_000, true, false),
            StatusLine::Limit(50_000)
        );
        for freshness in [Freshness::Live, Freshness::Paused] {
            assert_eq!(
                StatusLine::new(None, Some("q"), freshness, true, 0, false, true),
                StatusLine::SkippedText
            );
        }
    }

    #[test]
    fn placeholder_follows_the_regex_toggle() {
        assert_eq!(placeholder_for(Toggle::Off), "Search text");
        assert_eq!(placeholder_for(Toggle::On), "Search regular expression");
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

    #[gpui_kit::test]
    fn searches_of_a_log_that_does_not_respond_are_limited_and_explained(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "a\nab\nabc\nabcd\n").expect("write file");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let buffer = cx.new(|cx| FileBufferModel::open(path.clone(), cx));
        let (pane, cx) =
            cx.add_window_view(|window, cx| SearchPane::new(&buffer, WeakEntity::new_invalid(), window, cx));

        settle(cx);
        buffer.update(cx, |buffer, cx| buffer.set_tailing(false, cx));
        settle(cx);
        held::stop_responding(&path);
        for query in ["a", "ab", "abc", "abcd"] {
            pane.update_in(cx, |pane, window, cx| {
                pane.query_input
                    .update(cx, |input, cx| input.set_value(query, window, cx));

                pane.start_search(None, cx);
            });

            settle(cx);
        }

        assert_eq!(held::stuck(&path), READS_PER_KIND);
        assert!(!pane.read_with(cx, SearchPane::is_stuck));
        outlast_stall(cx);
        assert!(pane.read_with(cx, SearchPane::is_stuck));
        assert_eq!(held::stuck(&path), READS_PER_KIND);

        held::respond(&path);
        settle(cx);
        pane.read_with(cx, |pane, cx| {
            assert!(!pane.is_stuck(cx));
            assert!(pane.running.is_none());
            assert_eq!(pane.searched_query.as_deref(), Some("abcd"));
            assert_eq!(pane.results_view.read(cx).len(), 1);
        });
    }
}
