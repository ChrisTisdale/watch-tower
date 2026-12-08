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

//! Keyboard shortcut accelerators, such as `Mod+Shift+F`.
//!
//! This is the portable text form stored in the configuration file, and its
//! translation to GPUI keystrokes and to the label shown on each platform.

use gpui_kit::Keystroke;
use std::fmt::{self, Display};
use std::str::FromStr;
use watch_tower_config::ShortcutDisplay;

/// The desktop platform whose conventions apply to shortcuts.
///
/// Every function that depends on the platform takes one of these rather than
/// asking the host, so the rules for all three can be tested on any of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutOs {
    Mac,
    Windows,
    Linux,
}

impl ShortcutOs {
    /// All platforms, for tests and for checking defaults.
    pub const ALL: [Self; 3] = [Self::Mac, Self::Windows, Self::Linux];

    /// The platform this build runs on. BSDs follow the Linux conventions.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// A modifier key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    /// `Mod`: Cmd on macOS and Ctrl elsewhere, so one default reads naturally
    /// on every platform. Only in [`AccelModifiers`].
    Primary = 1,
    Ctrl = 2,
    Alt = 4,
    Shift = 8,
    /// Cmd on macOS, the Windows key on Windows, Super on Linux.
    Super = 16,
}

impl Modifier {
    /// The modifier's bit in a [`ModifierSet`].
    const fn bit(self) -> u8 {
        match self {
            Self::Primary => 1,
            Self::Ctrl => 2,
            Self::Alt => 4,
            Self::Shift => 8,
            Self::Super => 16,
        }
    }
}

/// A set of modifier keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ModifierSet(u8);

impl ModifierSet {
    /// No modifiers.
    pub const NONE: Self = Self(0);

    #[must_use]
    pub const fn has(self, modifier: Modifier) -> bool {
        self.0 & modifier.bit() != 0
    }

    #[must_use]
    pub const fn with(self, modifier: Modifier) -> Self {
        Self(self.0 | modifier.bit())
    }

    /// The set with `modifier` added when `held`.
    #[must_use]
    pub const fn with_if(self, modifier: Modifier, held: bool) -> Self {
        if held { self.with(modifier) } else { self }
    }
}

/// The modifier keys of an accelerator, as written in the configuration file,
/// where `Mod` may stand for Cmd or Ctrl.
pub type AccelModifiers = ModifierSet;

/// The modifiers an accelerator stands for on one platform, after `Mod` is
/// resolved. Two accelerators clash on a platform when these and the key match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ResolvedModifiers(ModifierSet);

impl ResolvedModifiers {
    #[must_use]
    pub const fn ctrl(self) -> bool {
        self.0.has(Modifier::Ctrl)
    }

    #[must_use]
    pub const fn alt(self) -> bool {
        self.0.has(Modifier::Alt)
    }

    #[must_use]
    pub const fn shift(self) -> bool {
        self.0.has(Modifier::Shift)
    }

    /// Cmd on macOS, the Windows key on Windows, Super on Linux.
    #[must_use]
    pub const fn platform(self) -> bool {
        self.0.has(Modifier::Super)
    }

    /// Whether any modifier other than Shift is held.
    #[must_use]
    pub const fn has_command_modifier(self) -> bool {
        self.ctrl() || self.alt() || self.platform()
    }
}

/// Named keys: the name in the configuration file, then GPUI's name.
const NAMED_KEYS: &[(&str, &str)] = &[
    ("Up", "up"),
    ("Down", "down"),
    ("Left", "left"),
    ("Right", "right"),
    ("Home", "home"),
    ("End", "end"),
    ("PageUp", "pageup"),
    ("PageDown", "pagedown"),
    ("Tab", "tab"),
    ("Enter", "enter"),
    ("Escape", "escape"),
    ("Space", "space"),
    ("Backspace", "backspace"),
    ("Delete", "delete"),
    ("Insert", "insert"),
    ("Plus", "+"),
];

/// Punctuation keys, written as themselves in both forms.
const PUNCTUATION: &str = ",./;'[]\\`=-";

/// A key that can't be written in an accelerator, or a malformed accelerator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidAccelerator(pub String);

