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

use crate::app::main_windows::{self, OpenWindow};
use crate::commands::accelerator::ShortcutOs;
use crate::commands::actions::ActivateWindow;
use crate::commands::placement::{MenuName, MenuSlot};
use crate::commands::registry::{SHORTCUTS, ShortcutDef};
use gpui_kit::component::GlobalState;
use gpui_kit::component::menu::set_window_menu;
use gpui_kit::{App, Global, Menu, MenuItem};
use tracing::{debug, trace};
use watch_tower_localization::translate;

#[derive(Clone)]
enum MenuEntry {
    Separator,
    Command(&'static ShortcutDef, &'static MenuSlot),
}

struct MenuLayout {
    name: MenuName,
    entries: Vec<MenuEntry>,
}

fn menu_layout(os: ShortcutOs) -> Vec<MenuLayout> {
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

            MenuLayout {
                name: menu,
                entries,
            }
        })
        .filter(|layout| !layout.entries.is_empty())
        .collect()
}

/// Bumped on every rebuild so window menu bars know to reload. A global of its
/// own, because the one the menu bar reads changes on every mouse press.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MenuRevision(u64);

impl Global for MenuRevision {}

pub fn rebuild(cx: &mut App) {
    debug!("Setting the application menus");
    // Only macOS shows these in a system menu bar. Elsewhere each window
    // draws its own from the copy kept here.
    let os = ShortcutOs::current();
    let windows = main_windows::open_windows(cx).to_vec();
    GlobalState::global_mut(cx).set_app_menus(build(os, &windows).into_iter().map(Menu::owned).collect());
    cx.set_menus(build(os, &windows));
    let window_menu = translate!(MenuName::Window.label_key());
    trace!(
        title = window_menu,
        windows = windows.len(),
        "Setting the Window menu"
    );
    set_window_menu(&window_menu, cx);
    cx.default_global::<MenuRevision>().0 += 1;
}

fn build(os: ShortcutOs, windows: &[OpenWindow]) -> Vec<Menu> {
    menu_layout(os)
        .into_iter()
        .map(|layout| {
            let mut items = items(&layout.entries);
            if layout.name == MenuName::Window && !system_lists_windows(os) {
                items.extend(window_items(windows));
            }

            Menu::new(translate!(layout.name.label_key())).items(items)
        })
        .collect()
}

/// Whether the system lists the open windows in the Window menu.
fn system_lists_windows(os: ShortcutOs) -> bool {
    os == ShortcutOs::Mac
}

/// Whether the Window menu lists the windows itself, so it has to be rebuilt
/// when they change.
pub fn lists_windows() -> bool {
    !system_lists_windows(ShortcutOs::current())
}

