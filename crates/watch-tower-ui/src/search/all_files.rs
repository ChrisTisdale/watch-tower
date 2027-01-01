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

//! The pane that searches every open file of its window.

use crate::commands::actions::{
    CopyAllResults, DismissSearch, FocusSearch, NextMatch, PreviousMatch, ToggleCaseSensitive, ToggleLiveSearch,
    ToggleRegex,
};
use crate::commands::registry::SEARCH_PANE_CONTEXT;
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::bar::{self, NewMatches, QueryField, SearchScope};
use crate::search::file_searches::{FileSearches, MatchesAdded};
use crate::search::pane::{
    AllFilesToggled, CountLabel, SEARCH_DEBOUNCE, SavedResults, SavedSearch, mode_text, pattern_error_text,
    placeholder_for, skipped_text_note,
};
use crate::search::results::{OpenResult, ResultFile, SearchResultsView};
use crate::session::log_output_view::SearchMatcher;
use crate::state::AppState;
use crate::style::TOOLBAR_HEIGHT;
use crate::theme::desktop::bar_background;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Window, div};
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;
use watch_tower_config::{MatchOptions, Toggle};
use watch_tower_localization::{isolate, translate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dismissed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightEvent {
    /// The results are another query's.
    Changed,
    /// The search was used, so it is the one to highlight.
    Used,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    PatternError(String),
    /// These files have stopped responding; the results are the others' so far.
    NotResponding(usize, String),
    /// These files couldn't be searched; the results are the others'.
    SomeFailed(usize, String),
    AllFailed(usize, String),
    OutOfDate(usize),
    SkippedText,
    NoMatches(String),
    Limit(usize),
    LiveOff,
    Matched(usize),
    /// Searching, with nothing found yet.
    Searching,
    /// There is no query.
    Ready,
}

fn joined_names(files: &[SharedString]) -> String {
    files
        .iter()
        .map(|name| isolate(name))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug)]
pub struct AllFilesSearch {
    focus_handle: FocusHandle,
    query_input: Entity<InputState>,
    options: MatchOptions,
    launched_query: String,
    searches: Entity<FileSearches>,
    results_view: Entity<SearchResultsView>,
    new_matches: NewMatches,
    /// What the logs highlight of these results.
    shared_matcher: Option<SearchMatcher>,
}

