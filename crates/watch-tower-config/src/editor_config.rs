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

/// The text editor files open in, the `[editor]` table of the configuration
/// file.
#[derive(Debug, Default, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct EditorConfig {
    /// A program or, on macOS, an application, without arguments. Empty for
    /// the system's choice.
    pub program: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_chooses_the_editor_by_default() {
        let default = EditorConfig::default();
        assert_eq!(toml::from_str::<EditorConfig>("").unwrap(), default);
        assert_eq!(default.program, "");
        let set: EditorConfig = toml::from_str(r"program = 'C:\bin\Code.exe'").unwrap();
        assert_eq!(set.program, r"C:\bin\Code.exe");
    }
}
