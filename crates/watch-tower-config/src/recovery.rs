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

//! Reading a settings file as far as it can be read, and keeping the settings
//! of it that this version doesn't know.

use crate::Config;
use serde::Deserialize as _;
use toml::{Table, Value};

const RULES: &str = "highlight_rules";
const RULE_ID: &str = "id";
const REQUIRED_RULE_KEYS: [&str; 3] = [RULE_ID, "name", "pattern"];

/// A setting that was left out because its value couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableSetting {
    /// Its name in the file, with its tables, such as `log_view.ansi`.
    pub name: String,
    /// What is wrong with its value.
    pub error: String,
}

fn check(settings: Table) -> Result<(), String> {
    Config::deserialize(settings)
        .map(|_| ())
        .map_err(|err| err.to_string().trim().to_owned())
}

/// Takes the settings out of `file` that can't be read. The others can be read
/// without them.
pub fn take_unreadable(file: &mut Table) -> Vec<UnreadableSetting> {
    let mut unreadable = Vec::new();
    take_from_table(file, &mut Vec::new(), &mut unreadable);
    unreadable
}

fn take_from_table(table: &mut Table, parents: &mut Vec<String>, unreadable: &mut Vec<UnreadableSetting>) {
    table.retain(|key, value| {
        parents.push(key.to_owned());
        let kept = match value {
            Value::Table(inner) if check(nested(parents, Value::Table(Table::new()))).is_ok() => {
                take_from_table(inner, parents, unreadable);
                true
            }
            Value::Array(rules) if *parents == [RULES] => {
                take_from_rules(rules, unreadable);
                true
            }
            value => match check(nested(parents, value.clone())) {
                Ok(()) => true,
                Err(error) => {
                    unreadable.push(UnreadableSetting {
                        name: parents.join("."),
                        error,
                    });

                    false
                }
            },
        };

        parents.pop();
        kept
    });
}

fn nested(path: &[String], value: Value) -> Table {
    let mut value = value;
    for key in path.iter().skip(1).rev() {
        value = Value::Table(Table::from_iter([(key.clone(), value)]));
    }

    path.first()
        .map_or_else(Table::new, |key| Table::from_iter([(key.clone(), value)]))
}

fn take_from_rules(rules: &mut Vec<Value>, unreadable: &mut Vec<UnreadableSetting>) {
    let check_rule = |rule: Value| {
        check(Table::from_iter([(
            RULES.to_owned(),
            Value::Array(vec![rule]),
        )]))
    };

    let mut number = 0;
    rules.retain_mut(|rule| {
        number += 1;
        let name = format!("{RULES}[{number}]");
        if let Value::Table(rule) = rule {
            rule.retain(|key, value| {
                if REQUIRED_RULE_KEYS.contains(&key) {
                    return true;
                }

                let mut alone: Table = REQUIRED_RULE_KEYS
                    .iter()
                    .map(|key| ((*key).to_owned(), Value::String(String::new())))
                    .collect();

                alone.insert(key.to_owned(), value.clone());
                check_rule(Value::Table(alone))
                    .map_err(|error| {
                        unreadable.push(UnreadableSetting {
                            name: format!("{name}.{key}"),
                            error,
                        });
                    })
                    .is_ok()
            });
        }

        check_rule(rule.clone())
            .map_err(|error| unreadable.push(UnreadableSetting { name, error }))
            .is_ok()
    });
}

/// The settings in `file` that aren't in `known`, the same settings as this
/// version writes them.
pub fn unknown_settings(file: &Table, known: &Table) -> Table {
    let mut unknown = Table::new();
    for (key, value) in file {
        let kept = match (value, known.get(key)) {
            (Value::Table(table), Some(Value::Table(known))) => Value::Table(unknown_settings(table, known)),
            (Value::Array(rules), Some(Value::Array(known))) if key == RULES => {
                Value::Array(unknown_in_rules(rules, known))
            }
            (_, Some(_)) => continue,
            (value, None) => value.clone(),
        };

        let is_empty = match &kept {
            Value::Table(table) => table.is_empty(),
            Value::Array(rules) => key == RULES && rules.is_empty(),
            _ => false,
        };

        if !is_empty {
            unknown.insert(key.clone(), kept);
        }
    }

    unknown
}

fn rule_with_id<'a>(rules: impl IntoIterator<Item = &'a Value>, id: &Value) -> Option<&'a Table> {
    rules
        .into_iter()
        .filter_map(Value::as_table)
        .find(|rule| rule.get(RULE_ID) == Some(id))
}

fn unknown_in_rules(rules: &[Value], known: &[Value]) -> Vec<Value> {
    rules
        .iter()
        .filter_map(Value::as_table)
        .filter_map(|rule| {
            let id = rule.get(RULE_ID)?;
            let mut unknown = unknown_settings(rule, rule_with_id(known, id)?);
            if unknown.is_empty() {
                return None;
            }

            unknown.insert(RULE_ID.to_owned(), id.clone());
            Some(Value::Table(unknown))
        })
        .collect()
}