impl AllFilesSearch {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let defaults = AppState::search(cx).clone();
        debug!(%defaults, "Creating the search across files");
        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder_for(defaults.regex)));
        let results_view = cx.new(|cx| SearchResultsView::across_files(cx));
        let searches = cx.new(|_| FileSearches::new(results_view.clone(), defaults.live));

        cx.subscribe(
            &query_input,
            |this, _, event: &InputEvent, cx| match event {
                // Enter can arrive as typed text too; the field drops it but
                // still reports a change, which must not reset the results.
                InputEvent::Change if this.query_input.read(cx).value() != this.launched_query => {
                    cx.emit(HighlightEvent::Used);
                    this.start_search(Some(SEARCH_DEBOUNCE), cx);
                }
                InputEvent::PressEnter { shift: true, .. } => this.step(false, cx),
                InputEvent::PressEnter { shift: false, .. } => this.submit(cx),
                _ => {}
            },
        )
        .detach();

        cx.observe(&results_view, |this, results, cx| {
            let matcher = results.read(cx).matcher();
            let same = match (matcher, &this.shared_matcher) {
                (Some(now), Some(shared)) => Arc::ptr_eq(now, shared),
                (None, None) => true,
                _ => false,
            };

            if !same {
                this.shared_matcher = matcher.cloned();
                cx.emit(HighlightEvent::Changed);
            }

            cx.notify();
        })
        .detach();

        cx.observe(&searches, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&searches, |this, _, added: &MatchesAdded, cx| {
            this.new_matches
                .note(added.0, |view: &mut Self| &mut view.new_matches, cx);
        })
        .detach();

        cx.subscribe(&results_view, |_, _, result: &OpenResult, cx| {
            cx.emit(HighlightEvent::Used);
            cx.emit(*result);
        })
        .detach();

        // The pane's keys are the query field's.
        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, |this, window, cx| {
            this.focus_input(window, cx);
        })
        .detach();

        Self {
            focus_handle,
            query_input,
            options: MatchOptions {
                is_regex: defaults.regex,
                case_sensitive: Toggle::Off,
            },
            launched_query: String::new(),
            searches,
            results_view,
            new_matches: NewMatches::default(),
            shared_matcher: None,
        }
    }

    pub fn set_files(&self, files: Vec<ResultFile>, cx: &mut Context<Self>) {
        self.searches
            .update(cx, |searches, cx| searches.set_files(files, cx));
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.focus_handle(cx).focus(window, cx);
    }

    #[cfg(test)]
    pub(crate) const fn results_view(&self) -> &Entity<SearchResultsView> {
        &self.results_view
    }

    #[must_use]
    pub const fn shared_matcher(&self) -> Option<&SearchMatcher> {
        self.shared_matcher.as_ref()
    }

    pub fn saved(&self, cx: &App) -> SavedSearch {
        SavedSearch {
            query: self.query_input.read(cx).value().to_string(),
            options: self.options.clone(),
            results: if self.searches.read(cx).is_live() {
                SavedResults::Live
            } else {
                SavedResults::Paused
            },
        }
    }

    /// Takes back a saved search. It runs once the files are known.
    pub fn restore(&mut self, saved: SavedSearch, window: &mut Window, cx: &mut Context<Self>) {
        let live = Toggle::from(saved.results != SavedResults::Paused);
        self.searches
            .update(cx, |searches, cx| searches.set_live(live, cx));

        self.search_for(saved.query.into(), saved.options, window, cx);
    }

    pub fn search_for(
        &mut self,
        query: SharedString,
        options: MatchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Never log the query: it can hold secrets such as tokens.
        debug!(query_len = query.len(), %options, "Taking over a search");
        cx.emit(HighlightEvent::Used);
        let placeholder = placeholder_for(options.is_regex);
        self.options = options;
        self.query_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(query, window, cx);
        });

        self.start_search(None, cx);
    }

    fn has_query(&self, cx: &App) -> bool {
        !self.query_input.read(cx).value().is_empty()
    }

    fn start_search(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.new_matches.clear();
        let query = self.query_input.read(cx).value().to_string();
        self.launched_query.clone_from(&query);
        let options = self.options.clone();
        self.searches.update(cx, |searches, cx| {
            searches.search(query, options, delay, cx);
        });

        cx.notify();
    }

    fn step(&self, forward: bool, cx: &mut Context<Self>) {
        self.results_view
            .update(cx, |view, cx| view.step(forward, cx));
    }

    /// Typing already searched, so Enter only steps, unless the results are
    /// out of date or there are none because no file could be read.
    fn submit(&mut self, cx: &mut Context<Self>) {
        cx.emit(HighlightEvent::Used);
        let searches = self.searches.read(cx);
        let failed = searches.failed_files().len();
        if searches.out_of_date_count() > 0 || (failed > 0 && failed == searches.file_count()) {
            self.start_search(None, cx);
        } else if searches.has_outcome() {
            self.step(true, cx);
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input
            .update(cx, |input, cx| input.set_value("", window, cx));

        self.start_search(None, cx);
        self.focus_input(window, cx);
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_query(cx) {
            self.clear(window, cx);
        }

        cx.emit(Dismissed);
    }

    fn toggle_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(HighlightEvent::Used);
        self.options.is_regex = !self.options.is_regex;
        let placeholder = placeholder_for(self.options.is_regex);
        self.query_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });

        self.start_search(None, cx);
    }

    fn toggle_case_sensitive(&mut self, cx: &mut Context<Self>) {
        cx.emit(HighlightEvent::Used);
        self.options.case_sensitive = !self.options.case_sensitive;
        self.start_search(None, cx);
    }

    fn toggle_live(&self, cx: &mut Context<Self>) {
        self.searches.update(cx, |searches, cx| {
            searches.set_live(!searches.live(), cx);
        });
    }

    fn copy_all_results(&self, window: &Window, cx: &mut Context<Self>) {
        self.results_view
            .update(cx, |results, cx| results.copy_all(window, cx));
    }

    /// Problems come first, then the outcome, then the scope. That live search
    /// is off comes after the outcome, as it is off by default for some.
    fn status(&self, cx: &App) -> Status {
        let searches = self.searches.read(cx);
        if let Some(problem) = searches.problem() {
            return Status::PatternError(pattern_error_text(&problem.message, problem.column));
        }

        if !self.has_query(cx) {
            return Status::Ready;
        }

        if !searches.has_outcome() {
            return Status::Searching;
        }

        let unresponsive = searches.unresponsive_files();
        if !unresponsive.is_empty() {
            return Status::NotResponding(unresponsive.len(), joined_names(&unresponsive));
        }

        let failed = searches.failed_files();
        if !failed.is_empty() {
            let names = joined_names(&failed);
            return if failed.len() == searches.file_count() {
                Status::AllFailed(failed.len(), names)
            } else {
                Status::SomeFailed(failed.len(), names)
            };
        }

        let results = self.results_view.read(cx);
        let out_of_date = searches.out_of_date_count();
        if out_of_date > 0 {
            Status::OutOfDate(out_of_date)
        } else if searches.skipped_text() {
            Status::SkippedText
        } else if results.is_empty() {
            if searches.is_searching() {
                Status::Searching
            } else {
                Status::NoMatches(self.launched_query.clone())
            }
        } else if searches.limit_reached() {
            Status::Limit(results.len())
        } else if searches.is_live() {
            Status::Matched(results.matched_files())
        } else {
            Status::LiveOff
        }
    }

    fn render_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let scope = SearchScope::AllFiles;
        let searches = self.searches.read(cx);
        let results = self.results_view.read(cx);
        let has_error = searches.problem().is_some();
        let searching = searches.is_searching();
        let live = searches.live();
        let can_step = !results.is_empty() && !has_error;
        let query_field = QueryField {
            scope,
            input: &self.query_input,
            count: CountLabel::new(
                !self.has_query(cx) || has_error,
                searching,
                results.len(),
                results.current(),
                searches.limit_reached(),
            ),
            searching,
            has_error,
            new_matches: &self.new_matches,
        }
        .render(
            cx.listener(|this, _, window, cx| this.clear(window, cx)),
            window,
            cx,
        );

        h_flex()
            .bg(bar_background(cx))
            .w_full()
            .h(TOOLBAR_HEIGHT)
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .child(div().flex_1().min_w_0().mr_1().child(query_field))
            .child(
                bar::regex_toggle(scope, self.options.is_regex, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_regex(window, cx))),
            )
            .child(
                bar::case_toggle(scope, self.options.case_sensitive, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_case_sensitive(cx))),
            )
            .child(
                bar::all_files_toggle(scope, Toggle::On, window, cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AllFilesToggled))),
            )
            .child(bar::previous_button(scope, can_step).on_click(cx.listener(|this, _, _, cx| this.step(false, cx))))
            .child(bar::next_button(scope, can_step).on_click(cx.listener(|this, _, _, cx| this.step(true, cx))))
            .child(bar::live_toggle(scope, live, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_live(cx))))
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.tab_bar, MIN_TEXT_CONTRAST);
        let warning = ensure_contrast(theme.warning, theme.tab_bar, MIN_TEXT_CONTRAST);
        let danger = ensure_contrast(theme.danger, theme.tab_bar, MIN_TEXT_CONTRAST);
        let files = self.searches.read(cx).file_count();
        let (text, color) = match self.status(cx) {
            Status::PatternError(error) => (error, danger),
            Status::NotResponding(count, names) => (
                translate!("search-files-not-responding", { "count" => count, "files" => names }),
                warning,
            ),
            Status::SomeFailed(count, names) => (
                translate!("search-files-failed", { "count" => count, "files" => names }),
                warning,
            ),
            Status::AllFailed(count, names) => (
                translate!("search-files-failed", { "count" => count, "files" => names }),
                danger,
            ),
            Status::OutOfDate(count) => (
                translate!("search-out-of-date-files", { "count" => count }),
                warning,
            ),
            Status::SkippedText => (skipped_text_note(), warning),
            Status::NoMatches(query) => (
                translate!("search-no-matches-files", { "query" => query, "count" => files }),
                muted,
            ),
            Status::Limit(count) => (
                translate!("search-limit-note-files", { "count" => count }),
                muted,
            ),
            Status::LiveOff => (translate!("search-live-off"), muted),
            Status::Matched(matched) => (
                format!(
                    "{} · {}",
                    translate!("search-files-matched", { "matched" => matched, "count" => files }),
                    mode_text(&self.options)
                ),
                muted,
            ),
            Status::Searching => (
                format!(
                    "{} · {}",
                    translate!("search-scope-files", { "count" => files }),
                    mode_text(&self.options)
                ),
                muted,
            ),
            Status::Ready => (
                format!(
                    "{} · {}",
                    translate!("search-ready-files", { "count" => files }),
                    mode_text(&self.options)
                ),
                muted,
            ),
        };

        let has_matches = !self.results_view.read(cx).is_empty();
        let copy_all = bar::copy_all_button(SearchScope::AllFiles, has_matches)
            .on_click(cx.listener(|this, _, window, cx| this.copy_all_results(window, cx)));

        bar::status_row(SearchScope::AllFiles, text, color, copy_all, cx)
    }
}

