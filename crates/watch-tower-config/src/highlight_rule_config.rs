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
use watch_tower_localization::{english_text, translate};

const fn default_enabled() -> Toggle {
    Toggle::On
}

/// How a pattern matches text.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MatchOptions {
    /// The pattern is a regular expression rather than plain text.
    #[serde(default)]
    pub is_regex: Toggle,
    /// Letter case must match.
    #[serde(default)]
    pub case_sensitive: Toggle,
}

impl std::fmt::Display for MatchOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = if self.is_regex.is_on() {
            "regex"
        } else {
            "plain text"
        };

        let case = if self.case_sensitive.is_on() {
            "case-sensitive"
        } else {
            "ignoring case"
        };

        write!(f, "{kind}, {case}")
    }
}

/// What a highlight rule styles.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum HighlightScope {
    /// The whole row: tint, level stripe and text color, with the matched
    /// text emphasized.
    #[default]
    Row,
    /// Only the matched text: its color and background; the rest of the row
    /// is left as it is.
    Match,
}

/// A rule that styles log rows, or the text in them, that match a pattern;
/// one `[[highlight_rules]]` entry of the configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HighlightRuleConfig {
    /// A stable identifier, unique among the rules.
    pub id: String,
    /// The name the user gave the rule. A default rule that keeps its default
    /// name also has `name_key`, and is shown with that translation instead.
    pub name: String,
    /// The localization key of a default rule's name, so the name follows the
    /// display language. Cleared when the user renames the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_key: Option<String>,
    /// The text or regular expression to match.
    pub pattern: String,
    /// How `pattern` is matched, such as case sensitivity or as a regular expression.
    #[serde(flatten, default)]
    pub match_options: MatchOptions,
    /// Whether the rule is applied.
    #[serde(default = "default_enabled")]
    pub enabled: Toggle,
    /// The text color, as a color or a theme color; absent to keep the current color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    /// The background color, as a color or a theme color; absent to keep the current background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Whether the styled text is bold.
    #[serde(default)]
    pub bold: Toggle,
    /// Whether the rule styles the whole row or only the matched text.
    #[serde(default)]
    pub scope: HighlightScope,
}

impl HighlightRuleConfig {
    /// The name to show: the translated default name, or the user's own.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.name_key
            .as_deref()
            .map_or_else(|| self.name.clone(), |key| translate(key, None))
    }

    /// Renames the rule. A name that differs from the one shown replaces it
    /// and stops it following the display language.
    pub fn rename(&mut self, name: String) {
        if name != self.display_name() {
            self.name = name;
            self.name_key = None;
        }
    }
}

/// Returns the number for a new `rule-{n}` highlight rule.
///
/// The number is greater than the rule count and than every existing
/// `rule-{n}` id, so a new rule never reuses the id of an existing one.
#[must_use]
pub fn next_highlight_rule_number(rules: &[HighlightRuleConfig]) -> usize {
    rules
        .iter()
        .filter_map(|rule| rule.id.strip_prefix("rule-")?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        .max(rules.len())
        + 1
}

/// The highlight rules a new configuration starts with.
#[must_use]
pub fn default_highlight_rules() -> Vec<HighlightRuleConfig> {
    vec![
        HighlightRuleConfig {
            id: "default-error".to_string(),
            name: english_text("default-errors"),
            name_key: Some("default-errors".to_string()),
            pattern: r"\b(ERROR|FATAL|PANIC)\b".to_string(),
            match_options: MatchOptions {
                is_regex: Toggle::On,
                case_sensitive: Toggle::Off,
            },
            enabled: Toggle::Off,
            foreground: Some("theme:danger".to_string()),
            background: Some("theme:danger/10".to_string()),
            bold: Toggle::Off,
            scope: HighlightScope::Row,
        },
        HighlightRuleConfig {
            id: "default-warn".to_string(),
            name: english_text("default-warnings"),
            name_key: Some("default-warnings".to_string()),
            pattern: r"\b(WARN|WARNING)\b".to_string(),
            match_options: MatchOptions {
                is_regex: Toggle::On,
                case_sensitive: Toggle::Off,
            },
            enabled: Toggle::Off,
            foreground: Some("theme:warning".to_string()),
            background: Some("theme:warning/8".to_string()),
            bold: Toggle::Off,
            scope: HighlightScope::Row,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_with_id(id: &str) -> HighlightRuleConfig {
        HighlightRuleConfig {
            id: id.to_string(),
            name: id.to_string(),
            name_key: None,
            pattern: "x".to_string(),
            match_options: MatchOptions::default(),
            enabled: Toggle::On,
            foreground: None,
            background: None,
            bold: Toggle::Off,
            scope: HighlightScope::Row,
        }
    }

    #[test]
    fn next_rule_number_does_not_reuse_existing_ids() {
        assert_eq!(next_highlight_rule_number(&[]), 1);
        let defaults = default_highlight_rules();
        assert_eq!(next_highlight_rule_number(&defaults), 3);
        let rules = vec![
            rule_with_id("default-error"),
            rule_with_id("default-warn"),
            rule_with_id("rule-4"),
        ];

        assert_eq!(next_highlight_rule_number(&rules), 5);
        let rules = vec![rule_with_id("rule-x"), rule_with_id("rule-2")];
        assert_eq!(next_highlight_rule_number(&rules), 3);
    }

    #[test]
    fn default_rule_names_follow_the_display_language() {
        let rules = default_highlight_rules();
        assert_eq!(rules[0].name, "Errors");
        assert_eq!(rules[0].name_key.as_deref(), Some("default-errors"));
        assert_eq!(rules[1].name, "Warnings");
        assert_eq!(rules[1].name_key.as_deref(), Some("default-warnings"));
    }

    #[test]
    fn renaming_a_default_rule_drops_its_key() {
        let mut rule = default_highlight_rules().remove(0);
        rule.rename(rule.display_name());
        assert_eq!(rule.name_key.as_deref(), Some("default-errors"));
        rule.rename("Failures".to_string());
        assert_eq!(rule.name, "Failures");
        assert_eq!(rule.name_key, None);
        assert_eq!(rule.display_name(), "Failures");
    }

    #[test]
    fn rules_survive_roundtrip_with_optional_fields_left_out() {
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct Holder {
            highlight_rules: Vec<HighlightRuleConfig>,
        }

        let holder = Holder {
            highlight_rules: vec![default_highlight_rules().remove(0), rule_with_id("rule-3")],
        };

        let text = toml::to_string(&holder).unwrap();
        assert!(text.contains("is_regex = true"), "{text}");
        let restored: Holder = toml::from_str(&text).unwrap();
        assert_eq!(restored, holder);
        let minimal: Holder = toml::from_str("[[highlight_rules]]\nid = 'a'\nname = 'A'\npattern = 'x'").unwrap();
        assert_eq!(
            minimal.highlight_rules,
            [HighlightRuleConfig {
                name: "A".to_string(),
                ..rule_with_id("a")
            }]
        );
    }

    #[test]
    fn match_options_display_for_the_log() {
        let options = MatchOptions {
            is_regex: Toggle::On,
            case_sensitive: Toggle::Off,
        };

        assert_eq!(options.to_string(), "regex, ignoring case");
    }
}
