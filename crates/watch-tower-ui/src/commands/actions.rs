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

use crate::app::about_dialog;
use crate::settings;
use crate::state::{AppState, Changed};
use gpui_kit::{App, AppContext as _};
use tracing::{debug, info, trace, warn};
use watch_tower_config::{DEFAULT_CONTENT_FONT_SIZE, MAX_CONTENT_FONT_SIZE, MIN_CONTENT_FONT_SIZE};

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "gpui's actions! macro derives PartialEq without Eq"
)]
mod action_defs {
    use gpui_kit::actions;

    actions!(
        watch_tower,
        [
            Quit,
            CloseActiveTab,
            NextTab,
            PreviousTab,
            ActivateTab1,
            ActivateTab2,
            ActivateTab3,
            ActivateTab4,
            ActivateTab5,
            ActivateTab6,
            ActivateTab7,
            ActivateTab8,
            ActivateLastTab,
            CopySelection,
            SelectAllRows,
            ToggleTailFollow,
            JumpToTop,
            JumpToBottom,
            SelectPreviousRow,
            SelectNextRow,
            SelectPreviousPage,
            SelectNextPage,
            SelectFirstRow,
            SelectLastRow,
            ExtendSelectionUp,
            ExtendSelectionDown,
            ExtendSelectionPageUp,
            ExtendSelectionPageDown,
            ZoomIn,
            ZoomOut,
            ResetZoom,
            OpenFile,
            OpenSettings,
            CloseSettings,
            ClearRecentFiles,
            About,
        ]
    );
}

pub use action_defs::*;

/// Opens a file from the empty state's recent files.
#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct OpenRecentFile {
    pub path: std::path::PathBuf,
}

/// Removes one file from the empty state's recent files.
#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct RemoveRecentFile {
    pub path: std::path::PathBuf,
}

pub fn quit_action(_: &Quit, cx: &mut App) {
    info!("Gracefully quitting the application via Quit action");
    cx.quit();
}

/// Sends Open to the active window (or the first one), whose root view asks
/// for files; this runs when no view in the window's focus path handles it,
/// such as from a menu while no window is key.
fn open_file_action(_: &OpenFile, cx: &mut App) {
    debug!("Global OpenFile action received");
    let Some(window_handle) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        warn!("OpenFile action triggered but no window is open");
        return;
    };
    if let Err(err) = cx.update_window(window_handle, |_, window, cx| {
        window.dispatch_action(Box::new(OpenFile), cx);
    }) {
        warn!(error = %err, "Failed to dispatch OpenFile to the window");
    }
}

fn about_action(_: &About, cx: &mut App) {
    debug!("Global About action received");
    let Some(window_handle) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        warn!("About action triggered but no window is open");
        return;
    };
    if let Err(err) = cx.update_window(window_handle, |_, window, cx| {
        about_dialog::open(window, cx);
    }) {
        warn!(error = %err, "Failed to open the About dialog in the window");
    }
}

/// The content font size after a zoom step of `delta` points (0 resets it),
/// kept within the supported range.
#[must_use]
fn zoomed_font_size(current: u8, delta: i8) -> u8 {
    if delta == 0 {
        return DEFAULT_CONTENT_FONT_SIZE;
    }
    current
        .saturating_add_signed(delta)
        .clamp(MIN_CONTENT_FONT_SIZE, MAX_CONTENT_FONT_SIZE)
}

/// Changes the content font size by `delta` points, or resets it for 0, and
/// saves the setting.
fn zoom(delta: i8, cx: &mut App) {
    AppState::update(cx, Changed::empty(), |config| {
        let log_view = &mut config.log_view;
        log_view.font_size = zoomed_font_size(log_view.clamped_font_size(), delta);
        info!(size = log_view.font_size, "Changed the content font size");
    });
}

pub fn register_global_actions(cx: &mut App) {
    info!("Registering application-level action handlers");
    cx.on_action(quit_action);
    cx.on_action(open_file_action);
    cx.on_action(|_: &ZoomIn, cx| zoom(1, cx));
    cx.on_action(|_: &ZoomOut, cx| zoom(-1, cx));
    cx.on_action(|_: &ResetZoom, cx| zoom(0, cx));
    cx.on_action(|_: &OpenSettings, cx| settings::open_window(cx));
    cx.on_action(about_action);
    trace!("Action handlers registered: Quit, OpenFile, ZoomIn, ZoomOut, ResetZoom, OpenSettings, About");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_stay_in_range() {
        assert_eq!(zoomed_font_size(13, 1), 14);
        assert_eq!(zoomed_font_size(20, 1), 20);
        assert_eq!(zoomed_font_size(11, -1), 11);
        assert_eq!(zoomed_font_size(17, 0), 13);
    }
}
