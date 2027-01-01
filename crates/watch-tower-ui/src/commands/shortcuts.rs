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

use crate::commands::accelerator::{Accelerator, ShortcutOs};
use crate::commands::menus;
use crate::commands::registry::{EffectiveShortcut, Scope, effective_shortcuts};
use crate::state::AppState;
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate};
use std::rc::Rc;
use tracing::{debug, warn};
use watch_tower_config::ShortcutsConfig;

const ACTION_NAMESPACE: &str = "watch_tower::";

#[derive(Debug)]
pub struct BindingSpec {
    pub id: &'static str,
    pub keystroke: String,
    pub action: fn() -> Box<dyn Action>,
    pub context: Option<&'static str>,
}

/// The key bindings for `shortcuts`, in the order to register them.
///
/// Global bindings come first, so the macOS menus, which show the first global
/// binding of an action, show a shortcut's first key. A shortcut with several
/// keys has its first key bound again after the others, because tooltips show
/// the last binding of an action.
#[must_use]
pub fn binding_specs(shortcuts: &[EffectiveShortcut], os: ShortcutOs) -> Vec<BindingSpec> {
    let mut global = Vec::new();
    let mut scoped = Vec::new();
    for shortcut in shortcuts {
        let def = shortcut.def;
        let target = if def.scope == Scope::Global {
            &mut global
        } else {
            &mut scoped
        };

        let mut keys: Vec<&Accelerator> = shortcut.accelerators.iter().collect();
        if keys.len() > 1 {
            keys.push(keys[0]);
        }

        for context in def.scope.contexts() {
            for accel in &keys {
                target.push(BindingSpec {
                    id: def.id,
                    keystroke: accel.to_gpui(os),
                    action: def.action,
                    context: *context,
                });
            }
        }
    }

    global.extend(scoped);
    global
}

pub fn apply(cx: &mut App) {
    let os = ShortcutOs::current();
    let config: ShortcutsConfig = AppState::config(cx).shortcuts.clone();
    let effective = effective_shortcuts(&config, os);
    let ours: Vec<KeyBinding> = binding_specs(&effective, os)
        .into_iter()
        .filter_map(|spec| {
            let predicate = spec.context.and_then(|context| {
                KeyBindingContextPredicate::parse(context)
                    .map(Rc::new)
                    .map_err(|err| warn!(context, error = %err, "Invalid key context"))
                    .ok()
            });

            KeyBinding::load(&spec.keystroke, (spec.action)(), predicate, false, None, cx)
                .map_err(|err| warn!(id = spec.id, keystroke = spec.keystroke, error = %err, "Invalid shortcut"))
                .ok()
        })
        .collect();

    let others: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap
            .bindings()
            .filter(|binding| !binding.action().name().starts_with(ACTION_NAMESPACE))
            .cloned()
            .collect()
    };

    debug!(
        bindings = ours.len(),
        kept = others.len(),
        "Binding application keyboard shortcuts"
    );

    cx.clear_key_bindings();
    cx.bind_keys(others);
    cx.bind_keys(ours);
    menus::rebuild(cx);
}

