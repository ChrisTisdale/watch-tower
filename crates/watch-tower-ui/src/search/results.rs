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

use crate::commands::actions::{
    CopyAllResults, CopySelection, ExtendSelectionDown, ExtendSelectionPageDown, ExtendSelectionPageUp,
    ExtendSelectionUp, OpenInTextEditor, OpenSelectedResult, ScrollLeft, ScrollRight, SelectAllRows, SelectFirstRow,
    SelectLastRow, SelectNextPage, SelectNextRow, SelectPreviousPage, SelectPreviousRow, ShowRowMenu,
};
use crate::commands::registry::SEARCH_RESULTS_CONTEXT;
use crate::controls::{display_path, focus_outline, middle_ellipsis};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::log_read::read_in_slot;
use crate::session::clipboard::finish_copy;
use crate::session::file_buffer::FileBufferModel;
use crate::session::line_gutter::{GutterColors, gutter_width};
use crate::session::line_render::shown_text;
use crate::session::log_output_view::{
    FollowChange, SearchMatcher, UserScrollbar, follow_after_user_scroll, search_ranges, shows_end,
};
use crate::session::log_row::{
    HorizontalScroll, ROW_GROUP, RestrictScrollAxis as _, RowAccess, RowContext, RowSpec, is_measure_pass, list_option,
    render_row,
};
use crate::session::row_menu::{RowMenu, keyboard_menu_position, menu_command, open_menu_at, uniform_rows};
use crate::session::row_selection::{Movement, RowMove, RowSelection, moved_row};
use crate::session::text_editor;
use crate::state::AppState;
use crate::style::{ContentMetrics, NARROW_WINDOW_WIDTH, whole_rows};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, ShowContextMenu};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Div, Entity, EntityId, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, MouseButton, MouseDownEvent,
    Pixels, Role, ScrollEvent, ScrollStrategy, SharedString, Stateful, Task, TestSupportExt as _, UniformList,
    UniformListScrollHandle, WeakEntity, Window, div, point, px, uniform_list,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use tracing::{debug, trace};
use watch_tower_config::{Toggle, error_field};
use watch_tower_localization::{format_line_number, isolate, translate};
use watch_tower_search::{MAX_MATCH_TEXT_BYTES, SearchMatch, matches_per_file, share_match_text};
use watch_tower_tail::{LineCopy, LineCopyError, LogSource, MAX_COPY_BYTES, ReadControl, ReadKind};

/// How much of a file's name its rows have room for.
const FILE_NAME_CHARS: usize = 20;
const NARROW_FILE_NAME_CHARS: usize = 12;
const FILE_NAME_PADDING: f32 = 17.0;

#[derive(Debug, Clone)]
pub struct ResultFile {
    /// Identifies the file while it is open, whatever its path or place among
    /// the tabs.
    pub id: EntityId,
    pub source: LogSource,
    /// Its name as shown beside its matches when several files are listed.
    pub label: SharedString,
    pub buffer: WeakEntity<FileBufferModel>,
}

/// A file's rows, which follow those of the file before it.
#[derive(Debug)]
struct FileResults {
    file: ResultFile,
    first_row: usize,
    matches: Vec<SearchMatch>,
}

impl FileResults {
    const fn rows(&self) -> Range<usize> {
        self.first_row..self.first_row + self.matches.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenResult {
    pub file: EntityId,
    pub line_index: usize,
}

/// What [`SearchResultsView::append_matches`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    /// How many more matches there are.
    pub added: usize,
    /// Whether the newest match was kept in view.
    pub followed: bool,
}

#[derive(Debug)]
pub struct SearchResultsView {
    files: Vec<FileResults>,
    names_files: bool,
    /// The height of the rows last drawn, to keep them in place when others
    /// are added above.
    row_height: Pixels,
    matcher: Option<SearchMatcher>,
    scroll_handle: UniformListScrollHandle,
    h_scroll: HorizontalScroll,
    focus_handle: FocusHandle,
    menu: RowMenu,
    /// The row right-clicked, until its menu is built.
    menu_row: Option<usize>,
    selection: RowSelection,
    follow: Follow,
    scrollbar_moved: Rc<Cell<bool>>,
    stale: bool,
    copy_task: Option<Task<()>>,
}

impl SearchResultsView {
    pub fn new(file: ResultFile, cx: &Context<Self>) -> Self {
        let results = FileResults {
            file,
            first_row: 0,
            matches: Vec::new(),
        };

        Self {
            files: vec![results],
            names_files: false,
            ..Self::across_files(cx)
        }
    }

