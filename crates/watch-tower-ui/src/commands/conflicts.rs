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

//! Checks whether keys can be given to a shortcut: whether the operating system
//! or a fixed shortcut needs them, whether another shortcut uses them, and
//! whether they would get in the way of typing.

use crate::commands::accelerator::{Accelerator, ShortcutOs};
use crate::commands::registry::{EffectiveShortcut, ShortcutDef};

/// The outcome of checking keys for a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The keys can be used.
    Ok,
    /// The shortcut already has these keys.
    AlreadyAssigned,
    /// The keys can be used, with a caveat to show the user.
    Warn(Warning),
    /// The keys can't be used.
    Blocked(BlockReason),
    /// Another shortcut, which the user may change, uses the keys.
    Conflict(&'static ShortcutDef),
}

/// A caveat about keys that can still be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// Text fields use the keys for editing, so the shortcut won't fire while
    /// typing in one.
    ShadowedInTextFields,
    /// On macOS, Option with a character key types a special character.
    TypesCharacter,
    /// The desktop may be set up to use the keys.
    SystemMayUse,
}

/// Why keys can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    /// A key without Ctrl, Alt or Cmd would stop it being typed in text
    /// fields.
    NeedsModifier,
    /// The operating system uses the keys.
    ReservedBySystem,
    /// A standard shortcut that can't be changed uses the keys.
    UsedByFixedShortcut(&'static ShortcutDef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Block,
    Warn,
}

use Severity::{Block, Warn};

/// Keys the operating system or its standard conventions use, on each platform.
const fn reserved(os: ShortcutOs) -> &'static [(&'static str, Severity)] {
    match os {
        ShortcutOs::Mac => &[
            ("Mod+Q", Block),
            ("Mod+W", Block),
            ("Mod+M", Block),
            ("Mod+H", Block),
            ("Mod+Alt+H", Block),
            ("Mod+C", Block),
            ("Mod+V", Block),
            ("Mod+X", Block),
            ("Mod+A", Block),
            ("Mod+Z", Block),
            ("Mod+Shift+Z", Block),
            ("Mod+Tab", Block),
            ("Mod+Shift+Tab", Block),
            ("Mod+Space", Block),
            ("Mod+`", Block),
            ("Ctrl+Mod+F", Block),
            ("Ctrl+Mod+Q", Block),
            ("Ctrl+Mod+Space", Block),
            ("Mod+Alt+Escape", Block),
            ("Mod+Alt+D", Block),
            ("Mod+Shift+3", Block),
            ("Mod+Shift+4", Block),
            ("Mod+Shift+5", Block),
            ("Ctrl+Up", Warn),
            ("Ctrl+Down", Warn),
            ("Ctrl+Left", Warn),
            ("Ctrl+Right", Warn),
            ("Ctrl+Space", Warn),
            ("F11", Warn),
        ],
        ShortcutOs::Windows => &[
            ("Alt+F4", Block),
            ("Ctrl+C", Block),
            ("Ctrl+V", Block),
            ("Ctrl+X", Block),
            ("Ctrl+A", Block),
            ("Ctrl+Z", Block),
            ("Ctrl+Y", Block),
            ("Alt+Tab", Block),
            ("Alt+Shift+Tab", Block),
            ("Alt+Space", Block),
            ("Alt+Escape", Block),
            ("Ctrl+Escape", Block),
            ("Ctrl+Shift+Escape", Block),
            ("Ctrl+Alt+Delete", Block),
            ("F10", Warn),
        ],
        ShortcutOs::Linux => &[
            ("Ctrl+Q", Block),
            ("Ctrl+W", Block),
            ("Ctrl+C", Block),
            ("Ctrl+V", Block),
            ("Ctrl+X", Block),
            ("Ctrl+A", Block),
            ("Ctrl+Z", Block),
            ("Ctrl+Shift+Z", Block),
            ("Alt+F4", Block),
            ("Alt+Tab", Block),
            ("Alt+Shift+Tab", Block),
            ("Alt+Space", Block),
            ("Alt+F2", Block),
            ("Ctrl+Alt+Delete", Block),
            ("Ctrl+Alt+T", Block),
            ("Ctrl+Alt+Up", Warn),
            ("Ctrl+Alt+Down", Warn),
            ("Ctrl+Alt+Left", Warn),
            ("Ctrl+Alt+Right", Warn),
        ],
    }
}

