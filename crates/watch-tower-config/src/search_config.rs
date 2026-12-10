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

use serde::{Deserialize, Serialize};

/// How a new tab's search starts, the `[search]` table of the configuration
/// file.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[serde(default)]
pub struct SearchConfig {
    /// Whether lines added to the file are searched as they arrive. Separate
    /// from following the tail.
    pub live: bool,
    /// Whether the query is a regular expression.
    pub regex: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_is_not_live_and_literal_by_default() {
        let default = SearchConfig::default();
        assert_eq!(toml::from_str::<SearchConfig>("").unwrap(), default);
        assert!(!default.live);
        assert!(!default.regex);
        let set: SearchConfig = toml::from_str("live = true\nregex = true").unwrap();
        assert_eq!(
            set,
            SearchConfig {
                live: true,
                regex: true,
            }
        );
    }
}