    pub fn across_files(cx: &Context<Self>) -> Self {
        trace!("Created a search results list");
        Self {
            files: Vec::new(),
            names_files: true,
            row_height: px(0.0),
            matcher: None,
            scroll_handle: UniformListScrollHandle::new(),
            h_scroll: HorizontalScroll::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            menu: RowMenu::default(),
            menu_row: None,
            selection: RowSelection::default(),
            // Tailing the results is its own choice, so it starts off even
            // when live search is on.
            follow: Follow::Off,
            scrollbar_moved: Rc::default(),
            stale: false,
            copy_task: None,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.files.last().map_or(0, |results| results.rows().end)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub const fn matcher(&self) -> Option<&SearchMatcher> {
        self.matcher.as_ref()
    }

    #[must_use]
    pub fn matched_files(&self) -> usize {
        self.files
            .iter()
            .filter(|results| !results.matches.is_empty())
            .count()
    }

    #[cfg(test)]
    pub(crate) fn shown(&self) -> Vec<(String, usize)> {
        (0..self.len())
            .filter_map(|row| self.row(row))
            .map(|(results, found)| (results.file.label.to_string(), found.line_index))
            .collect()
    }

    fn row(&self, row_ix: usize) -> Option<(&FileResults, &SearchMatch)> {
        let ix = self
            .files
            .partition_point(|results| results.rows().end <= row_ix);

        let results = self.files.get(ix)?;
        let found = results.matches.get(row_ix - results.first_row)?;
        Some((results, found))
    }

    fn limit_text(&mut self) {
        share_match_text(
            self.files.iter_mut().map(|results| &mut results.matches),
            MAX_MATCH_TEXT_BYTES,
        );
    }

    /// Changes the matches, and keeps the selection and what is in view on the
    /// same matches. Matches may only be added or removed at a file's end.
    fn rearrange(&mut self, change: impl FnOnce(&mut Vec<FileResults>)) {
        let before: HashMap<EntityId, Range<usize>> = self
            .files
            .iter()
            .map(|results| (results.file.id, results.rows()))
            .collect();

        change(&mut self.files);
        let mut first_row = 0;
        for results in &mut self.files {
            results.first_row = first_row;
            first_row += results.matches.len();
        }

        let moves: Vec<RowMove> = self
            .files
            .iter()
            .filter_map(|results| {
                let was = before.get(&results.file.id)?;
                let kept = was.len().min(results.matches.len());
                Some(RowMove {
                    from: was.start..was.start + kept,
                    to: results.first_row,
                })
            })
            .collect();

        self.keep_in_view(&moves);
        self.selection.rearrange(&moves);
    }

    /// Scrolls by as much as the rows in view moved. A list at its top stays
    /// there, showing what was added, unless a row is selected.
    fn keep_in_view(&self, moves: &[RowMove]) {
        let mut state = self.scroll_handle.0.borrow_mut();
        if let Some(scroll) = &mut state.deferred_scroll_to_item
            && let Some(row) = moved_row(moves, scroll.item_index)
        {
            scroll.item_index = row;
        }

        let offset = state.base_handle.offset();
        let at_top = offset.y >= px(0.0);
        if self.row_height <= px(0.0) || (at_top && self.selection.cursor.is_none()) {
            return;
        }

        let top = whole_rows(-offset.y, self.row_height);
        let Some(rows) = moves
            .iter()
            .filter(|rows| rows.from.end > top && !rows.from.is_empty())
            .min_by_key(|rows| rows.from.start)
        else {
            return;
        };

        let (from, to) = (rows.from.start, rows.to);
        let shift = self.row_height * to - self.row_height * from;
        if shift != px(0.0) {
            state
                .base_handle
                .set_offset(point(offset.x, (offset.y - shift).min(px(0.0))));
        }
    }

    #[must_use]
    pub const fn current(&self) -> Option<usize> {
        self.selection.cursor
    }

    /// Dims the results, as left over from an earlier query.
    pub fn set_stale(&mut self, stale: bool, cx: &mut Context<Self>) {
        if self.stale != stale {
            self.stale = stale;
            cx.notify();
        }
    }

    /// Replaces the results with those of a new search. Files not in `found`
    /// have none.
    pub fn set_matches(
        &mut self,
        found: impl IntoIterator<Item = (EntityId, Vec<SearchMatch>)>,
        query_matcher: Option<SearchMatcher>,
        cx: &mut Context<Self>,
    ) {
        for results in &mut self.files {
            results.matches.clear();
        }

        // Nothing carries over, so nothing is to be kept in place.
        self.selection.clear();
        self.rearrange(|files| {
            for (id, matches) in found {
                if let Some(results) = files.iter_mut().find(|results| results.file.id == id) {
                    results.matches = matches;
                }
            }
        });

        self.limit_text();
        self.matcher = query_matcher;
        self.stale = false;
        if self.follow != Follow::Off {
            self.follow = Follow::On;
        }

        self.h_scroll.reset();
        if self.names_files {
            // The end of the list is only the newest line of the last file.
            self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        } else {
            self.scroll_to_newest();
        }

        cx.notify();
    }

    /// Lists these files' matches, in this order. Files already listed keep
    /// their matches.
    pub fn set_files(&mut self, files: Vec<ResultFile>, cx: &mut Context<Self>) {
        self.rearrange(|listed| {
            let mut before = std::mem::take(listed);
            *listed = files
                .into_iter()
                .map(|file| {
                    let matches = before
                        .iter_mut()
                        .find(|results| results.file.id == file.id)
                        .map_or_default(|results| std::mem::take(&mut results.matches));

                    FileResults {
                        file,
                        first_row: 0,
                        matches,
                    }
                })
                .collect();
        });

        cx.notify();
    }

    pub fn replace_matches(&mut self, file: EntityId, matches: Vec<SearchMatch>, cx: &mut Context<Self>) {
        self.rearrange(|files| {
            if let Some(results) = files.iter_mut().find(|results| results.file.id == file) {
                results.matches = matches;
            }
        });

        self.limit_text();
        cx.notify();
    }

    /// Keeps at most `total` matches, shared between the files. Returns the
    /// files that lost some.
    pub fn share_limit(&mut self, total: usize, cx: &mut Context<Self>) -> Vec<EntityId> {
        let counts = self.files.iter().map(|results| results.matches.len());
        let Some(limit) = matches_per_file(counts, total) else {
            return Vec::new();
        };

        let mut cut = Vec::new();
        self.rearrange(|files| {
            for results in files {
                if results.matches.len() > limit {
                    results.matches.truncate(limit);
                    cut.push(results.file.id);
                }
            }
        });

        debug!(
            limit,
            files = cut.len(),
            "Shortened the results of files with many matches"
        );

        cx.notify();
        cut
    }

    /// Adds the matches of a search resumed at `from_line`, in place of those
    /// listed from that line on. Keeps the newest match in view while
    /// following, so reading older results isn't interrupted.
    pub fn append_matches(
        &mut self,
        file: EntityId,
        from_line: usize,
        matches: Vec<SearchMatch>,
        cx: &mut Context<Self>,
    ) -> Appended {
        let followed = self.is_following();
        let unchanged = Appended { added: 0, followed };
        let Some(results) = self.files.iter().find(|results| results.file.id == file) else {
            return unchanged;
        };

        let kept = results
            .matches
            .partition_point(|found| found.line_index < from_line);

        let replaced = &results.matches[kept..];
        if replaced == matches {
            return unchanged;
        }

        let added = matches.len().saturating_sub(replaced.len());
        trace!(added, "Adding new search results");
        self.rearrange(|files| {
            if let Some(results) = files.iter_mut().find(|results| results.file.id == file) {
                results.matches.truncate(kept);
                results.matches.extend(matches);
            }
        });

        self.limit_text();
        if followed {
            self.scroll_to_newest();
        }

        cx.notify();
        Appended { added, followed }
    }

    #[must_use]
    pub const fn is_following(&self) -> bool {
        matches!(self.follow, Follow::On)
    }

    pub fn set_following(&mut self, following: Toggle, cx: &mut Context<Self>) {
        debug!(%following, "Setting whether search results are followed");
        if following.is_on() {
            self.follow = Follow::On;
            self.selection.clear();
            self.scroll_to_newest();
        } else {
            self.follow = Follow::Off;
        }

        cx.notify();
    }

    fn scroll_to_newest(&self) {
        if let Some(last) = self.len().checked_sub(1) {
            self.scroll_handle
                .scroll_to_item(last, ScrollStrategy::Bottom);
        }
    }

    pub fn copy_selection(&mut self, window: &Window, cx: &Context<Self>) {
        if self.selection.is_empty() {
            debug!("No search results selected to copy");
            return;
        }

        let rows: Vec<usize> = self.selection.rows().iter().collect();
        self.copy_rows(rows, window, cx);
    }

    pub fn copy_all(&mut self, window: &Window, cx: &Context<Self>) {
        if self.is_empty() {
            debug!("No search results to copy");
            return;
        }

        self.copy_rows((0..self.len()).collect(), window, cx);
    }

    /// A line shown cut short is read whole from its file, as copying from
    /// the log does.
    fn copy_rows(&mut self, rows: Vec<usize>, window: &Window, cx: &Context<Self>) {
        let lines = rows.len();
        let mut copies: Vec<(&ResultFile, Vec<CopyPiece>)> = Vec::new();
        for (FileResults { file, .. }, found) in rows.into_iter().filter_map(|ix| self.row(ix)) {
            let piece = CopyPiece {
                source: if self.names_files {
                    format!("{}:{}: ", file.label, found.line_index + 1)
                } else {
                    String::new()
                },
                shown: shown_text(&found.text, found.truncated).into_owned(),
                cut_line: found.truncated.then_some(found.line_index),
            };

            match copies.last_mut() {
                Some((last, pieces)) if last.id == file.id => pieces.push(piece),
                _ => copies.push((file, vec![piece])),
            }
        }

        let copies: Vec<FileCopy> = copies
            .into_iter()
            .map(|(file, pieces)| FileCopy::new(file, pieces, cx))
            .collect();

        let path = match copies.as_slice() {
            [
                FileCopy {
                    whole_lines: Some(plan),
                    ..
                },
            ] => Some(plan.path().to_owned()),
            _ => None,
        };

        debug!(
            lines,
            files = copies.len(),
            "Building search results text to copy"
        );

        let logs: Vec<PathBuf> = copies
            .iter()
            .filter_map(|copy| copy.whole_lines.as_ref())
            .filter(|plan| plan.line_count() > 0)
            .map(|plan| plan.path().to_owned())
            .collect();

        self.copy_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read_in_slot(
                &logs,
                ReadKind::Copy,
                cx.background_executor(),
                || {},
                move |control| results_text(&copies, MAX_COPY_BYTES, control),
            )
            .await;

            let result = read.unwrap_or_else(|stalled| Err(stalled.into()));

            let updated = this.update_in(cx, |this, window, cx| {
                this.copy_task = None;
                finish_copy(result, lines, path.as_deref(), window, cx);
            });

            if let Err(err) = updated {
                debug!(
                    error = error_field(&*err),
                    "Search results closed before the copy finished"
                );
            }
        }));
    }

