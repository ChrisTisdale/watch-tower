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

use crate::app::application::StartupFiles;
#[cfg(target_os = "macos")]
use crate::app::install_command;
use crate::app::{about_dialog, main_windows, single_window};
use crate::settings;
use crate::state::{AppState, Changed};
use gpui_kit::{AnyWindowHandle, App, Window};
use tracing::{debug, trace};
use watch_tower_config::error_field;
use watch_tower_config::{DEFAULT_CONTENT_FONT_SIZE, MAX_CONTENT_FONT_SIZE, MIN_CONTENT_FONT_SIZE};

/// `gpui_kit::actions!` derives `PartialEq` without `Eq`, which Clippy rejects.
macro_rules! unit_actions {
    ($($name:ident),* $(,)?) => {
        $(
            #[derive(Clone, PartialEq, Eq, Default, Debug, gpui_kit::Action)]
            #[action(namespace = watch_tower)]
            pub struct $name;
        )*
    };
}

unit_actions![
    Quit,
    NewWindow,
    CloseWindow,
    MinimizeWindow,
    ZoomWindow,
    ToggleFullScreen,
    BringAllToFront,
    OpenInTextEditor,
    ChooseEncoding,
    CloseActiveTab,
    MoveTabToNewWindow,
    NextTab,
    PreviousTab,
    MoveTabLeft,
    MoveTabRight,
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
    OpenSelectedResult,
    NextMatch,
    PreviousMatch,
    DismissSearch,
    FocusSearch,
    SearchAllFiles,
    ToggleSearchPane,
    ToggleRegex,
    ToggleCaseSensitive,
    ToggleLiveSearch,
    CopyAllResults,
    ToggleTailFollow,
    ToggleWrapLines,
    JumpToTop,
    JumpToBottom,
    GoToLine,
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
    ScrollLeft,
    ScrollRight,
    ShowRowMenu,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    OpenFile,
    OpenSettings,
    CloseSettings,
    ClearRecentFiles,
    InstallCommand,
    About,
];

#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct ActivateWindow {
    pub window: AnyWindowHandle,
}

#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct OpenRecentFile {
    pub path: std::path::PathBuf,
}

#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct RemoveRecentFile {
    pub path: std::path::PathBuf,
}

pub fn quit_action(_: &Quit, cx: &mut App) {
    debug!("Quit requested");
    // A window may still be handling this action, and asking shows in one.
    cx.defer(main_windows::quit);
}

fn new_window_action(_: &NewWindow, cx: &mut App) {
    debug!("New window requested");
    // The window in use is still handling this action, and the new one is
    // placed next to it.
    cx.defer(|cx| {
        let files = StartupFiles::new(Vec::new(), cx);
        main_windows::open(files, cx);
    });
}

fn close_window_action(_: &CloseWindow, cx: &mut App) {
    // The window in use is still handling this action.
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            main_windows::close(window, cx);
        } else {
            debug!("No window is active to close");
        }
    });
}

/// Calls `update` with the window in use, which may be the Settings window.
fn in_active_window(command: &'static str, cx: &mut App, update: impl FnOnce(&mut Window) + 'static) {
    // That window is still handling the action, and can't be changed until it
    // is done.
    cx.defer(move |cx| {
        let Some(window_handle) = cx.active_window() else {
            debug!(command, "No window is active for the command");
            return;
        };

        debug!(command, "Changing the active window");
        if let Err(err) = window_handle.update(cx, |_, window, _| update(window)) {
            debug!(
                command,
                error = error_field(&*err),
                "Couldn't change the active window"
            );
        }
    });
}

fn activate_window_action(action: &ActivateWindow, cx: &mut App) {
    let window = action.window;
    cx.defer(move |cx| {
        if !single_window::bring_to_front(Some(window), cx) {
            debug!("The chosen window has closed");
        }
    });
}

