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

use crate::Toggle;
use serde::{Deserialize, Serialize};
pub use watch_tower_text::AnsiMode;

/// Smallest font size of file content, in pixels.
pub const MIN_CONTENT_FONT_SIZE: u8 = 8;
/// Default font size of file content, in pixels.
pub const DEFAULT_CONTENT_FONT_SIZE: u8 = 13;
/// Largest font size of file content, in pixels.
pub const MAX_CONTENT_FONT_SIZE: u8 = 72;
const DEFAULT_TAB_WIDTH: u8 = 4;
const MAX_TAB_WIDTH: u8 = 16;

/// How tall log rows are relative to the content font size.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RowDensity {
    /// Short rows, so more lines fit.
    Compact,
    /// The default row height.
    #[default]
    Normal,
    /// Tall rows, with more space between lines.
    Relaxed,
}

impl RowDensity {
    /// Row height as a multiple of the font size. Normal keeps 13 px text in 22 px rows.
    #[must_use]
    pub const fn line_height_factor(self) -> f32 {
        match self {
            Self::Compact => 1.4,
            Self::Normal => 1.7,
            Self::Relaxed => 2.0,
        }
    }
}

/// How file content is shown and followed, the `[log_view]` table of the
/// configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct LogViewConfig {
    /// Whether a new tab scrolls to new lines as the file grows.
    pub follow_tail: Toggle,
    /// Font size of file content in pixels, from 8 to 72.
    #[cfg_attr(feature = "schema", schemars(range(min = MIN_CONTENT_FONT_SIZE, max = MAX_CONTENT_FONT_SIZE)))]
    pub font_size: u8,
    /// Font of file content; absent to use the theme's monospace font.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// How tall log rows are.
    pub row_density: RowDensity,
    /// Columns between tab stops when tabs in file content are expanded.
    #[cfg_attr(feature = "schema", schemars(range(min = 1, max = MAX_TAB_WIDTH)))]
    pub tab_width: u8,
    /// What to do with ANSI color escape sequences in file content.
    pub ansi: AnsiMode,
    /// Mark tabs in file content with an arrow.
    pub show_whitespace: Toggle,
    /// Wrap long lines at the width of the log view instead of scrolling sideways.
    pub wrap_lines: Toggle,
}

impl Default for LogViewConfig {
    fn default() -> Self {
        Self {
            follow_tail: Toggle::On,
            font_size: DEFAULT_CONTENT_FONT_SIZE,
            font_family: None,
            row_density: RowDensity::default(),
            tab_width: DEFAULT_TAB_WIDTH,
            ansi: AnsiMode::default(),
            show_whitespace: Toggle::Off,
            wrap_lines: Toggle::Off,
        }
    }
}

impl LogViewConfig {
    /// The content font size, kept within the supported range.
    #[must_use]
    pub fn clamped_font_size(&self) -> u8 {
        self.font_size
            .clamp(MIN_CONTENT_FONT_SIZE, MAX_CONTENT_FONT_SIZE)
    }

    /// The tab width, at least one column and at most 16.
    #[must_use]
    pub fn tab_stop(&self) -> usize {
        usize::from(self.tab_width.clamp(1, MAX_TAB_WIDTH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn display_settings_have_defaults_and_are_clamped() {
        let default = LogViewConfig::default();
        assert_eq!(toml::from_str::<LogViewConfig>("").unwrap(), default);
        assert!(default.follow_tail.is_on());
        assert_eq!(default.clamped_font_size(), DEFAULT_CONTENT_FONT_SIZE);
        assert_eq!(default.tab_stop(), 4);
        assert_eq!(default.row_density, RowDensity::Normal);
        assert_eq!(default.ansi, AnsiMode::Render);
        assert_eq!(default.font_family, None);
        assert!(default.show_whitespace.is_off());
        assert!(default.wrap_lines.is_off());
        let parsed: LogViewConfig =
            toml::from_str("font_size = 100\ntab_width = 0\nrow_density = 'compact'\nansi = 'strip'").unwrap();

        assert_eq!(parsed.clamped_font_size(), MAX_CONTENT_FONT_SIZE);
        assert_eq!(parsed.tab_stop(), 1);
        assert_eq!(parsed.row_density, RowDensity::Compact);
        assert_eq!(parsed.ansi, AnsiMode::Strip);
        let parsed: LogViewConfig = toml::from_str("font_size = 2\ntab_width = 200").unwrap();
        assert_eq!(parsed.clamped_font_size(), MIN_CONTENT_FONT_SIZE);
        assert_eq!(parsed.tab_stop(), 16);
    }

    #[rstest]
    #[case("row_density = 'dense'")]
    #[case("ansi = 'show'")]
    #[case("font_size = 300")]
    #[case("follow_tail = 'yes'")]
    fn invalid_settings_are_rejected(#[case] input: &str) {
        assert!(toml::from_str::<LogViewConfig>(input).is_err());
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    fn settings_survive_roundtrip(#[case] flag: bool) {
        let config = LogViewConfig {
            follow_tail: flag.into(),
            font_family: flag.then(|| "Menlo".to_owned()),
            show_whitespace: flag.into(),
            wrap_lines: flag.into(),
            ..LogViewConfig::default()
        };

        let restored: LogViewConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored, config);
    }
}
