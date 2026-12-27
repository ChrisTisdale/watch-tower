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
use serde::{Deserialize, Serialize};

/// How a search starts, the `[search]` table of the configuration
/// file.
#[derive(Debug, Default, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct SearchConfig {
    /// Whether lines added to the file are searched as they arrive. Separate
    /// from following the tail.
    pub live: Toggle,
    /// Whether the query is a regular expression.
    pub regex: Toggle,
    /// Whether a window searches all of its files, instead of one, from when
    /// its first is opened. A restored window keeps what it had.
    pub all_files: Toggle,
}

impl std::fmt::Display for SearchConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "live search {}, regex {}, all files {}",
            self.live, self.regex, self.all_files
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_is_not_live_literal_and_in_one_file_by_default() {
        let default = SearchConfig::default();
        assert_eq!(toml::from_str::<SearchConfig>("").unwrap(), default);
        assert_eq!(default.live, Toggle::Off);
        assert_eq!(default.regex, Toggle::Off);
        assert_eq!(default.all_files, Toggle::Off);
        let set: SearchConfig = toml::from_str("live = true\nregex = true\nall_files = true").unwrap();
        assert_eq!(
            set,
            SearchConfig {
                live: Toggle::On,
                regex: Toggle::On,
                all_files: Toggle::On,
            }
        );
    }

    #[test]
    fn search_config_display_for_the_log() {
        let config = SearchConfig {
            live: Toggle::On,
            regex: Toggle::Off,
            all_files: Toggle::On,
        };

        assert_eq!(
            config.to_string(),
            "live search on, regex off, all files on"
        );
    }
}
