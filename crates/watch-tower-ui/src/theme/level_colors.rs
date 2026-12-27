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

//! Log-level text colors a theme can set for highlight rules.
//!
//! A theme's JSON may add `log.error.foreground`, `log.warning.foreground`,
//! `log.info.foreground` and `log.debug.foreground` to its `colors`. They are
//! used, instead of the theme's `danger`, `warning`, `info` and muted colors
//! adjusted for contrast, as the text color of rules that name those theme
//! colors, so a theme can pick level colors that are readable and keep their
//! hue. The component library ignores keys it doesn't know, so these sit in
//! the same files.

use crate::rule_color::{ThemeColorToken, parse_hex_hsla};
use gpui_kit::Hsla;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use tracing::{debug, warn};
use watch_tower_config::error_field;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelColors {
    pub error: Option<Hsla>,
    pub warning: Option<Hsla>,
    pub info: Option<Hsla>,
    pub debug: Option<Hsla>,
}

impl std::fmt::Display for LevelColors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let levels = [
            ("error", self.error),
            ("warning", self.warning),
            ("info", self.info),
            ("debug", self.debug),
        ];

        for (index, (level, color)) in levels.into_iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }

            match color {
                Some(color) => write!(f, "{level} {color}")?,
                None => write!(f, "{level} default")?,
            }
        }

        Ok(())
    }
}

#[derive(Deserialize)]
struct ThemeFile {
    #[serde(default)]
    themes: Vec<ThemeEntry>,
}

#[derive(Deserialize)]
struct ThemeEntry {
    name: String,
    #[serde(default)]
    colors: HashMap<String, serde_json::Value>,
}

impl LevelColors {
    #[must_use]
    pub const fn for_token(&self, token: ThemeColorToken) -> Option<Hsla> {
        match token {
            ThemeColorToken::Danger => self.error,
            ThemeColorToken::Warning => self.warning,
            ThemeColorToken::Info => self.info,
            ThemeColorToken::Muted => self.debug,
            ThemeColorToken::Success | ThemeColorToken::Primary | ThemeColorToken::Foreground => None,
        }
    }

    #[must_use]
    pub fn from_json(json: &str, name: &str) -> Option<Self> {
        let file: ThemeFile = serde_json::from_str(json).ok()?;
        let theme = file.themes.into_iter().find(|theme| theme.name == name)?;
        let color = |key: &str| {
            theme
                .colors
                .get(key)
                .and_then(serde_json::Value::as_str)
                .and_then(parse_hex_hsla)
        };

        Some(Self {
            error: color("log.error.foreground"),
            warning: color("log.warning.foreground"),
            info: color("log.info.foreground"),
            debug: color("log.debug.foreground"),
        })
    }

    #[must_use]
    pub fn bundled(name: &str) -> Self {
        crate::resources::THEMES
            .iter()
            .find_map(|&(_, json)| Self::from_json(json, name))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn load(dir: &Path, name: &str) -> Option<Self> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) => {
                warn!(
                    path = %dir.display(),
                    error = error_field(&err),
                    "Can't read the custom themes folder for level colors"
                );

                return None;
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }

            let json = match std::fs::read_to_string(&path) {
                Ok(json) => json,
                Err(err) => {
                    debug!(path = %path.display(), error = error_field(&err), "Skipped an unreadable theme file");
                    continue;
                }
            };

            if let Some(colors) = Self::from_json(&json, name) {
                debug!(theme = name, path = %path.display(), %colors, "Loaded log level colors");
                return Some(colors);
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    const THEMES: &str = r##"{
        "name": "Test",
        "themes": [
            { "name": "Plain", "mode": "dark", "colors": { "danger.background": "#ff0000" } },
            { "name": "Leveled", "mode": "light", "colors": {
                "log.error.foreground": "#c4203a",
                "log.warning.foreground": "#a35a00",
                "log.debug.foreground": "not a color"
            } }
        ]
    }"##;

    #[test]
    fn level_colors_are_read_from_the_named_theme() {
        let plain = LevelColors::from_json(THEMES, "Plain").unwrap();
        assert_eq!(plain, LevelColors::default());
        let leveled = LevelColors::from_json(THEMES, "Leveled").unwrap();
        assert_eq!(leveled.error, parse_hex_hsla("#c4203a"));
        assert_eq!(leveled.warning, parse_hex_hsla("#a35a00"));
        assert_eq!(leveled.info, None);
        assert_eq!(leveled.debug, None);
        assert!(LevelColors::from_json(THEMES, "Missing").is_none());
        assert!(LevelColors::from_json("not json", "Plain").is_none());
    }

    #[test]
    fn level_colors_stand_in_for_their_theme_colors() {
        let leveled = LevelColors::from_json(THEMES, "Leveled").unwrap();
        assert_eq!(leveled.for_token(ThemeColorToken::Danger), leveled.error);
        assert_eq!(leveled.for_token(ThemeColorToken::Warning), leveled.warning);
        assert_eq!(leveled.for_token(ThemeColorToken::Primary), None);
    }

    #[rstest]
    fn bundled_light_themes_set_level_colors(#[values("Catppuccin Latte", "Solarized Light")] name: &str) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
        let colors = LevelColors::bundled(name);
        assert!(colors.error.is_some() && colors.warning.is_some(), "{name}");
        assert_eq!(LevelColors::load(&dir, name), Some(colors));
    }

    #[test]
    fn every_bundled_theme_parses_and_the_defaults_exist() {
        let mut names = Vec::new();
        for &(file, json) in crate::resources::THEMES {
            let value: serde_json::Value = serde_json::from_str(json).unwrap_or_else(|err| panic!("{file}: {err}"));
            let themes = value["themes"]
                .as_array()
                .unwrap_or_else(|| panic!("{file}: no themes"));

            names.extend(
                themes
                    .iter()
                    .filter_map(|theme| theme["name"].as_str().map(str::to_owned)),
            );
        }

        let appearance = watch_tower_config::AppearanceConfig::default();
        for name in [appearance.effective_theme(true), appearance.effective_theme(false)] {
            assert!(
                names.iter().any(|bundled| bundled == name),
                "default theme {name} is bundled"
            );
        }
    }
}
