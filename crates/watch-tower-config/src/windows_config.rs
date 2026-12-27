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

use crate::config_enum::config_enum;
use crate::{SessionRestore, Toggle};
use serde::{Deserialize, Serialize};

config_enum! {
    /// Where files from the command line, or dropped on a window, open.
    pub enum OpenFilesIn("where files open") {
        /// In new tabs of the window used last, or of the window they were
        /// dropped on.
        #[default]
        NewTab = 0 => "new-tab",
        /// In a new window of their own.
        NewWindow = 1 => "new-window",
    }
}

config_enum! {
    /// When closing more than one tab at once asks first. Only the
    /// application's own commands can ask before quitting; the system can
    /// quit it anyway.
    pub enum ConfirmClose("confirm close") {
        /// Nothing asks.
        Never = 0 => "never",
        /// Closing a window with more than one tab asks.
        #[default]
        CloseWindow = 1 => "close-window",
        /// Quitting with more than one tab open, across all windows, asks.
        Quit = 2 => "quit",
        /// As quitting, but only when the tabs won't be restored at the next
        /// start.
        QuitWhenNotRestored = 3 => "quit-when-not-restored",
        /// Both closing a window and quitting ask.
        CloseWindowOrQuit = 4 => "close-window-or-quit",
    }
}

impl ConfirmClose {
    /// Whether closing a window with more than one tab asks.
    #[must_use]
    pub const fn on_close_window(self) -> bool {
        match self {
            Self::CloseWindow | Self::CloseWindowOrQuit => true,
            Self::Never | Self::Quit | Self::QuitWhenNotRestored => false,
        }
    }

    /// Whether quitting with more than one tab open asks, when the tabs are
    /// restored as `session_restore` says.
    #[must_use]
    pub const fn on_quit(self, session_restore: SessionRestore) -> bool {
        match self {
            Self::Quit | Self::CloseWindowOrQuit => true,
            Self::QuitWhenNotRestored => match session_restore {
                SessionRestore::PreviousWindows => false,
                SessionRestore::EmptyWindow => true,
            },
            Self::Never | Self::CloseWindow => false,
        }
    }
}

/// How the main windows behave, the `[windows]` table of the configuration
/// file.
#[derive(Debug, Default, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct WindowsConfig {
    /// When closing more than one tab at once asks first: closing a window,
    /// quitting, both or neither.
    pub confirm_close: ConfirmClose,
    /// Whether the application keeps running once its last window closes.
    /// Only macOS does this; elsewhere the application quits.
    pub keep_running: Toggle,
    /// Where files from the command line, or dropped on a window, open.
    pub open_files_in: OpenFilesIn,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn windows_ask_before_closing_tabs_and_files_open_in_tabs_by_default() {
        let default = WindowsConfig::default();
        assert_eq!(toml::from_str::<WindowsConfig>("").unwrap(), default);
        assert_eq!(default.confirm_close, ConfirmClose::CloseWindow);
        assert!(default.keep_running.is_off());
        assert_eq!(default.open_files_in, OpenFilesIn::NewTab);
    }

    #[rstest]
    #[case("open_files_in = 'new-window'", OpenFilesIn::NewWindow)]
    #[case("open_files_in = 1", OpenFilesIn::NewWindow)]
    #[case("open_files_in = 'new-tab'", OpenFilesIn::NewTab)]
    fn where_files_open_is_read(#[case] input: &str, #[case] expected: OpenFilesIn) {
        assert_eq!(
            toml::from_str::<WindowsConfig>(input)
                .unwrap()
                .open_files_in,
            expected
        );
    }

    #[rstest]
    #[case("confirm_close = 'never'", ConfirmClose::Never)]
    #[case("confirm_close = 'close-window'", ConfirmClose::CloseWindow)]
    #[case("confirm_close = 'quit'", ConfirmClose::Quit)]
    #[case(
        "confirm_close = 'quit-when-not-restored'",
        ConfirmClose::QuitWhenNotRestored
    )]
    #[case("confirm_close = 4", ConfirmClose::CloseWindowOrQuit)]
    fn confirm_close_is_read(#[case] input: &str, #[case] expected: ConfirmClose) {
        assert_eq!(
            toml::from_str::<WindowsConfig>(input)
                .unwrap()
                .confirm_close,
            expected
        );
    }

    #[rstest]
    #[case(ConfirmClose::Never, false, false, false)]
    #[case(ConfirmClose::CloseWindow, true, false, false)]
    #[case(ConfirmClose::Quit, false, true, true)]
    #[case(ConfirmClose::QuitWhenNotRestored, false, false, true)]
    #[case(ConfirmClose::CloseWindowOrQuit, true, true, true)]
    fn each_value_asks_when_it_says(
        #[case] confirm: ConfirmClose,
        #[case] close_window: bool,
        #[case] quit_restored: bool,
        #[case] quit_not_restored: bool,
    ) {
        assert_eq!(confirm.on_close_window(), close_window);
        assert_eq!(
            confirm.on_quit(SessionRestore::PreviousWindows),
            quit_restored
        );
        assert_eq!(
            confirm.on_quit(SessionRestore::EmptyWindow),
            quit_not_restored
        );
    }

    #[rstest]
    #[case("confirm_close = 'sometimes'")]
    #[case("open_files_in = 'tab'")]
    #[case("confirm_close = true")]
    #[case("keep_running = 1")]
    fn invalid_settings_are_rejected(#[case] input: &str) {
        assert!(toml::from_str::<WindowsConfig>(input).is_err());
    }

    #[test]
    fn settings_survive_roundtrip() {
        let config = WindowsConfig {
            confirm_close: ConfirmClose::CloseWindowOrQuit,
            keep_running: Toggle::On,
            open_files_in: OpenFilesIn::NewWindow,
        };

        let restored: WindowsConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored, config);
    }
}