    fn result(&self, row_ix: usize) -> Option<OpenResult> {
        self.row(row_ix).map(|(results, found)| OpenResult {
            file: results.file.id,
            line_index: found.line_index,
        })
    }

    fn open_result(&self, row_ix: usize, cx: &mut Context<Self>) {
        if let Some(result) = self.result(row_ix) {
            Self::show_in_log(result, cx);
        }
    }

    fn show_in_log(result: OpenResult, cx: &mut Context<Self>) {
        debug!(
            line_number = result.line_index + 1,
            "Showing search match in the log"
        );

        cx.emit(result);
    }

    /// Moves to the next or previous result, wrapping around, and shows it in the log.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.len();
        if count == 0 {
            return;
        }

        let next = step_target(self.selection.cursor, forward, count);
        self.selection.select_only(next);
        self.stop_for_selection();
        self.scroll_handle
            .scroll_to_item(next, ScrollStrategy::Nearest);

        self.open_result(next, cx);
        cx.notify();
    }

    const fn stop_for_selection(&mut self) {
        if !matches!(self.follow, Follow::Off) {
            self.follow = Follow::StoppedBySelection;
        }
    }

    /// Stops or resumes following after the user scrolled, by the list's
    /// position now. Returns whether following changed; the caller notifies.
    fn apply_user_scroll(&mut self, row_height: Pixels) -> bool {
        let at_end = {
            let state = self.scroll_handle.0.borrow();
            let base = &state.base_handle;
            shows_end(-base.offset().y, base.max_offset().y, row_height / 2.0)
        };

        let stopped_by_scroll = matches!(self.follow, Follow::StoppedByScroll);
        match follow_after_user_scroll(self.is_following(), stopped_by_scroll, at_end) {
            FollowChange::Keep => false,
            FollowChange::Stop => {
                self.follow = Follow::StoppedByScroll;
                // A scroll to the newest match queued by an append must not
                // undo the user's.
                self.scroll_handle.0.borrow_mut().deferred_scroll_to_item = None;
                true
            }
            FollowChange::Resume => {
                self.follow = Follow::On;
                true
            }
        }
    }

    fn handle_row_click(&mut self, row_ix: usize, shift: bool, cmd_or_ctrl: bool, cx: &mut Context<Self>) {
        trace!(row_ix, shift, cmd_or_ctrl, "Search result row clicked");
        self.selection.click(row_ix, shift, cmd_or_ctrl);
        self.stop_for_selection();
        if !shift && !cmd_or_ctrl {
            self.open_result(row_ix, cx);
        }

        cx.notify();
    }

    fn show_menu_from_keyboard(&mut self, window: &Window, cx: &mut Context<Self>) {
        let position = keyboard_menu_position(
            &self.selection,
            &uniform_rows(
                &self.scroll_handle,
                0,
                ContentMetrics::current(window, cx).row_height,
            ),
            &self.h_scroll,
            window.mouse_position(),
        );

        self.menu.opening_from_keyboard = true;
        let view = cx.entity();
        window.defer(cx, move |window, cx| {
            open_menu_at(position, window, cx);
            view.update(cx, |this, _| this.menu.opening_from_keyboard = false);
        });
    }

    fn handle_row_right_click(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        trace!(row_ix, "Search result row right-clicked");
        self.selection.select_for_menu(row_ix);
        self.menu_row = Some(row_ix);
        self.stop_for_selection();
        cx.notify();
    }

    pub(crate) fn shows_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx) || self.menu.is_focused(window)
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(self.len());
        cx.notify();
    }

    /// The result and file are the ones chosen when the menu opens, as live
    /// search can move or remove rows while it is open.
    fn row_menu(menu: PopupMenu, list: &Entity<Self>, cx: &mut App) -> PopupMenu {
        let menu_focus = menu.focus_handle(cx);
        let row = list.update(cx, |this, _| {
            this.menu.focus = Some(menu_focus);
            this.menu_row.take().or(this.selection.cursor)
        });

        let view = list.read(cx);
        let result = row.and_then(|row| view.result(row));
        let path = row
            .and_then(|row| view.row(row))
            .map(|(results, _)| results)
            .or_else(|| view.files.first().filter(|_| !view.names_files))
            .map(|results| results.file.source.path().to_path_buf());

        menu.item(
            menu_command(
                translate!("menu-show-result"),
                OpenSelectedResult,
                list,
                move |_, _, cx| {
                    if let Some(result) = result {
                        Self::show_in_log(result, cx);
                    }
                },
            )
            .disabled(result.is_none()),
        )
        .separator()
        .item(
            menu_command(
                translate!("menu-copy"),
                CopySelection,
                list,
                |this, window, cx| {
                    this.copy_selection(window, cx);
                },
            )
            .disabled(view.selection.is_empty()),
        )
        .item(
            menu_command(
                translate!("menu-copy-all-results"),
                CopyAllResults,
                list,
                |this, window, cx| this.copy_all(window, cx),
            )
            .disabled(view.is_empty()),
        )
        .item(
            menu_command(
                translate!("menu-select-all"),
                SelectAllRows,
                list,
                |this, _, cx| {
                    this.select_all(cx);
                },
            )
            .disabled(view.is_empty()),
        )
        .separator()
        .item({
            let missing = path.is_none();
            menu_command(
                translate!("menu-open-in-text-editor"),
                OpenInTextEditor,
                list,
                move |_, window, cx| {
                    if let Some(path) = path.clone() {
                        text_editor::open(path, window, cx);
                    }
                },
            )
            .disabled(missing)
        })
    }

    fn page_rows(&self, row_height: Pixels) -> usize {
        let height = self
            .scroll_handle
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height;

        whole_rows(height, row_height).saturating_sub(1).max(1)
    }

    fn scroll_columns(&self, left: bool, window: &Window, cx: &mut Context<Self>) {
        let advance = ContentMetrics::current(window, cx).char_advance;
        if self.h_scroll.scroll_by_columns(left, advance) {
            cx.notify();
        }
    }

    fn move_cursor(&mut self, movement: Movement, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let row_height = ContentMetrics::current(window, cx).row_height;
        let page = self.page_rows(row_height);
        if let Some(row) = self
            .selection
            .move_cursor(movement, extend, self.len(), page, 0)
        {
            self.stop_for_selection();
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Nearest);

            cx.notify();
        }
    }

    fn on_cursor_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &SelectPreviousRow, window, cx| {
            this.move_cursor(Movement::Up, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectNextRow, window, cx| {
            this.move_cursor(Movement::Down, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectPreviousPage, window, cx| {
            this.move_cursor(Movement::PageUp, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectNextPage, window, cx| {
            this.move_cursor(Movement::PageDown, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectFirstRow, window, cx| {
            this.move_cursor(Movement::First, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectLastRow, window, cx| {
            this.move_cursor(Movement::Last, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ExtendSelectionUp, window, cx| {
            this.move_cursor(Movement::Up, true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ExtendSelectionDown, window, cx| {
            this.move_cursor(Movement::Down, true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ExtendSelectionPageUp, window, cx| {
            this.move_cursor(Movement::PageUp, true, window, cx);
        }))
        .on_action(
            cx.listener(|this, _: &ExtendSelectionPageDown, window, cx| {
                this.move_cursor(Movement::PageDown, true, window, cx);
            }),
        )
        .on_action(cx.listener(|this, _: &ScrollLeft, window, cx| this.scroll_columns(true, window, cx)))
        .on_action(cx.listener(|this, _: &ScrollRight, window, cx| this.scroll_columns(false, window, cx)))
    }

    fn render_list(
        &self,
        count: usize,
        metrics: ContentMetrics,
        gutter: Pixels,
        file_column: Option<FileColumn>,
        focused: bool,
        cx: &Context<Self>,
    ) -> UniformList {
        let h_scroll = self.h_scroll.clone();
        uniform_list(
            "search-result-rows",
            count,
            cx.processor(move |view, visible_range: Range<usize>, _window, cx| {
                let mut row_cx = RowContext::new(
                    cx.theme(),
                    AppState::highlight_palette(cx),
                    AppState::highlight_rules(cx),
                    metrics.clone(),
                    gutter,
                    &h_scroll,
                    focused,
                );

                row_cx.show_tint = false;

                let mut widest = px(0.0);
                let measured_range = visible_range.clone();
                let rows = visible_range
                    .filter_map(|ix| view.row(ix).map(|(results, found)| (ix, results, found)))
                    .map(|(ix, results, mat)| {
                        let row = row_cx.prepare(&shown_text(&mat.text, mat.truncated));
                        widest = widest.max(row_cx.text_width(&row.line));
                        let search = search_ranges(view.matcher.as_ref(), &row.line.text);
                        let current = view.selection.marked_cursor() == Some(ix);
                        let spec = RowSpec {
                            id: ("search-row", ix).into(),
                            line_number: mat.line_index + 1,
                            line: row.line,
                            style: row.style,
                            selected: view.selection.contains(ix),
                            cursor: current,
                            flash: None,
                            search,
                            current_search: current.then_some(0),
                            wrapped: None,
                        };

                        let selected = spec.selected;
                        let access = RowAccess {
                            label: result_label(
                                file_column.is_some().then_some(&results.file),
                                &spec.line.text,
                                mat.line_index + 1,
                            ),
                            description: file_column
                                .is_some()
                                .then(|| display_path(results.file.source.path())),
                            index: ix,
                            selected,
                            cursor: view.selection.cursor == Some(ix),
                        };

                        let row = render_row(spec, &row_cx);
                        let row = match &file_column {
                            Some(column) => column.render_row(row, results, ix, selected),
                            None => row,
                        };

                        let list = cx.entity();
                        let choose = move |window: &mut Window, cx: &mut App| {
                            list.update(cx, |this, cx| {
                                window.focus(&this.focus_handle, cx);
                                this.handle_row_click(ix, false, false, cx);
                            });
                        };

                        list_option(row, access, choose)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.handle_row_click(
                                        ix,
                                        ev.modifiers.shift,
                                        ev.modifiers.platform || ev.modifiers.control,
                                        cx,
                                    );
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, window, cx| {
                                    if !this.menu.opening_from_keyboard {
                                        window.focus(&this.focus_handle, cx);
                                        this.handle_row_right_click(ix, cx);
                                    }
                                }),
                            )
                            .test_support()
                    })
                    .collect::<Vec<_>>();

                if !is_measure_pass(&measured_range, count) {
                    view.h_scroll.set_content_width(widest);
                }

                rows
            }),
        )
        .track_scroll(&self.scroll_handle)
        .scroll_one_axis()
        .size_full()
    }
}

fn result_label(file: Option<&ResultFile>, text: &str, line_number: usize) -> String {
    let line = format_line_number(line_number);
    let text = isolate(text);
    file.map_or_else(
        || translate!("log-row-label", { "text" => &text, "line" => &line }),
        |file| translate!("search-result-label", { "text" => &text, "file" => isolate(&file.label), "line" => &line }),
    )
}

const fn step_target(cursor: Option<usize>, forward: bool, count: usize) -> usize {
    match (cursor, forward) {
        (None, true) => 0,
        (Some(ix), true) => (ix + 1) % count,
        (None | Some(0), false) => count - 1,
        (Some(ix), false) => ix - 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    On,
    /// Scrolled away from the newest match; scrolling back resumes.
    StoppedByScroll,
    StoppedBySelection,
    /// Turned off by hand, which new results don't change.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyPiece {
    /// What tells where the row is from, when several files are listed.
    source: String,
    shown: String,
    /// The row's line in the file, when the shown text was cut and the
    /// whole line is to be read in its place.
    cut_line: Option<usize>,
}

#[derive(Debug)]
struct FileCopy {
    pieces: Vec<CopyPiece>,
    whole_lines: Option<LineCopy>,
}

impl FileCopy {
    fn new(file: &ResultFile, pieces: Vec<CopyPiece>, cx: &App) -> Self {
        let whole_lines = file.buffer.upgrade().map(|buffer| {
            buffer.read(cx).line_copy(
                pieces
                    .iter()
                    .filter_map(|piece| piece.cut_line)
                    .map(|line| line..line + 1),
            )
        });

        Self {
            pieces,
            whole_lines,
        }
    }
}

/// A cut line is replaced by its whole text from its file; a line that
/// couldn't be read (empty) keeps its shown text. All files share the limit.
fn results_text(copies: &[FileCopy], limit: usize, control: &ReadControl) -> Result<String, LineCopyError> {
    let shown: usize = copies
        .iter()
        .flat_map(|copy| &copy.pieces)
        .map(|piece| {
            // Whole lines are counted once they are read.
            let shown = piece.cut_line.map_or(piece.shown.len() + 1, |_| 0);
            piece.source.len() + shown
        })
        .sum();

    let mut left = limit
        .checked_sub(shown)
        .ok_or(LineCopyError::TooLarge { limit })?;

    let mut text = String::new();
    let mut copied_any = false;
    for copy in copies {
        let whole = match &copy.whole_lines {
            // Report the whole copy's limit, not what was left of it.
            Some(plan) if plan.line_count() > 0 => plan.read(left, control).map_err(|err| match err {
                LineCopyError::TooLarge { .. } => LineCopyError::TooLarge { limit },
                LineCopyError::Io { source } => LineCopyError::Io { source },
            })?,
            _ => Vec::new(),
        };

        left = left.saturating_sub(whole.iter().map(String::len).sum());
        let mut whole = whole.into_iter();
        for piece in &copy.pieces {
            let read = piece
                .cut_line
                .and_then(|_| whole.next())
                .filter(|line| !line.is_empty());

            if copied_any {
                text.push('\n');
            }

            copied_any = true;
            text.push_str(&piece.source);
            text.push_str(read.as_deref().unwrap_or(&piece.shown));
        }
    }

    Ok(text)
}

#[derive(Debug)]
struct FileColumn {
    width: Pixels,
    max_chars: usize,
    metrics: ContentMetrics,
    background: Hsla,
    border: Hsla,
    name: Hsla,
    /// A file's first row stands out, to show where its matches start.
    first_name: Hsla,
}

impl FileColumn {
    fn new(metrics: &ContentMetrics, window: &Window, cx: &App) -> Self {
        let max_chars = if window.viewport_size().width < NARROW_WINDOW_WIDTH {
            NARROW_FILE_NAME_CHARS
        } else {
            FILE_NAME_CHARS
        };

        let theme = cx.theme();
        let background = GutterColors::from_theme(theme).background;
        let opaque = theme.background.blend(background);
        Self {
            width: max_chars * metrics.digit_advance + px(FILE_NAME_PADDING),
            max_chars,
            metrics: metrics.clone(),
            background,
            border: theme.border,
            name: ensure_contrast(theme.muted_foreground, opaque, MIN_TEXT_CONTRAST),
            first_name: ensure_contrast(theme.foreground, opaque, MIN_TEXT_CONTRAST),
        }
    }

    fn render_row(&self, row: Stateful<Div>, results: &FileResults, ix: usize, selected: bool) -> Stateful<Div> {
        let file = &results.file;
        let first = ix == results.first_row;
        let first_name = self.first_name;
        let path = display_path(file.source.path());
        let name = div()
            .id(("search-row-file", ix))
            .flex()
            .items_center()
            .h_full()
            .w(self.width)
            .flex_shrink_0()
            .px_2()
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(self.background)
            .border_r_1()
            .border_color(self.border)
            .font_family(self.metrics.font_family.clone())
            .text_size(self.metrics.gutter_font_size)
            .text_color(if first || selected {
                first_name
            } else {
                self.name
            })
            .when(first, |cell| cell.font_weight(FontWeight::MEDIUM))
            .when(selected, |cell| cell.font_weight(FontWeight::SEMIBOLD))
            .group_hover(ROW_GROUP, move |cell| cell.text_color(first_name))
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
            .child(middle_ellipsis(&file.label, self.max_chars));

        h_flex()
            .id(("search-file-row", ix))
            .group(ROW_GROUP)
            .relative()
            .w_full()
            .h(self.metrics.row_height)
            .child(name)
            .child(div().flex_1().min_w_0().child(row))
            .when(first && ix > 0, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(1.0))
                        .bg(self.border),
                )
            })
    }
}

impl EventEmitter<OpenResult> for SearchResultsView {}

impl Focusable for SearchResultsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SearchResultsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.len();
        let metrics = ContentMetrics::current(window, cx);
        let row_height = metrics.row_height;
        self.row_height = row_height;
        let largest_line = self
            .files
            .iter()
            .filter_map(|results| results.matches.last())
            .map(|found| found.line_index + 1)
            .max()
            .unwrap_or(0);

        let gutter = gutter_width(largest_line, metrics.digit_advance);
        if self.scrollbar_moved.replace(false) && self.apply_user_scroll(row_height) {
            // The search bar observes this view; tell it after this frame.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }

        let focused = self.shows_focus(window, cx);
        let file_column = self
            .names_files
            .then(|| FileColumn::new(&metrics, window, cx));

        let text_left = gutter + file_column.as_ref().map_or(px(0.0), |column| column.width);
        let list = self.render_list(count, metrics, gutter, file_column, focused, cx);
        let theme = cx.theme();

        let root = div()
            .id("search-results-container")
            .role(Role::ListBox)
            .aria_label(translate!("search-results-label"))
            .aria_size_of_set(count)
            .key_context(SEARCH_RESULTS_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(theme.background)
            .when(self.stale, |this| this.opacity(0.5))
            .on_action(cx.listener(|this, _: &CopySelection, window, cx| {
                this.copy_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowRowMenu, window, cx| {
                this.show_menu_from_keyboard(window, cx);
            }))
            // Its fixed key would open the menu even after the shortcut was changed.
            .on_action(|_: &ShowContextMenu, _, _| {})
            .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                this.select_all(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSelectedResult, _, cx| {
                if let Some(row) = this.selection.cursor {
                    this.open_result(row, cx);
                }
            }));

        Self::on_cursor_actions(root, cx)
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                if this.h_scroll.handle_scroll(event, row_height) {
                    cx.notify();
                }

                let delta = event.delta.pixel_delta(row_height);
                if delta.y.abs() > delta.x.abs() && this.apply_user_scroll(row_height) {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .left(text_left)
                    .child(self.h_scroll.measure()),
            )
            .child(list)
            .child(Scrollbar::vertical(&UserScrollbar {
                list: self.scroll_handle.clone(),
                moved: Rc::clone(&self.scrollbar_moved),
            }))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .left(text_left)
                    .h(px(12.0))
                    .child(Scrollbar::horizontal(&self.h_scroll)),
            )
            .children(focus_outline(focused, window, cx))
            .context_menu({
                let list = cx.entity();
                move |menu, _, cx| Self::row_menu(menu, &list, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    const fn found(line_index: usize) -> SearchMatch {
        SearchMatch {
            line_index,
            text: String::new(),
            truncated: false,
        }
    }

    fn file(id: u64) -> ResultFile {
        ResultFile {
            id: EntityId::from(id),
            source: PathBuf::from(format!("/logs/{id}.log")).into(),
            label: format!("{id}.log").into(),
            buffer: WeakEntity::new_invalid(),
        }
    }

    #[gpui_kit::test]
    fn rows_in_view_stay_in_view_when_others_are_added_above(cx: &mut gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        let files = [file(1), file(2)];
        let [first, second] = files.each_ref().map(|file| file.id);
        let (view, cx) = cx.add_window_view(|_, cx| SearchResultsView::across_files(cx));
        cx.simulate_accessibility_activation();
        view.update(cx, |view, cx| {
            view.set_files(files.to_vec(), cx);
            let matches = [
                (first, (0..200).map(found).collect()),
                (second, (0..200).map(found).collect()),
            ];

            view.set_matches(matches, None, cx);
        });

        cx.run_until_parked();
        let top_row = |view: &SearchResultsView| {
            let offset = view.scroll_handle.0.borrow().base_handle.offset();
            whole_rows(-offset.y, view.row_height)
        };

        view.update(cx, |view, cx| {
            assert_eq!(top_row(view), 0);
            view.append_matches(first, 200, vec![found(200)], cx);
            assert_eq!(top_row(view), 0, "a list at its top stays there");

            let offset = point(px(0.0), -(view.row_height * 250.0));
            view.scroll_handle.0.borrow().base_handle.set_offset(offset);
            view.append_matches(first, 201, vec![found(201), found(202)], cx);
            assert_eq!(top_row(view), 252);
            view.append_matches(second, 200, vec![found(200)], cx);
            assert_eq!(top_row(view), 252, "added below");
        });

        assert_eq!(
            cx.update(crate::test_support::list_sizes),
            [(translate!("search-results-label"), 404)]
        );
    }

    #[gpui_kit::test]
    fn files_share_the_limit_and_keep_their_matches_when_reordered(cx: &mut gpui_kit::TestAppContext) {
        let files = [file(1), file(2)];
        let [first, second] = files.each_ref().map(|file| file.id);
        let view = cx.new(|cx| SearchResultsView::across_files(cx));
        view.update(cx, |view, cx| {
            view.set_files(files.to_vec(), cx);
            view.set_matches(
                [(first, (0..9).map(found).collect()), (second, vec![found(3)])],
                None,
                cx,
            );

            assert_eq!(view.share_limit(10, cx), [], "all fit");
            assert_eq!(view.share_limit(6, cx), [first]);
            assert_eq!((view.len(), view.matched_files()), (6, 2));

            view.step(false, cx);
            assert_eq!(view.current(), Some(5), "the second file's match");
            let [one, two] = files;
            view.set_files(vec![two, one], cx);
            assert_eq!(view.current(), Some(0));
            view.replace_matches(second, Vec::new(), cx);
            assert_eq!(view.current(), None);
            assert_eq!((view.len(), view.matched_files()), (5, 1));
        });
    }

    #[gpui_kit::test]
    fn matches_added_to_a_file_leave_the_selection_on_its_match(cx: &mut gpui_kit::TestAppContext) {
        let files = [file(1), file(2), file(3)];
        let [first, second, third] = files.each_ref().map(|file| file.id);
        let view = cx.new(|cx| SearchResultsView::across_files(cx));
        view.update(cx, |view, cx| {
            view.set_files(files.to_vec(), cx);
            view.set_matches(
                [(third, vec![found(7)]), (first, vec![found(0), found(4)])],
                None,
                cx,
            );

            let shown = |view: &SearchResultsView| -> Vec<(EntityId, usize)> {
                (0..view.len())
                    .filter_map(|row| view.row(row))
                    .map(|(results, found)| (results.file.id, found.line_index))
                    .collect()
            };

            assert_eq!(shown(view), [(first, 0), (first, 4), (third, 7)]);

            view.step(false, cx);
            assert_eq!(view.current(), Some(2));
            view.append_matches(second, 1, vec![found(1), found(2)], cx);
            view.append_matches(first, 9, vec![found(9)], cx);
            assert_eq!(
                shown(view),
                [(first, 0), (first, 4), (first, 9), (second, 1), (second, 2), (third, 7)]
            );
            assert_eq!(view.current(), Some(5), "still on the third file's match");
            assert!(view.selection.contains(5) && !view.selection.contains(2));
        });
    }

    #[gpui_kit::test]
    fn a_line_found_again_replaces_its_match(cx: &mut gpui_kit::TestAppContext) {
        let files = [file(1), file(2)];
        let [first, second] = files.each_ref().map(|file| file.id);
        let view = cx.new(|cx| SearchResultsView::across_files(cx));
        view.update(cx, |view, cx| {
            view.set_files(files.to_vec(), cx);
            view.set_matches(
                [(first, vec![found(0), found(4)]), (second, vec![found(1)])],
                None,
                cx,
            );

            view.step(true, cx);
            view.step(true, cx);
            assert_eq!(view.current(), Some(1), "the line still being written");

            let longer = SearchMatch {
                text: "longer".to_owned(),
                ..found(4)
            };

            let appended = view.append_matches(first, 4, vec![longer.clone()], cx);
            assert_eq!(appended.added, 0);
            assert_eq!(view.current(), Some(1));
            assert_eq!(view.row(1).map(|(_, found)| found), Some(&longer));

            let appended = view.append_matches(first, 4, vec![longer, found(5)], cx);
            assert_eq!(appended.added, 1);
            assert_eq!(view.len(), 4);

            view.append_matches(first, 4, Vec::new(), cx);
            assert_eq!(view.len(), 2, "the line no longer matches");
        });
    }

    #[gpui_kit::test]
    fn appended_matches_are_followed_until_stopped(cx: &mut gpui_kit::TestAppContext) {
        let file = file(1);
        let id = file.id;
        let view = cx.new(|cx| SearchResultsView::new(file, cx));
        view.update(cx, |view, cx| {
            assert!(!view.is_following(), "off until asked for");
            assert!(!view.append_matches(id, 0, vec![found(0)], cx).followed);
            view.set_following(Toggle::On, cx);
            assert!(view.append_matches(id, 1, vec![found(1)], cx).followed);
            view.step(true, cx);
            assert!(!view.append_matches(id, 2, vec![found(2)], cx).followed);
            assert_eq!(view.len(), 3);
            view.set_following(Toggle::On, cx);
            assert_eq!(view.current(), None);
            assert!(view.append_matches(id, 3, vec![found(3)], cx).followed);

            view.step(true, cx);
            view.set_matches([(id, vec![found(0)])], None, cx);
            assert!(view.is_following(), "new results are followed");
            view.set_following(Toggle::Off, cx);
            view.step(true, cx);
            view.set_matches([(id, vec![found(0)])], None, cx);
            assert!(!view.is_following(), "turned off by hand");
        });
    }

    #[rstest]
    #[case::first_forward(None, true, 0)]
    #[case::first_backward(None, false, 4)]
    #[case::next(Some(1), true, 2)]
    #[case::previous(Some(1), false, 0)]
    #[case::wraps_forward(Some(4), true, 0)]
    #[case::wraps_backward(Some(0), false, 4)]
    fn stepping_wraps_around(#[case] cursor: Option<usize>, #[case] forward: bool, #[case] expected: usize) {
        assert_eq!(step_target(cursor, forward, 5), expected);
    }

    #[test]
    fn copied_results_use_whole_lines_for_cut_ones_and_respect_the_limit() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("copy.log");
        std::fs::write(&path, "zero\none whole line\ntwo\n").expect("write file");
        let index = watch_tower_tail::PagedFileIndex::open(path).expect("open index");
        let piece = |shown: &str, cut_line| CopyPiece {
            source: String::new(),
            shown: shown.to_owned(),
            cut_line,
        };

        let pieces = vec![
            piece("zero", None),
            piece("one… [truncated]", Some(1)),
            piece("gone… [truncated]", Some(99)),
        ];

        let copies = [
            FileCopy {
                pieces,
                whole_lines: Some(index.line_copy([1..2, 99..100])),
            },
            FileCopy {
                pieces: vec![piece("two… [truncated]", Some(2))],
                whole_lines: Some(index.line_copy(std::iter::once(2..3))),
            },
        ];

        assert_eq!(
            results_text(&copies, MAX_COPY_BYTES, &ReadControl::default()).expect("copy"),
            "zero\none whole line\ngone… [truncated]\ntwo"
        );

        // Too small for the text shown, for the first file, and for the second.
        for limit in [3, 8, 20] {
            let result = results_text(&copies, limit, &ReadControl::default());
            assert!(
                matches!(result, Err(LineCopyError::TooLarge { limit: reported }) if reported == limit),
                "{limit}: {result:?}"
            );
        }
    }

    #[test]
    fn where_a_line_is_from_counts_towards_the_limit() {
        let piece = |source: &str, shown: &str| CopyPiece {
            source: source.to_owned(),
            shown: shown.to_owned(),
            cut_line: None,
        };

        let copies = [FileCopy {
            pieces: vec![piece("a.log:1: ", ""), piece("a.log:7: ", "seven")],
            whole_lines: None,
        }];

        assert_eq!(
            results_text(&copies, 25, &ReadControl::default()).expect("copy"),
            "a.log:1: \na.log:7: seven"
        );
        assert!(results_text(&copies, 20, &ReadControl::default()).is_err());
    }
}