#[must_use]
pub fn text_field_keys(cx: &App, os: ShortcutOs) -> Vec<Accelerator> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    keymap
        .bindings()
        .filter(|binding| {
            binding
                .predicate()
                .is_some_and(|predicate| predicate.to_string().contains("Input"))
        })
        .filter_map(|binding| match binding.keystrokes() {
            [keystroke] => Accelerator::from_keystroke(keystroke.inner(), os),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Keystroke, OperatingSystem};
    use std::collections::BTreeSet;

    type Binding = (String, String, Option<String>);

    fn normalize(keystroke: &str, os: ShortcutOs) -> String {
        let gpui_os = match os {
            ShortcutOs::Mac => OperatingSystem::Mac,
            ShortcutOs::Windows => OperatingSystem::Windows,
            ShortcutOs::Linux => OperatingSystem::Linux,
        };

        let parsed = Keystroke::parse_with_os(keystroke, gpui_os).unwrap();
        let m = parsed.modifiers;
        format!(
            "{}{}{}{}{}",
            if m.control { "ctrl-" } else { "" },
            if m.alt { "alt-" } else { "" },
            if m.shift { "shift-" } else { "" },
            if m.platform { "cmd-" } else { "" },
            parsed.key
        )
    }

    fn bindings_for(os: ShortcutOs) -> BTreeSet<Binding> {
        let effective = effective_shortcuts(&ShortcutsConfig::default(), os);
        binding_specs(&effective, os)
            .into_iter()
            .map(|spec| {
                (
                    normalize(&spec.keystroke, os),
                    (spec.action)()
                        .name()
                        .trim_start_matches(ACTION_NAMESPACE)
                        .to_owned(),
                    spec.context.map(str::to_owned),
                )
            })
            .collect()
    }

    fn expected_in_lists(m: &str) -> Vec<(String, &'static str, Option<&'static str>)> {
        [
            (format!("{m}-c").as_str(), "CopySelection"),
            (format!("{m}-a").as_str(), "SelectAllRows"),
            ("up", "SelectPreviousRow"),
            ("down", "SelectNextRow"),
            ("pageup", "SelectPreviousPage"),
            ("pagedown", "SelectNextPage"),
            ("home", "SelectFirstRow"),
            ("end", "SelectLastRow"),
            ("shift-up", "ExtendSelectionUp"),
            ("shift-down", "ExtendSelectionDown"),
            ("shift-pageup", "ExtendSelectionPageUp"),
            ("shift-pagedown", "ExtendSelectionPageDown"),
            ("left", "ScrollLeft"),
            ("right", "ScrollRight"),
            ("shift-f10", "ShowRowMenu"),
        ]
        .into_iter()
        .flat_map(|(key, action)| ["LogView", "SearchResults"].map(|context| (key.to_owned(), action, Some(context))))
        .collect()
    }

    fn expected(os: ShortcutOs) -> BTreeSet<Binding> {
        let m = if os == ShortcutOs::Mac { "cmd" } else { "ctrl" };
        let mut list: Vec<(String, &str, Option<&str>)> = vec![
            (format!("{m}-o"), "OpenFile", None),
            (format!("{m}-w"), "CloseActiveTab", None),
            (format!("{m}-,"), "OpenSettings", None),
            (format!("{m}-f"), "FocusSearch", None),
            (format!("{m}-g"), "NextMatch", None),
            (format!("{m}-shift-g"), "PreviousMatch", None),
            ("escape".to_owned(), "DismissSearch", Some("SearchPane")),
            (
                "enter".to_owned(),
                "OpenSelectedResult",
                Some("SearchResults"),
            ),
            (format!("{m}-shift-f"), "ToggleTailFollow", None),
            (format!("{m}-l"), "GoToLine", None),
            ("f".to_owned(), "ToggleTailFollow", Some("LogView")),
            ("escape".to_owned(), "CloseSettings", Some("SettingsWindow")),
            (format!("{m}-shift-]"), "NextTab", None),
            (format!("{m}-shift-["), "PreviousTab", None),
            ("ctrl-tab".to_owned(), "NextTab", None),
            ("ctrl-shift-tab".to_owned(), "PreviousTab", None),
            (format!("{m}-shift-pageup"), "MoveTabLeft", None),
            (format!("{m}-shift-pagedown"), "MoveTabRight", None),
            (format!("{m}-9"), "ActivateLastTab", None),
            (format!("{m}-="), "ZoomIn", None),
            (format!("{m}-+"), "ZoomIn", None),
            (format!("{m}--"), "ZoomOut", None),
            (format!("{m}-0"), "ResetZoom", None),
            (format!("{m}-n"), "NewWindow", None),
            (format!("{m}-shift-w"), "CloseWindow", None),
            (format!("{m}-shift-n"), "MoveTabToNewWindow", None),
        ];

        if os != ShortcutOs::Windows {
            list.push((format!("{m}-q"), "Quit", None));
        }

        if os == ShortcutOs::Mac {
            list.extend([
                ("cmd-m".to_owned(), "MinimizeWindow", None),
                ("cmd-shift-e".to_owned(), "OpenInTextEditor", None),
                ("cmd-alt-r".to_owned(), "ToggleRegex", None),
                ("cmd-alt-c".to_owned(), "ToggleCaseSensitive", None),
                ("cmd-alt-a".to_owned(), "SearchAllFiles", None),
                ("cmd-alt-z".to_owned(), "ToggleWrapLines", None),
            ]);
        } else {
            list.extend([
                ("f11".to_owned(), "ToggleFullScreen", None),
                ("ctrl-e".to_owned(), "OpenInTextEditor", None),
                ("alt-r".to_owned(), "ToggleRegex", None),
                ("alt-c".to_owned(), "ToggleCaseSensitive", None),
                ("alt-a".to_owned(), "SearchAllFiles", None),
                ("alt-z".to_owned(), "ToggleWrapLines", None),
            ]);
        }

        if os == ShortcutOs::Mac {
            list.extend([
                ("cmd-up".to_owned(), "JumpToTop", None),
                ("cmd-down".to_owned(), "JumpToBottom", None),
            ]);
        } else {
            list.extend([
                ("ctrl-home".to_owned(), "JumpToTop", None),
                ("ctrl-end".to_owned(), "JumpToBottom", None),
            ]);
        }

        list.extend(expected_in_lists(m));
        let mut set: BTreeSet<Binding> = list
            .into_iter()
            .map(|(keys, action, context)| {
                (
                    normalize(&keys, os),
                    action.to_owned(),
                    context.map(str::to_owned),
                )
            })
            .collect();

        for n in 1..=8 {
            set.insert((
                normalize(&format!("{m}-{n}"), os),
                format!("ActivateTab{n}"),
                None,
            ));
        }

        set
    }

    #[test]
    fn defaults_match_the_hard_coded_bindings_they_replace() {
        for os in ShortcutOs::ALL {
            assert_eq!(bindings_for(os), expected(os), "{os:?}");
        }
    }

    #[test]
    fn global_bindings_come_first_and_first_keys_last() {
        let os = ShortcutOs::Linux;
        let specs = binding_specs(&effective_shortcuts(&ShortcutsConfig::default(), os), os);
        let first_scoped = specs.iter().position(|s| s.context.is_some()).unwrap();
        assert!(specs[first_scoped..].iter().all(|s| s.context.is_some()));
        let next_tab: Vec<&str> = specs
            .iter()
            .filter(|s| s.id == "tabs.next")
            .map(|s| s.keystroke.as_str())
            .collect();

        assert_eq!(next_tab, ["ctrl-shift-]", "ctrl-tab", "ctrl-shift-]"]);
    }

    #[test]
    fn configured_keys_replace_defaults() {
        let mut config = ShortcutsConfig::default();
        config.set("follow.toggle", vec!["Mod+K".to_owned()], false);
        config.set("view.reset_zoom", Vec::new(), false);
        let os = ShortcutOs::Mac;
        let specs = binding_specs(&effective_shortcuts(&config, os), os);
        let follow: Vec<&str> = specs
            .iter()
            .filter(|s| s.id == "follow.toggle")
            .map(|s| s.keystroke.as_str())
            .collect();

        assert_eq!(follow, ["cmd-k"]);
        assert!(!specs.iter().any(|s| s.id == "view.reset_zoom"));
    }
}