impl Display for InvalidAccelerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid shortcut \"{}\"", self.0)
    }
}

impl std::error::Error for InvalidAccelerator {}

/// One keystroke with modifiers, such as `Mod+Shift+F`. Chords of several
/// keystrokes are not supported.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Accelerator {
    pub modifiers: AccelModifiers,
    /// GPUI's lower-case key name, such as `f`, `pageup`, `f5` or `,`.
    key: String,
}

/// The GPUI name for a key written as `name` in an accelerator.
fn gpui_key_from_name(name: &str) -> Option<String> {
    if let Some((_, gpui)) = NAMED_KEYS
        .iter()
        .find(|(stored, _)| stored.eq_ignore_ascii_case(name))
    {
        return Some((*gpui).to_owned());
    }
    let mut chars = name.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ch.is_ascii_alphanumeric() || PUNCTUATION.contains(ch) {
            return Some(ch.to_ascii_lowercase().to_string());
        }
        return None;
    }
    let number = name.strip_prefix('F').or_else(|| name.strip_prefix('f'))?;
    let number: u8 = number.parse().ok()?;
    (1..=24).contains(&number).then(|| format!("f{number}"))
}

/// The configuration-file name of a GPUI key name.
fn name_from_gpui_key(key: &str) -> String {
    if let Some((stored, _)) = NAMED_KEYS.iter().find(|(_, gpui)| *gpui == key) {
        return (*stored).to_owned();
    }
    if key.len() > 1
        && let Some(number) = key.strip_prefix('f')
    {
        return format!("F{number}");
    }
    key.to_ascii_uppercase()
}

impl Accelerator {
    /// An accelerator for `key` (a configuration-file key name) with `modifiers`.
    ///
    /// # Errors
    /// Returns [`InvalidAccelerator`] if `key` isn't a key an accelerator can use.
    pub fn new(modifiers: AccelModifiers, key: &str) -> Result<Self, InvalidAccelerator> {
        let key = gpui_key_from_name(key).ok_or_else(|| InvalidAccelerator(key.to_owned()))?;
        Ok(Self { modifiers, key })
    }

    /// GPUI's name for the key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Whether the key is a function key, F1 to F24.
    #[must_use]
    pub fn is_function_key(&self) -> bool {
        self.key.len() > 1 && self.key.starts_with('f') && self.key[1..].chars().all(|c| c.is_ascii_digit())
    }

    /// Whether the key types a character when pressed without modifiers.
    #[must_use]
    pub fn is_printable(&self) -> bool {
        self.key == "space" || self.key == "+" || self.key.chars().count() == 1
    }

    /// The modifiers this accelerator stands for on `os`.
    #[must_use]
    pub const fn resolved_modifiers(&self, os: ShortcutOs) -> ResolvedModifiers {
        let m = self.modifiers;
        let primary = m.has(Modifier::Primary);
        let is_mac = matches!(os, ShortcutOs::Mac);
        ResolvedModifiers(
            ModifierSet::NONE
                .with_if(
                    Modifier::Ctrl,
                    m.has(Modifier::Ctrl) || (primary && !is_mac),
                )
                .with_if(Modifier::Alt, m.has(Modifier::Alt))
                .with_if(Modifier::Shift, m.has(Modifier::Shift))
                .with_if(
                    Modifier::Super,
                    m.has(Modifier::Super) || (primary && is_mac),
                ),
        )
    }

    /// The keys pressed on `os`: two accelerators clash there when these match.
    #[must_use]
    pub fn resolved(&self, os: ShortcutOs) -> (ResolvedModifiers, &str) {
        (self.resolved_modifiers(os), &self.key)
    }

    /// Whether this and `other` are the same keys on `os`.
    #[must_use]
    pub fn same_keys(&self, other: &Self, os: ShortcutOs) -> bool {
        self.resolved(os) == other.resolved(os)
    }