/// How the operating system treats `accel`, if it uses it.
fn system_severity(accel: &Accelerator, os: ShortcutOs) -> Option<Severity> {
    // Windows and most Linux desktops keep the Windows/Super key for themselves.
    if !matches!(os, ShortcutOs::Mac) && accel.resolved_modifiers(os).platform() {
        return Some(Block);
    }
    reserved(os).iter().find_map(|(text, severity)| {
        text.parse::<Accelerator>()
            .ok()
            .filter(|reserved| reserved.same_keys(accel, os))
            .map(|_| *severity)
    })
}

/// Keys that edit text or move the cursor in a text field.
fn is_typing_key(accel: &Accelerator) -> bool {
    accel.is_printable()
        || matches!(
            accel.key(),
            "up" | "down"
                | "left"
                | "right"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "tab"
                | "enter"
                | "backspace"
                | "delete"
        )
}

/// Why `accel` can never be given to `target`, if it can't.
fn block_reason(
    accel: &Accelerator,
    target: &ShortcutDef,
    effective: &[EffectiveShortcut],
    os: ShortcutOs,
) -> Option<BlockReason> {
    let modifiers = accel.resolved_modifiers(os);
    if target.scope.reaches_text_fields()
        && !modifiers.has_command_modifier()
        && !accel.is_function_key()
        && is_typing_key(accel)
    {
        return Some(BlockReason::NeedsModifier);
    }
    if let Some(fixed) = effective.iter().find(|other| {
        other.def.id != target.id
            && other.def.is_fixed(os)
            && other.def.scope.overlaps(target.scope)
            && other.accelerators.iter().any(|k| k.same_keys(accel, os))
    }) {
        return Some(BlockReason::UsedByFixedShortcut(fixed.def));
    }
    (system_severity(accel, os) == Some(Block)).then_some(BlockReason::ReservedBySystem)
}

/// Whether `accel` can never be given to `target`.
#[must_use]
pub fn is_blocked(accel: &Accelerator, target: &ShortcutDef, effective: &[EffectiveShortcut], os: ShortcutOs) -> bool {
    block_reason(accel, target, effective, os).is_some()
}

