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
use std::collections::BTreeMap;

/// How keys are written on macOS: `⇧⌘F` or `Shift+Cmd+F`. Other platforms
/// always use text.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ShortcutDisplay {
    /// The macOS modifier symbols, such as `⇧⌘F`.
    #[default]
    Symbols,
    /// Modifier names, such as `Shift+Cmd+F`.
    Text,
}

impl std::fmt::Display for ShortcutDisplay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Symbols => "symbols",
            Self::Text => "text",
        })
    }
}

/// Keyboard shortcuts, the `[shortcuts]` table of the configuration file: how
/// keys are written, and the shortcuts the user changed in `[shortcuts.keys]`.
///
/// Each key of `[shortcuts.keys]` is a shortcut id such as `view.zoom_in`, and
/// each value the list of accelerators that trigger it, such as `["Mod+K"]`.
/// Only shortcuts the user changed are stored: a missing id uses the platform
/// default, and an empty list leaves the shortcut unbound.
///
/// Values are kept as text and checked when the shortcuts are applied, so a
/// typo disables one entry rather than the whole file. Unknown ids are kept, so
/// a newer version's shortcuts survive running an older one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ShortcutsConfig {
    /// How the Keyboard shortcuts page and the menus write keys on macOS.
    pub display: ShortcutDisplay,
    /// The changed shortcuts: each id with its list of keys. An empty list
    /// removes the shortcut.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    keys: BTreeMap<String, Vec<String>>,
}

impl std::fmt::Display for ShortcutsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "keys written as {}", self.display)?;
        if self.keys.is_empty() {
            return f.write_str(", no shortcuts changed");
        }

        for (id, accelerators) in &self.keys {
            write!(f, "; {id} = [{}]", accelerators.join(", "))?;
        }

        Ok(())
    }
}

impl ShortcutsConfig {
    /// The accelerators stored for `id`, or `None` if it uses the default.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&[String]> {
        self.keys.get(id).map(Vec::as_slice)
    }

    /// Stores `accelerators` for `id`, or removes the override when
    /// `is_default` says they are the default.
    pub fn set(&mut self, id: &str, accelerators: Vec<String>, is_default: bool) {
        if is_default {
            self.keys.remove(id);
        } else {
            self.keys.insert(id.to_owned(), accelerators);
        }
    }

    /// Goes back to the default for `id`.
    pub fn reset(&mut self, id: &str) {
        self.keys.remove(id);
    }

    /// Goes back to the defaults for every shortcut.
    pub fn reset_all(&mut self) {
        self.keys.clear();
    }

    /// Whether no shortcut is changed.
    #[must_use]
    pub const fn has_no_overrides(&self) -> bool {
        self.keys.is_empty()
    }

    /// The stored overrides, by id.
    pub fn iter(&self) -> impl Iterator<Item = ShortcutOverride<'_>> {
        self.keys.iter().map(|(id, keys)| ShortcutOverride {
            id: id.as_str(),
            keys: keys.as_slice(),
        })
    }
}

/// One shortcut's stored accelerators, from [`ShortcutsConfig::iter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutOverride<'a> {
    /// The shortcut's id.
    pub id: &'a str,
    /// Its accelerators, as stored; empty leaves it unbound.
    pub keys: &'a [String],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
    struct Holder {
        #[serde(default)]
        shortcuts: ShortcutsConfig,
    }

    #[test]
    fn missing_table_means_defaults() {
        let holder: Holder = toml::from_str("").unwrap();
        assert!(holder.shortcuts.has_no_overrides());
        assert_eq!(holder.shortcuts.display, ShortcutDisplay::Symbols);
        assert!(!toml::to_string(&holder).unwrap().contains("keys"));
    }

    #[test]
    fn round_trips_display_overrides_and_unbound_entries() {
        let mut holder = Holder::default();
        holder.shortcuts.display = ShortcutDisplay::Text;
        holder
            .shortcuts
            .set("view.zoom_in", vec!["Mod+K".to_owned()], false);

        holder.shortcuts.set("go.top", Vec::new(), false);
        let text = toml::to_string(&holder).unwrap();
        assert!(text.contains("[shortcuts.keys]"), "{text}");
        let back: Holder = toml::from_str(&text).unwrap();
        assert_eq!(back, holder);
        assert_eq!(back.shortcuts.get("go.top"), Some(&[][..]));
    }

    #[test]
    fn keeps_unknown_ids_and_invalid_values() {
        let text = "[shortcuts.keys]\n\"future.thing\" = [\"Mod+J\"]\n\"view.zoom_in\" = [\"Mod+Nonsense\"]\n";
        let holder: Holder = toml::from_str(text).unwrap();
        assert_eq!(
            holder.shortcuts.get("future.thing"),
            Some(&["Mod+J".to_owned()][..])
        );
        assert_eq!(
            holder.shortcuts.get("view.zoom_in"),
            Some(&["Mod+Nonsense".to_owned()][..])
        );
        assert_eq!(holder.shortcuts.iter().count(), 2);
    }

    #[test]
    fn setting_the_default_removes_the_override() {
        let mut shortcuts = ShortcutsConfig::default();
        shortcuts.set("view.zoom_in", vec!["Mod+K".to_owned()], false);
        shortcuts.set("view.zoom_in", vec!["Mod+=".to_owned()], true);
        assert!(shortcuts.has_no_overrides());
        shortcuts.set("view.zoom_in", vec!["Mod+K".to_owned()], false);
        shortcuts.reset("view.zoom_in");
        assert!(shortcuts.has_no_overrides());
        shortcuts.set("a", Vec::new(), false);
        shortcuts.reset_all();
        assert!(shortcuts.has_no_overrides());
    }

    #[test]
    fn shortcuts_config_display_lists_changed_shortcuts() {
        let mut config = ShortcutsConfig::default();
        assert_eq!(
            config.to_string(),
            "keys written as symbols, no shortcuts changed"
        );

        config.set("view.zoom_in", vec!["Mod+K".into(), "F2".into()], false);
        assert_eq!(
            config.to_string(),
            "keys written as symbols; view.zoom_in = [Mod+K, F2]"
        );
    }
}
