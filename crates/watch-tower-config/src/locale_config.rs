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
pub use watch_tower_localization::NumberFormat;

/// The `number_format` value that formats numbers for the system region.
pub const SYSTEM_NUMBER_FORMAT: &str = "system";

/// The display language and how numbers are formatted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LocaleConfig {
    /// The display language, such as `de`; absent to follow the system language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Absent to match the display language, `system` for the system region,
    /// or a locale such as `de-CH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_format: Option<String>,
    /// Whether line numbers use digit grouping, such as `1,234`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub group_line_numbers: Toggle,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl std::fmt::Display for LocaleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let language = self.locale.as_deref().unwrap_or("system");
        let numbers = self.number_format.as_deref().unwrap_or("the language's");
        write!(
            f,
            "language {language}, number format {numbers}, digit grouping {}",
            self.group_line_numbers
        )
    }
}

impl LocaleConfig {
    /// How numbers are formatted, read from the `number_format` setting.
    #[must_use]
    pub fn number_format(&self) -> NumberFormat<'_> {
        match self.number_format.as_deref().map(str::trim) {
            None | Some("") => NumberFormat::MatchLanguage,
            Some(SYSTEM_NUMBER_FORMAT) => NumberFormat::System,
            Some(locale) => NumberFormat::Locale(locale),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_roundtrips() {
        let default: LocaleConfig = toml::from_str("").unwrap();
        assert_eq!(default, LocaleConfig::default());
        let config: LocaleConfig = toml::from_str("locale = \"de-DE\"").unwrap();
        assert_eq!(config.locale.as_deref(), Some("de-DE"));
        assert_eq!(
            toml::from_str::<LocaleConfig>(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn number_format_settings_roundtrip() {
        let default = LocaleConfig::default();
        assert_eq!(default.number_format(), NumberFormat::MatchLanguage);
        assert_eq!(toml::to_string(&default).unwrap(), "");

        let system: LocaleConfig = toml::from_str("number_format = \"system\"").unwrap();
        assert_eq!(system.number_format(), NumberFormat::System);

        let config: LocaleConfig = toml::from_str("number_format = \"de-CH\"\ngroup_line_numbers = true").unwrap();
        assert_eq!(config.number_format(), NumberFormat::Locale("de-CH"));
        assert!(config.group_line_numbers.is_on());
        assert_eq!(
            toml::from_str::<LocaleConfig>(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn invalid_locale_type_is_a_parse_error() {
        assert!(toml::from_str::<LocaleConfig>("locale = 42").is_err());
    }

    #[test]
    fn locale_config_display_names_the_defaults() {
        assert_eq!(
            LocaleConfig::default().to_string(),
            "language system, number format the language's, digit grouping off"
        );
    }
}