/// The open windows, to choose one. Each window's menu bar marks its own.
fn window_items(windows: &[OpenWindow]) -> Vec<MenuItem> {
    if windows.is_empty() {
        return Vec::new();
    }

    std::iter::once(MenuItem::separator())
        .chain(windows.iter().map(|window| {
            MenuItem::action(
                window.title.clone(),
                ActivateWindow {
                    window: window.handle,
                },
            )
        }))
        .collect()
}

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
    use gpui_kit::prelude::*;

    /// A menu's title and items as label keys, `-` for a separator.
    #[derive(Debug, PartialEq, Eq)]
    struct MenuOutline {
        title: &'static str,
        items: Vec<String>,
    }

    fn outline(os: ShortcutOs) -> Vec<MenuOutline> {
        menu_layout(os)
            .into_iter()
            .map(|layout| {
                let items = layout
                    .entries
                    .iter()
                    .map(|entry| match entry {
                        MenuEntry::Separator => "-".to_owned(),
                        MenuEntry::Command(_, slot) => slot.label_key.to_owned(),
                    })
                    .collect();

                MenuOutline {
                    title: layout.name.label_key(),
                    items,
                }
            })
            .collect()
    }

    fn menu(title: &'static str, items: &[&str]) -> MenuOutline {
        MenuOutline {
            title,
            items: items.iter().map(|item| (*item).to_owned()).collect(),
        }
    }

    fn shared_menus() -> Vec<MenuOutline> {
        vec![
            menu(
                "menu-edit",
                &[
                    "menu-copy",
                    "menu-select-all",
                    "-",
                    "menu-find",
                    "menu-search-all-files",
                ],
            ),
            menu(
                "menu-view",
                &[
                    "menu-toggle-search",
                    "menu-toggle-tailing",
                    "menu-text-encoding",
                    "menu-toggle-wrap-lines",
                    "-",
                    "menu-zoom-in",
                    "menu-zoom-out",
                    "menu-reset-zoom",
                ],
            ),
            menu(
                "menu-go",
                &[
                    "menu-jump-top",
                    "menu-jump-bottom",
                    "menu-go-to-line",
                    "-",
                    "menu-next-match",
                    "menu-previous-match",
                ],
            ),
        ]
    }

    #[test]
    fn mac_menus_keep_their_places() {
        let mut expected = vec![
            menu(
                "app-name",
                &[
                    "about-title",
                    "-",
                    "menu-settings",
                    "menu-install-command",
                    "-",
                    "menu-quit-app",
                ],
            ),
            menu(
                "menu-file",
                &[
                    "menu-new-window",
                    "menu-open",
                    "-",
                    "menu-move-tab-to-new-window",
                    "menu-open-in-text-editor",
                    "menu-close-tab",
                    "menu-close-window",
                ],
            ),
        ];

        expected.extend(shared_menus());
        expected.push(menu(
            "menu-window",
            &[
                "menu-minimize-window",
                "menu-zoom-window",
                "-",
                "menu-bring-all-to-front",
            ],
        ));

        assert_eq!(outline(ShortcutOs::Mac), expected);
    }

    #[test]
    fn windows_and_linux_menus_keep_their_places() {
        for (os, quit) in [(ShortcutOs::Windows, "menu-exit"), (ShortcutOs::Linux, "menu-quit")] {
            let mut expected = vec![menu(
                "menu-file",
                &[
                    "menu-new-window",
                    "menu-open",
                    "-",
                    "menu-move-tab-to-new-window",
                    "menu-open-in-text-editor",
                    "menu-close-tab",
                    "menu-close-window",
                    "-",
                    "menu-settings",
                    "-",
                    quit,
                ],
            )];

            expected.extend(shared_menus());
            expected.push(menu(
                "menu-window",
                &["menu-minimize-window", "menu-maximize-window", "menu-full-screen"],
            ));

            expected.push(menu("menu-help", &["about-title"]));
            assert_eq!(outline(os), expected, "{os:?}");
        }
    }

    #[gpui_kit::test]
    fn the_window_menu_lists_the_windows_where_the_system_does_not(cx: &mut gpui_kit::TestAppContext) {
        let windows: Vec<OpenWindow> = ["a.log", "b.log"]
            .into_iter()
            .map(|title| OpenWindow {
                handle: cx.add_empty_window().window_handle(),
                title: title.to_owned(),
            })
            .collect();

        let listed = |os| -> Vec<(String, gpui_kit::AnyWindowHandle)> {
            build(os, &windows)
                .iter()
                .flat_map(|menu| &menu.items)
                .filter_map(|item| match item {
                    MenuItem::Action { name, action, .. } => action
                        .as_any()
                        .downcast_ref::<ActivateWindow>()
                        .map(|action| (name.to_string(), action.window)),
                    _ => None,
                })
                .collect()
        };

        let expected: Vec<_> = windows
            .iter()
            .map(|window| (window.title.clone(), window.handle))
            .collect();

        assert_eq!(listed(ShortcutOs::Windows), expected);
        assert_eq!(listed(ShortcutOs::Linux), expected);
        assert_eq!(listed(ShortcutOs::Mac), []);
    }

    #[test]
    fn leading_separators_are_dropped_from_the_items() {
        let close = crate::commands::registry::find("tabs.close").unwrap();
        let entries = [MenuEntry::Separator, MenuEntry::Command(close, &close.menu[0])];
        assert_eq!(items(&entries).len(), 1);
    }

    #[test]
    fn menu_labels_are_translated() {
        let catalog = include_str!("../../../../crates/watch-tower-localization/locales/en.ftl");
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
