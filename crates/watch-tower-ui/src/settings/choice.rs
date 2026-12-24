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

use watch_tower_config::{
    AnsiMode, ConfirmClose, LogSizeLimit, LoggingFormat, LoggingLevel, MissingRecentFiles, OpenFilesIn, RotationType,
    RowDensity, SessionRestore, ShortcutDisplay, ThemeSource,
};
use watch_tower_localization::translate;

pub(super) trait Choice: Copy + PartialEq + 'static {
    fn label(self) -> String;
}

impl Choice for LoggingLevel {
    fn label(self) -> String {
        match self {
            Self::Off => translate!("settings-log-level-off"),
            Self::Trace => translate!("settings-log-level-trace"),
            Self::Debug => translate!("settings-log-level-debug"),
            Self::Info => translate!("settings-log-level-info"),
            Self::Warn => translate!("settings-log-level-warn"),
            Self::Error => translate!("settings-log-level-error"),
        }
    }
}

impl Choice for RotationType {
    fn label(self) -> String {
        match self {
            Self::Daily => translate!("settings-log-rotation-daily"),
            Self::Size => translate!("settings-log-rotation-size"),
            Self::SizeAndDaily => translate!("settings-log-rotation-size-and-daily"),
        }
    }
}

impl Choice for LogSizeLimit {
    fn label(self) -> String {
        translate!("settings-log-size-megabytes", { "megabytes" => self.megabytes() })
    }
}

impl Choice for LoggingFormat {
    fn label(self) -> String {
        match self {
            Self::Compact => translate!("settings-log-format-compact"),
            Self::Pretty => translate!("settings-log-format-pretty"),
            Self::Json => translate!("settings-log-format-json"),
        }
    }
}

impl Choice for ShortcutDisplay {
    fn label(self) -> String {
        match self {
            Self::Symbols => translate!("settings-shortcut-display-symbols"),
            Self::Text => translate!("settings-shortcut-display-text"),
        }
    }
}

impl Choice for usize {
    fn label(self) -> String {
        translate!("settings-count", { "count" => self })
    }
}

impl Choice for ThemeSource {
    fn label(self) -> String {
        match self {
            Self::Desktop => translate!("settings-theme-source-desktop"),
            Self::System => translate!("settings-theme-source-system"),
            Self::Fixed => translate!("settings-theme-source-fixed"),
        }
    }
}

impl Choice for SessionRestore {
    fn label(self) -> String {
        match self {
            Self::PreviousWindows => translate!("settings-session-restore-previous-windows"),
            Self::EmptyWindow => translate!("settings-session-restore-empty-window"),
        }
    }
}

impl Choice for MissingRecentFiles {
    fn label(self) -> String {
        match self {
            Self::Keep => translate!("settings-missing-recent-keep"),
            Self::RemoveOnStartup => translate!("settings-missing-recent-remove"),
        }
    }
}

impl Choice for ConfirmClose {
    fn label(self) -> String {
        match self {
            Self::Never => translate!("settings-confirm-close-never"),
            Self::CloseWindow => translate!("settings-confirm-close-window"),
            Self::Quit => translate!("settings-confirm-close-quit"),
            Self::QuitWhenNotRestored => translate!("settings-confirm-close-quit-not-restored"),
            Self::CloseWindowOrQuit => translate!("settings-confirm-close-window-or-quit"),
        }
    }
}

impl Choice for OpenFilesIn {
    fn label(self) -> String {
        match self {
            Self::NewTab => translate!("settings-open-files-in-new-tab"),
            Self::NewWindow => translate!("settings-open-files-in-new-window"),
        }
    }
}

impl Choice for RowDensity {
    fn label(self) -> String {
        match self {
            Self::Compact => translate!("settings-row-density-compact"),
            Self::Normal => translate!("settings-row-density-normal"),
            Self::Relaxed => translate!("settings-row-density-relaxed"),
        }
    }
}

impl Choice for AnsiMode {
    fn label(self) -> String {
        match self {
            Self::Render => translate!("settings-ansi-render"),
            Self::Strip => translate!("settings-ansi-strip"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FontSize(pub(super) u8);

impl Choice for FontSize {
    fn label(self) -> String {
        translate!("settings-font-size-value", { "size" => self.0 })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct TabWidth(pub(super) u8);

impl Choice for TabWidth {
    fn label(self) -> String {
        translate!("settings-tab-width-value", { "count" => self.0 })
    }
}