/// Adds `unknown` to `settings`, which win where both have a value.
pub fn add_unknown(settings: &mut Table, unknown: &Table) {
    for (key, value) in unknown {
        match (settings.get_mut(key), value) {
            (None, value) => {
                settings.insert(key.clone(), value.clone());
            }
            (Some(Value::Table(table)), Value::Table(unknown)) => add_unknown(table, unknown),
            (Some(Value::Array(rules)), Value::Array(unknown)) if key == RULES => {
                for rule in rules.iter_mut().filter_map(Value::as_table_mut) {
                    if let Some(unknown) = rule.get(RULE_ID).and_then(|id| rule_with_id(unknown, id)) {
                        add_unknown(rule, unknown);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        text.parse().expect("valid TOML")
    }

    fn names(unreadable: &[UnreadableSetting]) -> Vec<&str> {
        unreadable
            .iter()
            .map(|setting| setting.name.as_str())
            .collect()
    }

    #[test]
    fn only_unreadable_settings_are_taken_out() {
        let mut file = table(
            "locale = 42\nnumber_format = 'system'\n\
             [appearance.theme]\nmode = 'aurora'\ntheme = 'Tokyo Night'\n\
             [log_view]\nfont_size = 900\ntab_width = 8\n\
             [shortcuts.keys]\n'view.zoom_in' = ['Mod+K']\n'go.top' = 3\n\
             [future]\nvalue = 1\n",
        );

        let mut unreadable = take_unreadable(&mut file);
        unreadable.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(
            names(&unreadable),
            [
                "appearance.theme.mode",
                "locale",
                "log_view.font_size",
                "shortcuts.keys.go.top"
            ]
        );
        assert!(unreadable[0].error.contains("aurora"), "{unreadable:?}");

        let config = Config::deserialize(file).expect("the rest is readable");
        assert_eq!(config.appearance.theme.theme, "Tokyo Night");
        assert_eq!(config.locale.number_format.as_deref(), Some("system"));
        assert_eq!(config.log_view.tab_width, 8);
        assert!(config.shortcuts.get("view.zoom_in").is_some());
    }

    #[test]
    fn a_section_of_the_wrong_type_is_taken_out_whole() {
        let mut file = table("search = 'live'\nhighlight_rules = 1\n[editor]\nprogram = 'vim'\n[version]\nmajor = 1\n");
        let mut unreadable = take_unreadable(&mut file);
        unreadable.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(names(&unreadable), ["highlight_rules", "search", "version"]);
        let config = Config::deserialize(file).expect("the rest is readable");
        assert_eq!(config.editor.program, "vim");
    }

    #[test]
    fn a_rule_keeps_what_can_be_read_of_it() {
        let mut file = table(
            "[[highlight_rules]]\nid = 'a'\nname = 'A'\npattern = 'x'\nscope = 'word'\nbold = true\n\
             [[highlight_rules]]\nid = 'b'\nname = 'B'\n\
             [[highlight_rules]]\nid = 'c'\nname = 'C'\npattern = 'z'\n",
        );

        let unreadable = take_unreadable(&mut file);
        assert_eq!(
            names(&unreadable),
            ["highlight_rules[1].scope", "highlight_rules[2]"]
        );

        let config = Config::deserialize(file).expect("the rest is readable");
        let ids: Vec<_> = config
            .highlight_rules
            .iter()
            .map(|rule| rule.id.as_str())
            .collect();
        assert_eq!(ids, ["a", "c"]);
        assert!(config.highlight_rules[0].bold.is_on());
    }

    #[test]
    fn unknown_settings_are_added_without_replacing_known_ones() {
        let file = table(
            "top = 1\n[log_view]\nwrap = true\ntab_width = 2\n[new]\na = 1\n\
             [[highlight_rules]]\nid = 'a'\nname = 'A'\nunderline = true\n\
             [[highlight_rules]]\nid = 'b'\nname = 'B'\nunderline = true\n",
        );

        let known = table(
            "[log_view]\ntab_width = 2\n\
             [[highlight_rules]]\nid = 'a'\nname = 'A'\n\
             [[highlight_rules]]\nid = 'b'\nname = 'B'\n",
        );

        let unknown = unknown_settings(&file, &known);
        let mut saved = table("[log_view]\ntab_width = 8\n[[highlight_rules]]\nid = 'b'\nname = 'Renamed'\n");
        add_unknown(&mut saved, &unknown);
        assert_eq!(
            saved,
            table(
                "top = 1\n[log_view]\nwrap = true\ntab_width = 8\n[new]\na = 1\n\
                 [[highlight_rules]]\nid = 'b'\nname = 'Renamed'\nunderline = true\n",
            )
        );
        assert_eq!(unknown_settings(&known, &known), Table::new());
    }
}
