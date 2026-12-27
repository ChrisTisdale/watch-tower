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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct AppearanceConfig {
    /// The theme, or the light and dark themes that follow the system appearance.
    pub theme: ThemeConfig,
}

impl std::fmt::Display for AppearanceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "theme: {}", self.theme)
    }
}

/// What decides the theme the window uses.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ThemeSource {
    /// The desktop's own colors and fonts. Where it has none to offer, the
    /// same as `System`.
    #[default]
    Desktop,
    /// The light or the dark theme, following the system appearance.
    System,
    /// Always the same theme.
    Fixed,
}

impl std::fmt::Display for ThemeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Desktop => "desktop",
            Self::System => "system",
            Self::Fixed => "fixed",
        })
    }
}

impl ThemeSource {
    /// The source in effect, given whether the desktop has a theme to offer.
    #[must_use]
    pub const fn resolve(self, desktop_has_theme: bool) -> Self {
        match self {
            Self::Desktop if !desktop_has_theme => Self::System,
            source => source,
        }
    }
}

/// Which theme the window uses.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ThemeConfig {
    /// What decides the theme.
    pub mode: ThemeSource,
    /// The theme used when `mode` is `fixed`.
    #[serde(default = "default_theme_name")]
    pub theme: String,
    /// The theme used when the system appearance is light.
    #[serde(default = "default_light_theme_name")]
    pub light_theme: String,
    /// The theme used when the system appearance is dark.
    #[serde(default = "default_dark_theme_name")]
    pub dark_theme: String,
}

impl std::fmt::Display for ThemeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.mode {
            ThemeSource::Fixed => write!(f, "fixed, {}", self.theme),
            ThemeSource::Desktop | ThemeSource::System => write!(
                f,
                "{}, light {}, dark {}",
                self.mode, self.light_theme, self.dark_theme
            ),
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            mode: ThemeSource::default(),
            theme: default_theme_name(),
            light_theme: default_light_theme_name(),
            dark_theme: default_dark_theme_name(),
        }
    }
}

impl AppearanceConfig {
    /// The name of the theme to use when the desktop's own isn't, given
    /// whether the system appearance is dark.
    #[must_use]
    pub fn effective_theme(&self, is_dark: bool) -> &str {
        if self.theme.mode == ThemeSource::Fixed {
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
        assert_eq!(default.theme.mode, ThemeSource::Desktop);
        assert_eq!(default.theme.theme, DEFAULT_THEME_NAME);
        assert_eq!(default.theme.light_theme, "Catppuccin Latte");
        assert_eq!(default.theme.dark_theme, DEFAULT_THEME_NAME);
        assert_eq!(default.effective_theme(false), "Catppuccin Latte");
        assert_eq!(default.effective_theme(true), DEFAULT_THEME_NAME);
    }

    #[rstest]
    #[case(ThemeSource::Desktop, true, ThemeSource::Desktop)]
    #[case(ThemeSource::Desktop, false, ThemeSource::System)]
    #[case(ThemeSource::System, true, ThemeSource::System)]
    #[case(ThemeSource::Fixed, true, ThemeSource::Fixed)]
    #[case(ThemeSource::Fixed, false, ThemeSource::Fixed)]
    fn desktop_mode_needs_a_desktop_theme(
        #[case] mode: ThemeSource,
        #[case] desktop_has_theme: bool,
        #[case] expected: ThemeSource,
    ) {
        assert_eq!(mode.resolve(desktop_has_theme), expected);
    }

    #[test]
    fn fixed_mode_selects_one_theme() {
        let config: AppearanceConfig = toml::from_str("[theme]\ntheme = 'Catppuccin Mocha'\nmode = 'fixed'").unwrap();
        assert_eq!(config.theme.mode, ThemeSource::Fixed);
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
        "[theme]\ntheme = 'Default Light'\nmode = 'system'\nlight_theme = 'Catppuccin Latte'\ndark_theme = 'Default Dark'"
    )]
    #[case("[theme]\nmode = 'fixed'")]
    #[case("[theme]\nmode = 'desktop'")]
    fn selection_survives_roundtrip(#[case] input: &str) {
        let config: AppearanceConfig = toml::from_str(input).unwrap();
        let serialized = toml::to_string(&config).unwrap();
        let restored: AppearanceConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(restored, config);
    }

    #[rstest]
    #[case("[theme]\nmode = 'sometimes'")]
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
        assert_eq!(parsed.theme.mode, ThemeSource::Desktop);
        assert_eq!(parsed.theme.dark_theme, default_dark_theme_name());
        assert_eq!(parsed.theme.light_theme, default_light_theme_name());
    }

    #[test]
    fn theme_config_displays_the_themes_in_use() {
        let mut theme = ThemeConfig {
            mode: ThemeSource::System,
            theme: "Fixed One".into(),
            light_theme: "Light".into(),
            dark_theme: "Dark".into(),
        };

        assert_eq!(theme.to_string(), "system, light Light, dark Dark");
        theme.mode = ThemeSource::Fixed;
        assert_eq!(theme.to_string(), "fixed, Fixed One");
    }
}
