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

use crate::Toggle;
use crate::config_enum::config_enum;
use serde::{Deserialize, Serialize};

config_enum! {
    /// What the application restores when it starts without files to open.
    pub enum SessionRestore("session restore") {
        /// The windows and tabs that were open when it last quit.
        #[default]
        PreviousWindows = 0 => "previous-windows",
        /// One empty window, which lists the recent files.
        EmptyWindow = 1 => "empty-window",
    }
}

/// How the application starts, the `[startup]` table of the configuration
/// file.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct StartupConfig {
    /// What to restore when no files are given on the command line.
    pub session_restore: SessionRestore,
    /// Whether restored tabs get back their search: the query, its options,
    /// and whether the search pane was shown and the tail followed.
    pub restore_search: Toggle,
}

impl Default for StartupConfig {
    fn default() -> Self {
        Self {
            session_restore: SessionRestore::default(),
            restore_search: Toggle::On,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn previous_windows_are_restored_by_default() {
        let default = StartupConfig::default();
        assert_eq!(toml::from_str::<StartupConfig>("").unwrap(), default);
        assert_eq!(default.session_restore, SessionRestore::PreviousWindows);
        assert!(default.restore_search.is_on());
    }

    #[rstest]
    #[case(
        "session_restore = 'previous-windows'",
        SessionRestore::PreviousWindows
    )]
    #[case("session_restore = 'empty-window'", SessionRestore::EmptyWindow)]
    #[case("session_restore = 'EMPTY-WINDOW'", SessionRestore::EmptyWindow)]
    #[case("session_restore = 1", SessionRestore::EmptyWindow)]
    fn session_restore_is_read(#[case] input: &str, #[case] expected: SessionRestore) {
        let parsed: StartupConfig = toml::from_str(input).unwrap();
        assert_eq!(parsed.session_restore, expected);
    }

    #[rstest]
    #[case("session_restore = 'empty'")]
    #[case("session_restore = 7")]
    #[case("session_restore = true")]
    fn invalid_session_restore_values_are_rejected(#[case] input: &str) {
        assert!(toml::from_str::<StartupConfig>(input).is_err());
    }

    #[test]
    fn session_restore_survives_roundtrip() {
        let config = StartupConfig {
            session_restore: SessionRestore::EmptyWindow,
            restore_search: Toggle::Off,
        };

        let text = toml::to_string(&config).unwrap();
        assert_eq!(
            text.trim(),
            "session_restore = \"empty-window\"\nrestore_search = false"
        );
        assert_eq!(toml::from_str::<StartupConfig>(&text).unwrap(), config);
    }
}