/// Puts every window in front of other applications', in their present order.
fn bring_all_to_front_action(_: &BringAllToFront, cx: &mut App) {
    cx.defer(|cx| {
        let front_to_back = cx.window_stack().unwrap_or_else(|| cx.windows());
        for window in front_to_back.into_iter().rev() {
            single_window::bring_to_front(Some(window), cx);
        }
    });
}

/// Brings the main window used last to the front and calls `update` in it. A
/// main window in use handles its commands itself, so these come from the
/// Settings window, or while no window is active.
fn in_main_window(command: &str, cx: &mut App, update: impl FnOnce(&mut Window, &mut App)) {
    let Some(window_handle) = main_windows::most_recent(cx) else {
        debug!(command, "No main window is open for the command");
        return;
    };

    if let Err(err) = window_handle.update(cx, |_, window, cx| {
        window.activate_window();
        update(window, cx);
    }) {
        debug!(
            command,
            error = error_field(&*err),
            "Couldn't reach the main window"
        );
    }
}

fn open_file_action(_: &OpenFile, cx: &mut App) {
    debug!("Open requested with no main window in use");
    in_main_window("OpenFile", cx, |window, cx| {
        window.dispatch_action(Box::new(OpenFile), cx);
    });
}

fn about_action(_: &About, cx: &mut App) {
    debug!("About requested with no main window in use");
    in_main_window("About", cx, about_dialog::open);
}

/// Main windows don't handle this one themselves, so one may be in use.
#[cfg(target_os = "macos")]
fn install_command_action(_: &InstallCommand, cx: &mut App) {
    cx.defer(|cx| in_main_window("InstallCommand", cx, install_command::install));
}

#[must_use]
fn zoomed_font_size(current: u8, delta: i8) -> u8 {
    if delta == 0 {
        return DEFAULT_CONTENT_FONT_SIZE;
    }

    current
        .saturating_add_signed(delta)
        .clamp(MIN_CONTENT_FONT_SIZE, MAX_CONTENT_FONT_SIZE)
}

fn zoom(delta: i8, cx: &mut App) {
    AppState::update(cx, Changed::empty(), |config| {
        let log_view = &mut config.log_view;
        log_view.font_size = zoomed_font_size(log_view.clamped_font_size(), delta);
        debug!(size = log_view.font_size, "Changed the content font size");
    });
}

fn toggle_wrap_lines_action(_: &ToggleWrapLines, cx: &mut App) {
    AppState::update(cx, Changed::empty(), |config| {
        let wrap_lines = &mut config.log_view.wrap_lines;
        *wrap_lines = !*wrap_lines;
        debug!(%wrap_lines, "Toggled wrapping long lines");
    });
}

pub fn register_global_actions(cx: &mut App) {
    trace!("Registering application-level action handlers");
    cx.on_action(quit_action);
    cx.on_action(new_window_action);
    cx.on_action(close_window_action);
    cx.on_action(|_: &MinimizeWindow, cx| in_active_window("MinimizeWindow", cx, |window| window.minimize_window()));
    cx.on_action(|_: &ZoomWindow, cx| in_active_window("ZoomWindow", cx, |window| window.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| {
        in_active_window("ToggleFullScreen", cx, |window| window.toggle_fullscreen());
    });

    cx.on_action(bring_all_to_front_action);
    cx.on_action(activate_window_action);
    cx.on_action(open_file_action);
    cx.on_action(|_: &ZoomIn, cx| zoom(1, cx));
    cx.on_action(|_: &ZoomOut, cx| zoom(-1, cx));
    cx.on_action(|_: &ResetZoom, cx| zoom(0, cx));
    cx.on_action(toggle_wrap_lines_action);
    cx.on_action(|_: &OpenSettings, cx| settings::open_window(cx));
    #[cfg(target_os = "macos")]
    cx.on_action(install_command_action);
    cx.on_action(about_action);
    trace!("Action handlers registered");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_stay_in_range() {
        assert_eq!(zoomed_font_size(13, 1), 14);
        assert_eq!(zoomed_font_size(72, 1), 72);
        assert_eq!(zoomed_font_size(8, -1), 8);
        assert_eq!(zoomed_font_size(17, 0), 13);
    }
}