/// Checks `candidate` as a new key for `target`, given every shortcut's keys
/// in `effective` and the keys text fields use in `shadowed_in_text_fields`.
#[must_use]
pub fn validate(
    candidate: &Accelerator,
    target: &'static ShortcutDef,
    effective: &[EffectiveShortcut],
    shadowed_in_text_fields: &[Accelerator],
    os: ShortcutOs,
) -> Verdict {
    if effective
        .iter()
        .find(|s| s.def.id == target.id)
        .is_some_and(|s| s.accelerators.iter().any(|k| k.same_keys(candidate, os)))
    {
        return Verdict::AlreadyAssigned;
    }
    if let Some(reason) = block_reason(candidate, target, effective, os) {
        return Verdict::Blocked(reason);
    }
    if let Some(other) = effective.iter().find(|other| {
        other.def.id != target.id
            && other.def.scope.overlaps(target.scope)
            && other
                .accelerators
                .iter()
                .any(|k| k.same_keys(candidate, os))
    }) {
        return Verdict::Conflict(other.def);
    }
    if target.scope.reaches_text_fields()
        && shadowed_in_text_fields
            .iter()
            .any(|k| k.same_keys(candidate, os))
    {
        return Verdict::Warn(Warning::ShadowedInTextFields);
    }
    let modifiers = candidate.resolved_modifiers(os);
    if matches!(os, ShortcutOs::Mac)
        && target.scope.reaches_text_fields()
        && modifiers.alt()
        && !modifiers.ctrl()
        && !modifiers.platform()
        && candidate.is_printable()
    {
        return Verdict::Warn(Warning::TypesCharacter);
    }
    if system_severity(candidate, os) == Some(Warn) {
        return Verdict::Warn(Warning::SystemMayUse);
    }
    Verdict::Ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::registry::{effective_shortcuts, find};
    use rstest::rstest;
    use watch_tower_config::ShortcutsConfig;

    fn verdict(candidate: &str, target: &str, os: ShortcutOs) -> Verdict {
        let effective = effective_shortcuts(&ShortcutsConfig::default(), os);
        let shadow: Vec<Accelerator> = vec!["Alt+Left".parse().unwrap()];
        validate(
            &candidate.parse().unwrap(),
            find(target).unwrap(),
            &effective,
            &shadow,
            os,
        )
    }

    #[rstest]
    #[case("Mod+Q", ShortcutOs::Mac)]
    #[case("Mod+C", ShortcutOs::Windows)]
    #[case("Mod+W", ShortcutOs::Linux)]
    fn fixed_shortcuts_block(#[case] keys: &str, #[case] os: ShortcutOs) {
        assert!(matches!(
            verdict(keys, "follow.toggle", os),
            Verdict::Blocked(BlockReason::UsedByFixedShortcut(_))
        ));
    }

    #[rstest]
    #[case("Alt+F4", ShortcutOs::Windows)]
    #[case("Super+L", ShortcutOs::Linux)]
    #[case("Super+E", ShortcutOs::Windows)]
    #[case("Mod+Space", ShortcutOs::Mac)]
    #[case("Ctrl+Alt+T", ShortcutOs::Linux)]
    fn system_shortcuts_block(#[case] keys: &str, #[case] os: ShortcutOs) {
        assert_eq!(
            verdict(keys, "follow.toggle", os),
            Verdict::Blocked(BlockReason::ReservedBySystem)
        );
    }

    #[test]
    fn quit_is_free_to_change_on_windows() {
        assert_eq!(
            verdict("Ctrl+Shift+Q", "app.quit", ShortcutOs::Windows),
            Verdict::Ok
        );
    }

    #[test]
    fn reports_conflicts_with_other_shortcuts() {
        assert_eq!(
            verdict("Mod+0", "follow.toggle", ShortcutOs::Mac),
            Verdict::Conflict(find("view.reset_zoom").unwrap())
        );
    }

    #[test]
    fn mod_and_ctrl_conflict_off_mac() {
        assert_eq!(
            verdict("Ctrl+0", "follow.toggle", ShortcutOs::Linux),
            Verdict::Conflict(find("view.reset_zoom").unwrap())
        );
        assert_eq!(
            verdict("Ctrl+0", "follow.toggle", ShortcutOs::Mac),
            Verdict::Ok
        );
    }

    #[test]
    fn same_key_in_separate_places_is_allowed() {
        // F follows the tail in the log; the Settings window doesn't use it.
        assert_eq!(
            verdict("F", "settings.close", ShortcutOs::Linux),
            Verdict::Ok
        );
        // But the row keys act in the log too.
        assert_eq!(
            verdict("F", "rows.next", ShortcutOs::Linux),
            Verdict::Conflict(find("follow.toggle_in_log").unwrap())
        );
    }

    #[rstest]
    #[case("K")]
    #[case("Shift+K")]
    #[case("Up")]
    #[case("Space")]
    fn bare_keys_are_blocked_where_text_is_typed(#[case] keys: &str) {
        assert_eq!(
            verdict(keys, "follow.toggle", ShortcutOs::Windows),
            Verdict::Blocked(BlockReason::NeedsModifier)
        );
    }

    #[test]
    fn bare_keys_are_allowed_in_the_log_and_function_keys_anywhere() {
        assert_eq!(verdict("J", "rows.next", ShortcutOs::Mac), Verdict::Ok);
        assert_eq!(
            verdict("F3", "log.jump_bottom", ShortcutOs::Mac),
            Verdict::Ok
        );
    }

    #[test]
    fn warns_when_text_fields_use_the_keys() {
        assert_eq!(
            verdict("Alt+Left", "log.jump_top", ShortcutOs::Linux),
            Verdict::Warn(Warning::ShadowedInTextFields)
        );
    }

    #[test]
    fn warns_about_option_characters_on_mac() {
        assert_eq!(
            verdict("Alt+K", "follow.toggle", ShortcutOs::Mac),
            Verdict::Warn(Warning::TypesCharacter)
        );
        assert_eq!(
            verdict("Alt+K", "follow.toggle", ShortcutOs::Linux),
            Verdict::Ok
        );
    }

    #[test]
    fn warns_about_desktop_shortcuts() {
        assert_eq!(
            verdict("Ctrl+Left", "log.jump_top", ShortcutOs::Mac),
            Verdict::Warn(Warning::SystemMayUse)
        );
    }

    #[test]
    fn existing_keys_are_already_assigned() {
        assert_eq!(
            verdict("Mod+Shift+F", "follow.toggle", ShortcutOs::Mac),
            Verdict::AlreadyAssigned
        );
    }
}
