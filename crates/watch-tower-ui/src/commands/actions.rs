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

use gpui_kit::{App, KeyBinding};
use tracing::{info, trace};

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "gpui's actions! macro derives PartialEq without Eq"
)]
mod action_defs {
    use gpui_kit::actions;

    actions!(
        watch_tower,
        [
            Quit,
            CloseActiveTab,
            NextTab,
            PreviousTab,
            ActivateTab1,
            ActivateTab2,
            ActivateTab3,
            ActivateTab4,
            ActivateTab5,
            ActivateTab6,
            ActivateTab7,
            ActivateTab8,
            ActivateLastTab,
        ]
    );
}

pub use action_defs::*;

/// Opens a file from the empty state's recent files.
#[derive(Clone, PartialEq, Eq, Debug, gpui_kit::Action)]
#[action(namespace = watch_tower, no_json)]
pub struct OpenRecentFile {
    pub path: std::path::PathBuf,
}

/// A key binding with the platform's main modifier: Cmd on macOS, Ctrl elsewhere.
macro_rules! mod_key {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}

/// Quit is Mod+Q on macOS and Linux. Windows has none; the system closes the
/// window with Alt+F4.
const QUIT_HAS_KEY: bool = cfg!(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd"
));

/// The default keyboard shortcuts of the ported commands, as the source's
/// shortcut registry defines them.
fn key_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new(mod_key!("w"), CloseActiveTab, None),
        KeyBinding::new(mod_key!("shift-]"), NextTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new(mod_key!("shift-["), PreviousTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new(mod_key!("1"), ActivateTab1, None),
        KeyBinding::new(mod_key!("2"), ActivateTab2, None),
        KeyBinding::new(mod_key!("3"), ActivateTab3, None),
        KeyBinding::new(mod_key!("4"), ActivateTab4, None),
        KeyBinding::new(mod_key!("5"), ActivateTab5, None),
        KeyBinding::new(mod_key!("6"), ActivateTab6, None),
        KeyBinding::new(mod_key!("7"), ActivateTab7, None),
        KeyBinding::new(mod_key!("8"), ActivateTab8, None),
        KeyBinding::new(mod_key!("9"), ActivateLastTab, None),
    ];
    if QUIT_HAS_KEY {
        bindings.push(KeyBinding::new(mod_key!("q"), Quit, None));
    }
    bindings
}

pub fn quit_action(_: &Quit, cx: &mut App) {
    info!("Gracefully quitting the application via Quit action");
    cx.quit();
}

pub fn register_global_actions(cx: &mut App) {
    info!("Registering application-level action handlers");
    cx.on_action(quit_action);
    cx.bind_keys(key_bindings());
    trace!("Action handlers registered: Quit");
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Action as _;

    #[test]
    fn bindings_use_the_platform_modifier() {
        let bindings = key_bindings();
        let close = bindings
            .iter()
            .find(|binding| binding.action().name() == CloseActiveTab.name())
            .unwrap();
        assert_eq!(
            close.keystrokes()[0].modifiers().platform,
            cfg!(target_os = "macos")
        );
        assert_eq!(
            bindings
                .iter()
                .any(|binding| binding.action().name() == Quit.name()),
            QUIT_HAS_KEY
        );
    }
}