impl EventEmitter<OpenResult> for AllFilesSearch {}

impl EventEmitter<Dismissed> for AllFilesSearch {}

impl EventEmitter<AllFilesToggled> for AllFilesSearch {}

impl EventEmitter<HighlightEvent> for AllFilesSearch {}

impl Focusable for AllFilesSearch {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AllFilesSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("all-files-search")
            .key_context(SEARCH_PANE_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &DismissSearch, window, cx| this.dismiss(window, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.focus_input(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleRegex, window, cx| this.toggle_regex(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleCaseSensitive, _, cx| this.toggle_case_sensitive(cx)))
            .on_action(cx.listener(|this, _: &ToggleLiveSearch, _, cx| this.toggle_live(cx)))
            .on_action(cx.listener(|this, _: &CopyAllResults, window, cx| this.copy_all_results(window, cx)))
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
    use crate::session::file_buffer::FileBufferModel;
    use crate::session::text_editor::stand_in;
    use crate::test_support::{choose_item, outlast_stall, right_click, settle};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::io::Write as _;
    use std::path::Path;

    type Buffers = Vec<Entity<FileBufferModel>>;

    fn result_files(buffers: &Buffers, cx: &App) -> Vec<ResultFile> {
        buffers
            .iter()
            .map(|buffer| {
                let source = buffer.read(cx).source().clone();
                ResultFile {
                    id: buffer.entity_id(),
                    label: crate::controls::display_file_name(source.path()).into(),
                    source,
                    buffer: buffer.downgrade(),
                }
            })
            .collect()
    }

    /// Shows the search over a file for each name, with its content if it is
    /// to exist, and types `query`.
    fn open<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        files: &[(&str, Option<&str>)],
        query: &str,
    ) -> (Entity<AllFilesSearch>, Buffers, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(dir));
        });

        let (view, cx) = cx.add_window_view(AllFilesSearch::new);
        cx.simulate_accessibility_activation();
        let buffers: Buffers = files
            .iter()
            .map(|(name, content)| {
                let path = dir.join(name);
                if let Some(content) = content {
                    std::fs::write(&path, content).expect("write the log");
                }

                cx.new(|cx| FileBufferModel::open(path, cx))
            })
            .collect();

        view.update_in(cx, |view, window, cx| {
            view.set_files(result_files(&buffers, cx), cx);
            view.focus_input(window, cx);
        });

        settle(cx);
        cx.update(|window, cx| window.input(query, cx));
        settle(cx);
        (view, buffers, cx)
    }

    fn shown(view: &Entity<AllFilesSearch>, cx: &VisualTestContext) -> Vec<(String, usize)> {
        view.read_with(cx, |view, cx| view.results_view.read(cx).shown())
    }

    fn rows(rows: &[(&str, usize)]) -> Vec<(String, usize)> {
        rows.iter()
            .map(|(name, line)| ((*name).to_owned(), *line))
            .collect()
    }

    fn append(path: &Path, text: &str, cx: &VisualTestContext) {
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .expect("append to the log");

        settle(cx);
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let id = SearchScope::AllFiles.id(id);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        });

        settle(cx);
    }

    fn status(view: &Entity<AllFilesSearch>, cx: &VisualTestContext) -> Status {
        view.read_with(cx, AllFilesSearch::status)
    }

    const LOGS: [(&str, Option<&str>); 3] = [
        ("a.log", Some("fine\nerror 1\n")),
        ("b.log", Some("error 2\nfine\nError 3\n")),
        ("c.log", Some("fine\n")),
    ];

    #[gpui_kit::test]
    fn typing_searches_every_file_in_tab_order(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        assert_eq!(
            shown(&view, cx),
            rows(&[("a.log", 1), ("b.log", 0), ("b.log", 2)])
        );
        assert_eq!(
            view.read_with(cx, |view, cx| view.results_view.read(cx).matched_files()),
            2
        );

        click(cx, "toggle-case");
        assert_eq!(shown(&view, cx), rows(&[("a.log", 1), ("b.log", 0)]));

        let reversed: Buffers = buffers.iter().rev().cloned().collect();
        view.update(cx, |view, cx| {
            view.set_files(result_files(&reversed, cx), cx);
        });

        assert_eq!(
            shown(&view, cx),
            rows(&[("b.log", 0), ("a.log", 1)]),
            "moving a tab moves its matches at once"
        );

        cx.update(|window, cx| window.input(" 1", cx));
        settle(cx);
        assert_eq!(shown(&view, cx), rows(&[("a.log", 1)]));
        click(cx, "search-clear");
        assert_eq!(shown(&view, cx), rows(&[]));
        assert_eq!(status(&view, cx), Status::Ready);
    }

    #[gpui_kit::test]
    fn the_status_says_searching_only_while_it_is(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "");
        assert_eq!(status(&view, cx), Status::Ready);
        cx.update(|window, cx| window.input("error", cx));
        assert_eq!(status(&view, cx), Status::Searching);
        settle(cx);
        assert_ne!(status(&view, cx), Status::Searching);
    }

    fn nodes_with_role<'a>(tree: &'a serde_json::Value, role: &str) -> Vec<&'a serde_json::Value> {
        let own = tree
            .get("role")
            .is_some_and(|found| found == role)
            .then_some(tree);

        let children: Vec<&serde_json::Value> = match tree {
            serde_json::Value::Object(fields) => fields.values().collect(),
            serde_json::Value::Array(items) => items.iter().collect(),
            _ => Vec::new(),
        };

        own.into_iter()
            .chain(
                children
                    .into_iter()
                    .flat_map(|child| nodes_with_role(child, role)),
            )
            .collect()
    }

    #[gpui_kit::test]
    fn assistive_technology_can_choose_every_result(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        let tree = cx.update(|window, cx| {
            window.render_frame(cx);
            window.debug_a11y_tree_json()
        });

        let tree: serde_json::Value = serde_json::from_str(&tree.expect("a tree is built")).expect("the tree is JSON");
        let results = nodes_with_role(&tree, "ListBoxOption");
        assert_eq!(results.len(), 3);
        for result in results {
            assert_eq!(
                result.get("on_action"),
                Some(&serde_json::json!(["Click"])),
                "{result}"
            );
        }
    }

    #[gpui_kit::test]
    fn results_stay_until_the_next_are_found(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        cx.update(|window, cx| window.input(" 2", cx));
        assert_eq!(shown(&view, cx).len(), 3, "not searched yet");
        assert!(view.read_with(cx, |view, cx| view.searches.read(cx).is_searching()));
        settle(cx);
        assert_eq!(shown(&view, cx), rows(&[("b.log", 0)]));

        click(cx, "toggle-regex");
        cx.update(|window, cx| window.input("(", cx));
        settle(cx);
        assert!(matches!(status(&view, cx), Status::PatternError(_)));
        assert_eq!(shown(&view, cx).len(), 1, "the last results stay");
        // A tab opening or closing doesn't hide the error.
        view.update(cx, |view, cx| view.set_files(Vec::new(), cx));
        settle(cx);
        assert!(matches!(status(&view, cx), Status::PatternError(_)));
    }

    #[gpui_kit::test]
    fn live_search_adds_new_lines_and_keeps_the_chosen_match(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        if !view.read_with(cx, |view, cx| view.searches.read(cx).is_live()) {
            click(cx, "toggle-live-search");
        }

        view.update(cx, |view, cx| view.step(false, cx));
        append(&tmp.path().join("a.log"), "error 4\nfine\n", cx);
        assert_eq!(
            shown(&view, cx),
            rows(&[("a.log", 1), ("a.log", 2), ("b.log", 0), ("b.log", 2)])
        );

        let current = view.read_with(cx, |view, cx| view.results_view.read(cx).current());
        assert_eq!(current, Some(3), "still on the last match");

        // A file replaced by a shorter one is searched again.
        std::fs::write(tmp.path().join("b.log"), "error\n").expect("write the log");
        settle(cx);
        assert_eq!(
            shown(&view, cx),
            rows(&[("a.log", 1), ("a.log", 2), ("b.log", 0)])
        );
    }

    #[gpui_kit::test]
    fn with_live_search_off_changed_files_are_counted_until_enter(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, mut buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        if view.read_with(cx, |view, cx| view.searches.read(cx).is_live()) {
            click(cx, "toggle-live-search");
        }

        assert_eq!(status(&view, cx), Status::LiveOff);
        append(&tmp.path().join("c.log"), "error 5\n", cx);
        assert_eq!(status(&view, cx), Status::OutOfDate(1));
        assert_eq!(shown(&view, cx).len(), 3);

        let path = tmp.path().join("d.log");
        std::fs::write(&path, "error 6\n").expect("write the log");
        buffers.push(cx.new(|cx| FileBufferModel::open(path, cx)));
        view.update(cx, |view, cx| {
            view.set_files(result_files(&buffers, cx), cx);
        });

        settle(cx);
        assert_eq!(
            shown(&view, cx).last(),
            Some(&("d.log".to_owned(), 0)),
            "a newly opened file is searched"
        );

        view.update_in(cx, |view, window, cx| view.focus_input(window, cx));
        cx.update(|window, cx| window.press("enter", cx));
        settle(cx);
        assert_eq!(status(&view, cx), Status::LiveOff);
        assert_eq!(shown(&view, cx).len(), 5);
    }

    #[gpui_kit::test]
    fn an_unreadable_file_is_named_and_the_others_are_searched(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let files = [("a.log", Some("error\n")), ("gone.log", None)];
        let (view, mut buffers, cx) = open(cx, tmp.path(), &files, "error");
        assert_eq!(shown(&view, cx), rows(&[("a.log", 0)]));
        assert_eq!(
            status(&view, cx),
            Status::SomeFailed(1, isolate("gone.log"))
        );

        cx.update(|window, cx| window.press("enter", cx));
        let current = view.read_with(cx, |view, cx| view.results_view.read(cx).current());
        assert_eq!(current, Some(0), "Enter steps through the others");

        buffers.remove(0);
        view.update(cx, |view, cx| {
            view.set_files(result_files(&buffers, cx), cx);
        });

        settle(cx);
        assert_eq!(status(&view, cx), Status::AllFailed(1, isolate("gone.log")));
    }

    #[gpui_kit::test]
    fn the_controls_stay_in_place_while_typing(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        let bounds = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                [
                    "toggle-regex",
                    "toggle-case",
                    "search-previous",
                    "search-next",
                    "toggle-live-search",
                    "copy-all-results",
                ]
                .map(|id| window.find(SearchScope::AllFiles.id(id)).bounds())
            })
        };

        let found = bounds(cx);
        for typed in [" 2", " nothing"] {
            cx.update(|window, cx| window.input(typed, cx));
            assert_eq!(bounds(cx), found, "while waiting");
            settle(cx);
            assert_eq!(bounds(cx), found, "once searched");
        }

        cx.update(crate::test_support::assert_controls_are_named);
        let tail = cx.update(|window, _| window.try_find("tail-results").is_some());
        assert!(!tail, "results across files don't follow the newest");
    }

    #[gpui_kit::test]
    fn copied_results_say_which_file_and_line_they_are_from(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        let copied = |cx: &VisualTestContext| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        };

        click(cx, "copy-all-results");
        assert_eq!(
            copied(cx),
            "a.log:2: error 1\nb.log:1: error 2\nb.log:3: Error 3"
        );

        view.update_in(cx, |view, window, cx| {
            view.step(false, cx);
            view.results_view
                .update(cx, |results, cx| results.copy_selection(window, cx));
        });

        settle(cx);
        assert_eq!(copied(cx), "b.log:3: Error 3");
    }

    #[gpui_kit::test]
    fn the_menu_acts_on_the_file_of_the_result_it_is_opened_on(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error");
        cx.update(|_, cx| stand_in::install(None, cx));
        view.update(cx, |view, cx| view.step(true, cx));
        right_click(cx, ("search-file-row", 1_usize));
        choose_item(cx, "Open in Text Editor");
        assert_eq!(
            cx.update(|_, cx| stand_in::opened(cx)),
            [(tmp.path().join("b.log"), String::new())]
        );

        right_click(cx, ("search-file-row", 2_usize));
        choose_item(cx, "Select All");
        right_click(cx, ("search-file-row", 0_usize));
        choose_item(cx, "Open in Text Editor");
        let opened = cx.update(|_, cx| stand_in::opened(cx));
        assert_eq!(
            opened.last(),
            Some(&(tmp.path().join("a.log"), String::new())),
            "the row clicked, not another selected one"
        );

        view.update(cx, |view, cx| view.step(false, cx));
        right_click(cx, ("search-file-row", 2_usize));
        choose_item(cx, "Copy");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("b.log:3: Error 3".to_owned())
        );
    }

    #[gpui_kit::test]
    fn files_that_do_not_respond_keep_no_others_from_being_searched(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let names: Vec<String> = (0..12).map(|ix| format!("{ix:02}.log")).collect();
        let files: Vec<_> = names
            .iter()
            .map(|name| (name.as_str(), Some("error\n")))
            .collect();

        let (view, _buffers, cx) = open(cx, tmp.path(), &files, "");
        let (dead, healthy) = names.split_at(10);
        for name in dead {
            held::stop_responding(&tmp.path().join(name));
        }

        cx.update(|window, cx| window.input("err", cx));
        outlast_stall(cx);
        outlast_stall(cx);
        let found = |names: &[String]| -> Vec<_> { names.iter().map(|name| (name.clone(), 0)).collect() };
        assert_eq!(shown(&view, cx), found(healthy));
        assert!(matches!(status(&view, cx), Status::NotResponding(10, _)));
        assert!(!view.read_with(cx, |view, cx| view.searches.read(cx).is_searching()));

        cx.update(|window, cx| window.input("or", cx));
        settle(cx);
        assert_eq!(shown(&view, cx), found(healthy));
        assert!(
            matches!(status(&view, cx), Status::NotResponding(10, _)),
            "it is known from the last search"
        );

        for name in dead {
            held::respond(&tmp.path().join(name));
        }

        settle(cx);
        settle(cx);
        assert_eq!(shown(&view, cx), found(&names));
        assert_eq!(status(&view, cx), Status::LiveOff);
    }

    #[gpui_kit::test]
    fn no_matches_in_the_others_is_shown_while_a_file_does_not_respond(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (view, _buffers, cx) = open(cx, tmp.path(), &LOGS, "error 1");
        assert_eq!(shown(&view, cx), rows(&[("a.log", 1)]));
        held::stop_responding(&tmp.path().join("b.log"));
        cx.update(|window, cx| window.input("x", cx));
        outlast_stall(cx);
        assert_eq!(shown(&view, cx), rows(&[]), "not the last query's");
        assert!(matches!(status(&view, cx), Status::NotResponding(1, _)));
        held::respond(&tmp.path().join("b.log"));
        settle(cx);
        settle(cx);
        assert_eq!(status(&view, cx), Status::NoMatches("error 1x".to_owned()));
    }
}