    /// The GPUI keystroke string on `os`, such as `cmd-shift-f`.
    #[must_use]
    pub fn to_gpui(&self, os: ShortcutOs) -> String {
        let m = self.resolved_modifiers(os);
        let mut out = String::new();
        for (held, name) in [
            (m.ctrl(), "ctrl-"),
            (m.alt(), "alt-"),
            (m.shift(), "shift-"),
            (m.platform(), "cmd-"),
        ] {
            if held {
                out.push_str(name);
            }
        }
        out.push_str(&self.key);
        out
    }

    /// The accelerator for a keystroke captured on `os`, or `None` for a
    /// modifier key on its own or a key an accelerator can't use.
    ///
    /// On macOS Cmd is stored as `Mod`. Elsewhere Ctrl stays `Ctrl`, so a
    /// shortcut recorded there doesn't turn into a Cmd shortcut on a Mac.
    #[must_use]
    pub fn from_keystroke(keystroke: &Keystroke, os: ShortcutOs) -> Option<Self> {
        let key = keystroke.key.to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "shift" | "control" | "alt" | "platform" | "function" | "capslock" | ""
        ) {
            return None;
        }
        let m = keystroke.modifiers;
        let is_mac = matches!(os, ShortcutOs::Mac);
        let modifiers = AccelModifiers::default()
            .with_if(Modifier::Primary, is_mac && m.platform)
            .with_if(Modifier::Ctrl, m.control)
            .with_if(Modifier::Alt, m.alt)
            .with_if(Modifier::Shift, m.shift)
            .with_if(Modifier::Super, !is_mac && m.platform);
        let name = name_from_gpui_key(&key);
        Self::new(modifiers, &name).ok()
    }

    /// The label shown to the user on `os`: `⇧⌘F` on macOS (or
    /// `Shift+Cmd+F` when `style` asks for text), `Ctrl+Shift+F` elsewhere.
    #[must_use]
    pub fn display(&self, os: ShortcutOs, style: ShortcutDisplay) -> String {
        let m = self.resolved_modifiers(os);
        if matches!(os, ShortcutOs::Mac) && style == ShortcutDisplay::Text {
            let mut parts: Vec<String> = [
                (m.ctrl(), "Control"),
                (m.alt(), "Option"),
                (m.shift(), "Shift"),
                (m.platform(), "Cmd"),
            ]
            .into_iter()
            .filter(|(held, _)| *held)
            .map(|(_, name)| name.to_owned())
            .collect();
            parts.push(self.mac_key_word());
            return parts.join("+");
        }
        if matches!(os, ShortcutOs::Mac) {
            let mut out = String::new();
            for (held, glyph) in [(m.ctrl(), '⌃'), (m.alt(), '⌥'), (m.shift(), '⇧'), (m.platform(), '⌘')] {
                if held {
                    out.push(glyph);
                }
            }
            out.push_str(&self.mac_key_label());
            return out;
        }
        let platform = if matches!(os, ShortcutOs::Windows) {
            "Win"
        } else {
            "Super"
        };
        let mut parts: Vec<String> = Vec::new();
        for (held, name) in [
            (m.ctrl(), "Ctrl"),
            (m.alt(), "Alt"),
            (m.shift(), "Shift"),
            (m.platform(), platform),
        ] {
            if held {
                parts.push(name.to_owned());
            }
        }
        parts.push(self.pc_key_label());
        parts.join("+")
    }

    fn mac_key_label(&self) -> String {
        let glyph = match self.key.as_str() {
            "up" => "↑",
            "down" => "↓",
            "left" => "←",
            "right" => "→",
            "enter" => "↩",
            "escape" => "⎋",
            "tab" => "⇥",
            "backspace" => "⌫",
            "delete" => "⌦",
            "pageup" => "⇞",
            "pagedown" => "⇟",
            "home" => "↖",
            "end" => "↘",
            "space" => "Space",
            _ => return self.pc_key_label(),
        };
        glyph.to_owned()
    }

    /// A key written as a word on macOS: arrows and Return by name.
    fn mac_key_word(&self) -> String {
        match self.key.as_str() {
            "up" => "Up".to_owned(),
            "down" => "Down".to_owned(),
            "left" => "Left".to_owned(),
            "right" => "Right".to_owned(),
            "enter" => "Return".to_owned(),
            _ => self.pc_key_label(),
        }
    }

    fn pc_key_label(&self) -> String {
        match self.key.as_str() {
            "pageup" => "PgUp".to_owned(),
            "pagedown" => "PgDn".to_owned(),
            "escape" => "Esc".to_owned(),
            "delete" => "Del".to_owned(),
            "insert" => "Ins".to_owned(),
            "+" => "+".to_owned(),
            key => name_from_gpui_key(key),
        }
    }
}

