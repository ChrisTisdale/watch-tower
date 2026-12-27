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

/// How many recent files are remembered unless the configuration says.
pub const DEFAULT_RECENT_FILES_LIMIT: usize = 10;
/// The most recent files that can be remembered.
pub const MAX_RECENT_FILES_LIMIT: usize = 100;

config_enum! {
    /// What happens to recent files that no longer exist.
    pub enum MissingRecentFiles("missing recent files") {
        /// They stay in the list, marked as missing.
        #[default]
        Keep = 0 => "keep",
        /// They are taken out of the list when the application starts.
        RemoveOnStartup = 1 => "remove-on-startup",
    }
}

/// The list of recently opened files, the `[recent_files]` table of the
/// configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct RecentFilesConfig {
    /// Whether opened files are remembered at all.
    pub remember: Toggle,
    /// How many files are remembered, from 1 to 100.
    #[cfg_attr(feature = "schema", schemars(range(min = 1, max = MAX_RECENT_FILES_LIMIT)))]
    pub limit: usize,
    /// What happens to files that no longer exist.
    pub missing: MissingRecentFiles,
}

impl Default for RecentFilesConfig {
    fn default() -> Self {
        Self {
            remember: Toggle::On,
            limit: DEFAULT_RECENT_FILES_LIMIT,
            missing: MissingRecentFiles::default(),
        }
    }
}

impl RecentFilesConfig {
    /// How many files to remember: none when they aren't remembered,
    /// otherwise the limit kept within 1 to 100.
    #[must_use]
    pub fn kept(&self) -> usize {
        if self.remember.is_on() {
            self.limit.clamp(1, MAX_RECENT_FILES_LIMIT)
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn ten_files_are_remembered_by_default() {
        let default = RecentFilesConfig::default();
        assert_eq!(toml::from_str::<RecentFilesConfig>("").unwrap(), default);
        assert!(default.remember.is_on());
        assert_eq!(default.kept(), DEFAULT_RECENT_FILES_LIMIT);
        assert_eq!(default.missing, MissingRecentFiles::Keep);
    }

    #[rstest]
    #[case("limit = 20", 20)]
    #[case("limit = 0", 1)]
    #[case("limit = 1000", MAX_RECENT_FILES_LIMIT)]
    #[case("remember = false\nlimit = 20", 0)]
    fn the_number_kept_follows_the_settings(#[case] input: &str, #[case] kept: usize) {
        assert_eq!(
            toml::from_str::<RecentFilesConfig>(input).unwrap().kept(),
            kept
        );
    }

    #[rstest]
    #[case("missing = 'remove-on-startup'", MissingRecentFiles::RemoveOnStartup)]
    #[case("missing = 1", MissingRecentFiles::RemoveOnStartup)]
    #[case("missing = 'keep'", MissingRecentFiles::Keep)]
    fn missing_files_are_read(#[case] input: &str, #[case] expected: MissingRecentFiles) {
        assert_eq!(
            toml::from_str::<RecentFilesConfig>(input).unwrap().missing,
            expected
        );
    }

    #[rstest]
    #[case("missing = 'remove'")]
    #[case("remember = 'yes'")]
    #[case("limit = -1")]
    fn invalid_settings_are_rejected(#[case] input: &str) {
        assert!(toml::from_str::<RecentFilesConfig>(input).is_err());
    }

    #[test]
    fn settings_survive_roundtrip() {
        let config = RecentFilesConfig {
            remember: Toggle::Off,
            limit: 50,
            missing: MissingRecentFiles::RemoveOnStartup,
        };

        let restored: RecentFilesConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored, config);
    }
}
