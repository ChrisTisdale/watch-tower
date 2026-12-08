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

//! The application menus, built from the shortcut registry: each command
//! names the menu items it has, so its keys show next to them.

use crate::commands::accelerator::ShortcutOs;
use crate::commands::placement::{MenuName, MenuSlot};
use crate::commands::registry::{SHORTCUTS, ShortcutDef};
use gpui_kit::{App, Menu, MenuItem};
use tracing::debug;
use watch_tower_localization::translate;

/// One place in a menu, before it is turned into a menu item.
#[derive(Clone, Copy)]
enum MenuEntry {
    Separator,
    Command(&'static ShortcutDef, &'static MenuSlot),
}

/// The menus on `os` and what goes in each, in order: every command's menu
/// slots from the shortcut registry.
fn menu_layout(os: ShortcutOs) -> Vec<(MenuName, Vec<MenuEntry>)> {
    MenuName::ALL
        .into_iter()
        .filter(|menu| menu.is_available(os))
        .map(|menu| {
            let mut placed: Vec<(&'static ShortcutDef, &'static MenuSlot)> = SHORTCUTS
                .iter()
                .flat_map(|def| def.menu.iter().map(move |slot| (def, slot)))
                .filter(|(_, slot)| slot.menu == menu && slot.is_available(os))
                .collect();
            placed.sort_by_key(|(_, slot)| slot.order);
            let entries = placed
                .into_iter()
                .flat_map(|(def, slot)| {
                    slot.separator_before
                        .then_some(MenuEntry::Separator)
                        .into_iter()
                        .chain([MenuEntry::Command(def, slot)])
                })
                .collect();
            (menu, entries)
        })
        .filter(|(_, entries): &(MenuName, Vec<MenuEntry>)| !entries.is_empty())
        .collect()
}

/// Sets the application menus, building them again when they are already
/// set. On macOS the menus show each action's keys as
/// they were when the menus were built, and their text is in the display
/// language, so this runs after the shortcuts or the language change.
pub fn rebuild(cx: &App) {
    debug!("Setting the application menus");
    let menus: Vec<Menu> = menu_layout(ShortcutOs::current())
        .into_iter()
        .map(|(menu, entries)| Menu::new(translate!(menu.label_key())).items(items(&entries)))
        .collect();
    cx.set_menus(menus);
}

/// A menu's items. A separator is kept only between two items.
fn items(entries: &[MenuEntry]) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let mut separator = false;
    for entry in entries {
        match entry {
            MenuEntry::Separator => separator = true,
            MenuEntry::Command(def, slot) => {
                if separator && !items.is_empty() {
                    items.push(MenuItem::separator());
                }
                separator = false;
                items.push(MenuItem::Action {
                    name: translate!(slot.label_key).into(),
                    action: (def.action)(),
                    os_action: slot.os_action,
                    checked: false,
                    disabled: false,
                });
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each menu as its title key and its items: label keys, and `-` for a
    /// separator.
    fn outline(os: ShortcutOs) -> Vec<(&'static str, Vec<String>)> {
        menu_layout(os)
            .into_iter()
            .map(|(menu, entries)| {
                let items = entries
                    .iter()
                    .map(|entry| match entry {
                        MenuEntry::Separator => "-".to_owned(),
                        MenuEntry::Command(_, slot) => slot.label_key.to_owned(),
                    })
                    .collect();
                (menu.label_key(), items)
            })
            .collect()
    }

    fn menu(title: &'static str, items: &[&str]) -> (&'static str, Vec<String>) {
        (title, items.iter().map(|item| (*item).to_owned()).collect())
    }

    fn shared_menus() -> Vec<(&'static str, Vec<String>)> {
        vec![
            menu("menu-edit", &["menu-copy", "menu-select-all"]),
            menu(
                "menu-view",
                &[
                    "menu-toggle-tailing",
                    "-",
                    "menu-zoom-in",
                    "menu-zoom-out",
                    "menu-reset-zoom",
                ],
            ),
            menu("menu-go", &["menu-jump-top", "menu-jump-bottom"]),
        ]
    }

    #[test]
    fn mac_menus_keep_their_places() {
        let mut expected = vec![
            menu(
                "app-name",
                &["about-title", "-", "menu-settings", "-", "menu-quit-app"],
            ),
            menu("menu-file", &["menu-open", "-", "menu-close-tab"]),
        ];
        expected.extend(shared_menus());
        assert_eq!(outline(ShortcutOs::Mac), expected);
    }

    #[test]
    fn windows_and_linux_menus_keep_their_places() {
        for (os, quit) in [(ShortcutOs::Windows, "menu-exit"), (ShortcutOs::Linux, "menu-quit")] {
            let mut expected = vec![menu(
                "menu-file",
                &["menu-open", "-", "menu-close-tab", "-", "menu-settings", "-", quit],
            )];
            expected.extend(shared_menus());
            expected.push(menu("menu-help", &["about-title"]));
            assert_eq!(outline(os), expected, "{os:?}");
        }
    }

    #[test]
    fn leading_separators_are_dropped_from_the_items() {
        let close = crate::commands::registry::find("tabs.close").unwrap();
        let entries = [MenuEntry::Separator, MenuEntry::Command(close, &close.menu[0])];
        assert_eq!(items(&entries).len(), 1);
    }

    #[test]
    fn menu_labels_are_translated() {
        let catalog = include_str!("../../../../crates/watch-tower-localization/locales/en-US.ftl");
        let keys = MenuName::ALL.iter().map(|menu| menu.label_key()).chain(
            SHORTCUTS
                .iter()
                .flat_map(|def| def.menu.iter().map(|slot| slot.label_key)),
        );
        for key in keys {
            assert!(
                catalog
                    .lines()
                    .any(|line| line.starts_with(&format!("{key} ="))),
                "missing {key}"
            );
        }
    }
}