impl FromStr for Accelerator {
    type Err = InvalidAccelerator;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidAccelerator(source.to_owned());
        let parts: Vec<&str> = source.split('+').map(str::trim).collect();
        let (key, modifier_names) = parts.split_last().ok_or_else(invalid)?;
        if key.is_empty() {
            return Err(invalid());
        }
        let mut modifiers = AccelModifiers::default();
        for name in modifier_names {
            let modifier = match name.to_ascii_lowercase().as_str() {
                "mod" | "primary" => Modifier::Primary,
                "ctrl" | "control" => Modifier::Ctrl,
                "alt" | "option" | "opt" => Modifier::Alt,
                "shift" => Modifier::Shift,
                "super" | "cmd" | "command" | "win" | "meta" => Modifier::Super,
                _ => return Err(invalid()),
            };
            if modifiers.has(modifier) {
                return Err(invalid());
            }
            modifiers = modifiers.with(modifier);
        }
        Self::new(modifiers, key).map_err(|_| invalid())
    }
}

impl Display for Accelerator {
    /// The canonical configuration-file form, such as `Mod+Shift+F`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        for (modifier, name) in [
            (Modifier::Primary, "Mod+"),
            (Modifier::Ctrl, "Ctrl+"),
            (Modifier::Alt, "Alt+"),
            (Modifier::Shift, "Shift+"),
            (Modifier::Super, "Super+"),
        ] {
            if m.has(modifier) {
                f.write_str(name)?;
            }
        }
        f.write_str(&name_from_gpui_key(&self.key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::OperatingSystem;
    use rstest::rstest;

    #[rstest]
    #[case("Mod+Shift+F", "Mod+Shift+F")]
    #[case("ctrl+tab", "Ctrl+Tab")]
    #[case("Mod+Plus", "Mod+Plus")]
    #[case("F5", "F5")]
    #[case("Mod+PageDown", "Mod+PageDown")]
    #[case("Shift+Mod+g", "Mod+Shift+G")]
    #[case("Cmd+Option+K", "Alt+Super+K")]
    #[case("Mod+-", "Mod+-")]
    #[case("Mod+=", "Mod+=")]
    #[case("Mod+Shift+]", "Mod+Shift+]")]
    #[case(" Mod + , ", "Mod+,")]
    fn parses_and_formats(#[case] source: &str, #[case] canonical: &str) {
        let accel: Accelerator = source.parse().unwrap();
        assert_eq!(accel.to_string(), canonical);
        assert_eq!(canonical.parse::<Accelerator>().unwrap(), accel);
    }

    #[rstest]
    #[case("")]
    #[case("Mod+")]
    #[case("Shift")]
    #[case("Mod+Foo")]
    #[case("Mod+K+J")]
    #[case("Mod+Mod+K")]
    #[case("F25")]
    #[case("Mod+é")]
    fn rejects_invalid(#[case] source: &str) {
        assert!(source.parse::<Accelerator>().is_err());
    }

    #[rstest]
    #[case("Mod+Shift+F", ShortcutOs::Mac, "shift-cmd-f")]
    #[case("Mod+Shift+F", ShortcutOs::Windows, "ctrl-shift-f")]
    #[case("Mod+Shift+F", ShortcutOs::Linux, "ctrl-shift-f")]
    #[case("Ctrl+Tab", ShortcutOs::Mac, "ctrl-tab")]
    #[case("Mod+-", ShortcutOs::Linux, "ctrl--")]
    #[case("Mod+Plus", ShortcutOs::Mac, "cmd-+")]
    #[case("Super+L", ShortcutOs::Linux, "cmd-l")]
    #[case("F", ShortcutOs::Mac, "f")]
    fn translates_to_gpui(#[case] source: &str, #[case] os: ShortcutOs, #[case] expected: &str) {
        let accel: Accelerator = source.parse().unwrap();
        let gpui = accel.to_gpui(os);
        assert_eq!(gpui, expected);
        let gpui_os = match os {
            ShortcutOs::Mac => OperatingSystem::Mac,
            ShortcutOs::Windows => OperatingSystem::Windows,
            ShortcutOs::Linux => OperatingSystem::Linux,
        };
        assert!(Keystroke::parse_with_os(&gpui, gpui_os).is_ok());
    }

    #[rstest]
    #[case("Mod+Shift+F", ShortcutOs::Mac, "⇧⌘F")]
    #[case("Ctrl+Mod+F", ShortcutOs::Mac, "⌃⌘F")]
    #[case("Mod+Up", ShortcutOs::Mac, "⌘↑")]
    #[case("Mod+Shift+F", ShortcutOs::Windows, "Ctrl+Shift+F")]
    #[case("Mod+Super+K", ShortcutOs::Linux, "Ctrl+Super+K")]
    #[case("Mod+Super+K", ShortcutOs::Windows, "Ctrl+Win+K")]
    #[case("Mod+PageDown", ShortcutOs::Linux, "Ctrl+PgDn")]
    #[case("Escape", ShortcutOs::Windows, "Esc")]
    fn displays_per_platform(#[case] source: &str, #[case] os: ShortcutOs, #[case] expected: &str) {
        let accel = source.parse::<Accelerator>().unwrap();
        assert_eq!(accel.display(os, ShortcutDisplay::Symbols), expected);
        if os != ShortcutOs::Mac {
            assert_eq!(accel.display(os, ShortcutDisplay::Text), expected);
        }
    }

    #[rstest]
    #[case("Mod+Shift+F", "Shift+Cmd+F")]
    #[case("Ctrl+Alt+Shift+Mod+F", "Control+Option+Shift+Cmd+F")]
    #[case("Mod+Up", "Cmd+Up")]
    #[case("Alt+Down", "Option+Down")]
    #[case("Mod+Enter", "Cmd+Return")]
    #[case("F5", "F5")]
    fn displays_text_on_mac(#[case] source: &str, #[case] expected: &str) {
        let accel = source.parse::<Accelerator>().unwrap();
        assert_eq!(
            accel.display(ShortcutOs::Mac, ShortcutDisplay::Text),
            expected
        );
    }

    #[rstest]
    #[case("cmd-k", ShortcutOs::Mac, "Mod+K")]
    #[case("ctrl-k", ShortcutOs::Mac, "Ctrl+K")]
    #[case("ctrl-shift-k", ShortcutOs::Linux, "Ctrl+Shift+K")]
    #[case("cmd-k", ShortcutOs::Windows, "Super+K")]
    #[case("alt-pagedown", ShortcutOs::Windows, "Alt+PageDown")]
    #[case("f5", ShortcutOs::Linux, "F5")]
    fn captures_keystrokes(#[case] keystroke: &'static str, #[case] os: ShortcutOs, #[case] expected: &str) {
        let accel = Accelerator::from_keystroke(&Keystroke::parse(keystroke).unwrap(), os).unwrap();
        assert_eq!(accel.to_string(), expected);
    }

    #[test]
    fn ignores_modifier_only_keystrokes() {
        assert!(Accelerator::from_keystroke(&Keystroke::parse("shift").unwrap(), ShortcutOs::Mac).is_none());
        assert!(Accelerator::from_keystroke(&Keystroke::parse("ctrl").unwrap(), ShortcutOs::Linux).is_none());
    }

    #[test]
    fn mod_and_ctrl_are_the_same_keys_off_mac() {
        let a: Accelerator = "Mod+K".parse().unwrap();
        let b: Accelerator = "Ctrl+K".parse().unwrap();
        assert!(a.same_keys(&b, ShortcutOs::Linux));
        assert!(a.same_keys(&b, ShortcutOs::Windows));
        assert!(!a.same_keys(&b, ShortcutOs::Mac));
    }
}
