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

const DEFAULT_DARK_THEME_NAME: &str = "Catppuccin Macchiato";
const DEFAULT_LIGHT_THEME_NAME: &str = "Catppuccin Latte";
const DEFAULT_THEME_NAME: &str = DEFAULT_DARK_THEME_NAME;

fn default_theme_name() -> String {
    DEFAULT_THEME_NAME.to_string()
}

fn default_light_theme_name() -> String {
    DEFAULT_LIGHT_THEME_NAME.to_string()
}

fn default_dark_theme_name() -> String {
    DEFAULT_DARK_THEME_NAME.to_string()
}

/// How the window looks.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Eq, PartialEq)]
#[serde(default)]
pub struct AppearanceConfig {
    /// The theme, or the light and dark themes that follow the system appearance.
    pub theme: ThemeConfig,
}

/// Which theme the window uses.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[serde(default)]
pub struct ThemeConfig {
    /// Always use `theme`, instead of following the system's light or dark appearance.
    pub theme_override: bool,
    /// The theme used when `theme_override` is set.
    #[serde(default = "default_theme_name")]
    pub theme: String,
    /// The theme used when the system appearance is light.
    #[serde(default = "default_light_theme_name")]
    pub light_theme: String,
    /// The theme used when the system appearance is dark.
    #[serde(default = "default_dark_theme_name")]
    pub dark_theme: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            theme_override: false,
            theme: default_theme_name(),
            light_theme: default_light_theme_name(),
            dark_theme: default_dark_theme_name(),
        }
    }
}

impl AppearanceConfig {
    /// The name of the theme to use, given whether the system appearance is dark.
    #[must_use]
    pub fn effective_theme(&self, is_dark: bool) -> &str {
        if self.theme.theme_override {
            &self.theme.theme
        } else if is_dark {
            &self.theme.dark_theme
        } else {
            &self.theme.light_theme
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn defaults_select_system_appearance() {
        let default = AppearanceConfig::default();
        let parsed: AppearanceConfig = toml::from_str("").unwrap();
        assert_eq!(parsed, default);
        assert!(!default.theme.theme_override);
        assert_eq!(default.theme.theme, DEFAULT_THEME_NAME);
        assert_eq!(default.theme.light_theme, "Catppuccin Latte");
        assert_eq!(default.theme.dark_theme, DEFAULT_THEME_NAME);
        assert_eq!(default.effective_theme(false), "Catppuccin Latte");
        assert_eq!(default.effective_theme(true), DEFAULT_THEME_NAME);
    }

    #[test]
    fn override_selects_global_theme() {
        let config: AppearanceConfig =
            toml::from_str("[theme]\ntheme = 'Catppuccin Mocha'\ntheme_override = true").unwrap();
        assert!(config.theme.theme_override);
        assert_eq!(config.effective_theme(false), "Catppuccin Mocha");
        assert_eq!(config.effective_theme(true), "Catppuccin Mocha");
    }

    #[test]
    fn system_appearance_selects_configured_themes() {
        let config: AppearanceConfig =
            toml::from_str("[theme]\nlight_theme = 'Default Light'\ndark_theme = 'Default Dark'").unwrap();
        assert_eq!(config.effective_theme(false), "Default Light");
        assert_eq!(config.effective_theme(true), "Default Dark");
    }

    #[rstest]
    #[case("")]
    #[case("[theme]\ntheme = 'Tokyo Night'")]
    #[case(
        "[theme]\ntheme = 'Default Light'\ntheme_override = false\nlight_theme = 'Catppuccin Latte'\ndark_theme = 'Default Dark'"
    )]
    #[case("[theme]\ntheme_override = true")]
    fn selection_survives_roundtrip(#[case] input: &str) {
        let config: AppearanceConfig = toml::from_str(input).unwrap();
        let serialized = toml::to_string(&config).unwrap();
        let restored: AppearanceConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(restored, config);
    }

    #[rstest]
    #[case("[theme]\ntheme_override = 'yes'")]
    #[case("[theme]\nlight_theme = 42")]
    fn invalid_theme_settings_are_rejected(#[case] input: &str) {
        assert!(toml::from_str::<AppearanceConfig>(input).is_err());
    }

    #[test]
    fn appearance_config_toml_roundtrip() {
        let toml_str = r#"
[theme]
theme = "Catppuccin Mocha"
"#;
        let parsed: AppearanceConfig = toml::from_str(toml_str).expect("valid TOML");
        assert_eq!(parsed.theme.theme, "Catppuccin Mocha");
        assert!(!parsed.theme.theme_override);
        assert_eq!(parsed.theme.dark_theme, default_dark_theme_name());
        assert_eq!(parsed.theme.light_theme, default_light_theme_name());
        // Settings of other features in the table are ignored.
        let other: AppearanceConfig = toml::from_str("content_font_size = 14\n[theme]\ntheme_override = true").unwrap();
        assert!(other.theme.theme_override);
    }
}
