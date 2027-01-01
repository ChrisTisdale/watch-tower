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
use crate::commands::actions::{
    About, ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, BringAllToFront, ChooseEncoding, CloseActiveTab, CloseSettings, CloseWindow,
    CopyAllResults, CopySelection, DismissSearch, ExtendSelectionDown, ExtendSelectionPageDown, ExtendSelectionPageUp,
    ExtendSelectionUp, FocusSearch, GoToLine, InstallCommand, JumpToBottom, JumpToTop, MinimizeWindow, MoveTabLeft,
    MoveTabRight, MoveTabToNewWindow, NewWindow, NextMatch, NextTab, OpenFile, OpenInTextEditor, OpenSelectedResult,
    OpenSettings, PreviousMatch, PreviousTab, Quit, ResetZoom, ScrollLeft, ScrollRight, SearchAllFiles, SelectAllRows,
    SelectFirstRow, SelectLastRow, SelectNextPage, SelectNextRow, SelectPreviousPage, SelectPreviousRow, ShowRowMenu,
    ToggleCaseSensitive, ToggleFullScreen, ToggleLiveSearch, ToggleRegex, ToggleSearchPane, ToggleTailFollow,
    ToggleWrapLines, ZoomIn, ZoomOut, ZoomWindow,
};
use crate::commands::conflicts::{self, Verdict};
use crate::commands::placement::{EmptySlot, MenuName, MenuSlot};
use gpui_kit::component::IconName;
use gpui_kit::{Action, OsAction};
use tracing::warn;
use watch_tower_config::ShortcutsConfig;

pub const LOG_VIEW_CONTEXT: &str = "LogView";
pub const SETTINGS_WINDOW_CONTEXT: &str = "SettingsWindow";
pub const SEARCH_RESULTS_CONTEXT: &str = "SearchResults";
pub const SEARCH_PANE_CONTEXT: &str = "SearchPane";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Global,
    LogView,
    SearchPane,
    SearchResults,
    /// The log and the search results, the two row lists.
    Lists,
    SettingsWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPlace {
    Log,
    SearchField,
    SearchResults,
    Settings,
}

impl Scope {
    #[must_use]
    pub const fn contexts(self) -> &'static [Option<&'static str>] {
        match self {
            Self::Global => &[None],
            Self::LogView => &[Some(LOG_VIEW_CONTEXT)],
            Self::SearchPane => &[Some(SEARCH_PANE_CONTEXT)],
            Self::SearchResults => &[Some(SEARCH_RESULTS_CONTEXT)],
            Self::Lists => &[Some(LOG_VIEW_CONTEXT), Some(SEARCH_RESULTS_CONTEXT)],
            Self::SettingsWindow => &[Some(SETTINGS_WINDOW_CONTEXT)],
        }
    }

    const fn places(self) -> &'static [FocusPlace] {
        match self {
            Self::Global => &[
                FocusPlace::Log,
                FocusPlace::SearchField,
                FocusPlace::SearchResults,
                FocusPlace::Settings,
            ],
            Self::LogView => &[FocusPlace::Log],
            Self::SearchPane => &[FocusPlace::SearchField, FocusPlace::SearchResults],
            Self::SearchResults => &[FocusPlace::SearchResults],
            Self::Lists => &[FocusPlace::Log, FocusPlace::SearchResults],
            Self::SettingsWindow => &[FocusPlace::Settings],
        }
    }

    #[must_use]
    pub fn overlaps(self, other: Self) -> bool {
        self.places()
            .iter()
            .any(|place| other.places().contains(place))
    }

    #[must_use]
    pub const fn reaches_text_fields(self) -> bool {
        matches!(self, Self::Global | Self::SearchPane)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    App,
    Search,
    Log,
    Rows,
    Tabs,
    TextSize,
}

impl Group {
    pub const ALL: [Self; 6] = [
        Self::App,
        Self::Search,
        Self::Log,
        Self::Rows,
        Self::Tabs,
        Self::TextSize,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::App => "shortcuts-group-app",
            Self::Search => "shortcuts-group-search",
            Self::Log => "shortcuts-group-log",
            Self::Rows => "shortcuts-group-rows",
            Self::Tabs => "shortcuts-group-tabs",
            Self::TextSize => "shortcuts-group-text-size",
        }
    }

    #[must_use]
    pub const fn description_key(self) -> Option<&'static str> {
        match self {
            Self::Rows => Some("shortcuts-group-rows-description"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Defaults {
    All(&'static [&'static str]),
    MacOther(&'static [&'static str], &'static [&'static str]),
    NotWindows(&'static [&'static str]),
}

impl Defaults {
    #[must_use]
    pub const fn on(&self, os: ShortcutOs) -> &'static [&'static str] {
        match self {
            Self::MacOther(mac, _) if matches!(os, ShortcutOs::Mac) => mac,
            Self::MacOther(_, other) => other,
            Self::NotWindows(_) if matches!(os, ShortcutOs::Windows) => &[],
            Self::All(keys) | Self::NotWindows(keys) => keys,
        }
    }
}

pub struct ShortcutDef {
    pub id: &'static str,
    pub action: fn() -> Box<dyn Action>,
    pub scope: Scope,
    pub group: Group,
    pub defaults: Defaults,
    pub fixed_on: &'static [ShortcutOs],
    pub platforms: &'static [ShortcutOs],
    pub menu: &'static [MenuSlot],
    pub empty_state: Option<EmptySlot>,
}

impl ShortcutDef {
    #[must_use]
    pub fn is_fixed(&self, os: ShortcutOs) -> bool {
        self.fixed_on.contains(&os)
    }

    #[must_use]
    pub fn is_available(&self, os: ShortcutOs) -> bool {
        self.platforms.contains(&os)
    }

    #[must_use]
    pub fn label_key(&self) -> String {
        format!("shortcut-{}", self.id.replace(['.', '_'], "-"))
    }

    #[must_use]
    pub fn default_accelerators(&self, os: ShortcutOs) -> Vec<Accelerator> {
        self.defaults
            .on(os)
            .iter()
            .filter_map(|text| {
                text.parse()
                    .inspect_err(
                        |err| tracing::error!(id = self.id, keys = text, error = %err, "Invalid default shortcut"),
                    )
                    .ok()
            })
            .collect()
    }
}

const EVERYWHERE: &[ShortcutOs] = &ShortcutOs::ALL;
const NOWHERE: &[ShortcutOs] = &[];
const MAC: &[ShortcutOs] = &[ShortcutOs::Mac];
const NOT_MAC: &[ShortcutOs] = &[ShortcutOs::Windows, ShortcutOs::Linux];

macro_rules! shortcut {
    ($id:literal, $action:expr, $scope:ident, $group:ident, $defaults:expr) => {
        shortcut!($id, $action, $scope, $group, $defaults, NOWHERE, EVERYWHERE)
    };
    ($id:literal, $action:expr, $scope:ident, $group:ident, $defaults:expr, $fixed:expr) => {
        shortcut!($id, $action, $scope, $group, $defaults, $fixed, EVERYWHERE)
    };
    ($id:literal, $action:expr, $scope:ident, $group:ident, $defaults:expr, $fixed:expr, $platforms:expr) => {
        ShortcutDef {
            id: $id,
            action: || Box::new($action),
            scope: Scope::$scope,
            group: Group::$group,
            defaults: $defaults,
            fixed_on: $fixed,
            platforms: $platforms,
            menu: &[],
            empty_state: None,
        }
    };
}

use Defaults::{All, MacOther, NotWindows};

pub static SHORTCUTS: &[ShortcutDef] = &[
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::File, 5, "menu-new-window")],
        ..shortcut!("window.new", NewWindow, Global, App, All(&["Mod+N"]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::File, 10, "menu-open")],
        empty_state: Some(EmptySlot {
            label_key: "empty-open-file",
            icon: IconName::FolderOpen,
        }),
        ..shortcut!("file.open", OpenFile, Global, App, All(&["Mod+O"]))
    },
    ShortcutDef {
        menu: &[
            MenuSlot::new(MenuName::App, 20, "menu-settings")
                .after_separator()
                .with_platforms(MAC),
            MenuSlot::new(MenuName::File, 40, "menu-settings")
                .after_separator()
                .with_platforms(NOT_MAC),
        ],
        empty_state: Some(EmptySlot {
            label_key: "empty-settings",
            icon: IconName::Settings,
        }),
        ..shortcut!(
            "app.settings",
            OpenSettings,
            Global,
            App,
            All(&["Mod+,"]),
            MAC
        )
    },
    ShortcutDef {
        menu: &[
            MenuSlot::new(MenuName::App, 10, "about-title").with_platforms(MAC),
            MenuSlot::new(MenuName::Help, 10, "about-title").with_platforms(NOT_MAC),
        ],
        empty_state: Some(EmptySlot {
            label_key: "empty-about",
            icon: IconName::Info,
        }),
        ..shortcut!("app.about", About, Global, App, All(&[]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::App, 30, "menu-install-command").with_platforms(MAC)],
        ..shortcut!(
            "app.install_command",
            InstallCommand,
            Global,
            App,
            All(&[]),
            NOWHERE,
            MAC
        )
    },
    ShortcutDef {
        menu: &[
            MenuSlot::new(MenuName::App, 70, "menu-quit-app")
                .after_separator()
                .with_platforms(MAC),
            MenuSlot::new(MenuName::File, 50, "menu-exit")
                .after_separator()
                .with_platforms(&[ShortcutOs::Windows]),
            MenuSlot::new(MenuName::File, 50, "menu-quit")
                .after_separator()
                .with_platforms(&[ShortcutOs::Linux]),
        ],
        // Windows has no Quit key: the system closes the window with Alt+F4.
        ..shortcut!(
            "app.quit",
            Quit,
            Global,
            App,
            NotWindows(&["Mod+Q"]),
            &[ShortcutOs::Mac, ShortcutOs::Linux]
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::File, 26, "menu-move-tab-to-new-window").after_separator()],
        ..shortcut!(
            "tabs.move_to_new_window",
            MoveTabToNewWindow,
            Global,
            Tabs,
            All(&["Mod+Shift+N"])
        )
    },
    ShortcutDef {
        // On macOS, Cmd+E is for using the selection to find. On Linux, input
        // methods have used Ctrl+Shift+E.
        menu: &[MenuSlot::new(MenuName::File, 28, "menu-open-in-text-editor")],
        ..shortcut!(
            "file.open_in_editor",
            OpenInTextEditor,
            Global,
            App,
            MacOther(&["Mod+Shift+E"], &["Ctrl+E"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::File, 30, "menu-close-tab")],
        ..shortcut!(
            "tabs.close",
            CloseActiveTab,
            Global,
            App,
            All(&["Mod+W"]),
            EVERYWHERE
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::File, 35, "menu-close-window")],
        ..shortcut!(
            "window.close",
            CloseWindow,
            Global,
            App,
            All(&["Mod+Shift+W"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Window, 10, "menu-minimize-window")],
        ..shortcut!(
            "window.minimize",
            MinimizeWindow,
            Global,
            App,
            MacOther(&["Mod+M"], &[]),
            MAC
        )
    },
    ShortcutDef {
        // macOS calls this Zoom. Elsewhere the command is named after the
        // title bar's button.
        menu: &[
            MenuSlot::new(MenuName::Window, 20, "menu-zoom-window").with_platforms(MAC),
            MenuSlot::new(MenuName::Window, 20, "menu-maximize-window").with_platforms(NOT_MAC),
        ],
        ..shortcut!("window.zoom", ZoomWindow, Global, App, All(&[]))
    },
    ShortcutDef {
        // macOS adds its own command for this, to the View menu.
        menu: &[MenuSlot::new(MenuName::Window, 30, "menu-full-screen").with_platforms(NOT_MAC)],
        ..shortcut!(
            "window.full_screen",
            ToggleFullScreen,
            Global,
            App,
            All(&["F11"]),
            NOWHERE,
            NOT_MAC
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Window, 40, "menu-bring-all-to-front")
            .after_separator()
            .with_platforms(MAC)],
        ..shortcut!(
            "window.bring_all_to_front",
            BringAllToFront,
            Global,
            App,
            All(&[]),
            NOWHERE,
            MAC
        )
    },
    // Copy and Select All act on rows only, so text fields, such as the
    // search field and the Settings window's, keep their own Copy and Select All.
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Edit, 10, "menu-copy").with_os_action(OsAction::Copy)],
        ..shortcut!(
            "edit.copy",
            CopySelection,
            Lists,
            App,
            All(&["Mod+C"]),
            EVERYWHERE
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Edit, 20, "menu-select-all").with_os_action(OsAction::SelectAll)],
        ..shortcut!(
            "edit.select_all",
            SelectAllRows,
            Lists,
            App,
            All(&["Mod+A"]),
            EVERYWHERE
        )
    },
    shortcut!(
        "settings.close",
        CloseSettings,
        SettingsWindow,
        App,
        All(&["Escape"]),
        EVERYWHERE
    ),
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Edit, 30, "menu-find").after_separator()],
        ..shortcut!("search.focus", FocusSearch, Global, Search, All(&["Mod+F"]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Edit, 40, "menu-search-all-files")],
        ..shortcut!(
            "search.all_files",
            SearchAllFiles,
            Global,
            Search,
            MacOther(&["Mod+Alt+A"], &["Alt+A"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 5, "menu-toggle-search")],
        ..shortcut!(
            "search.toggle_pane",
            ToggleSearchPane,
            Global,
            Search,
            All(&[])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Go, 30, "menu-next-match").after_separator()],
        ..shortcut!(
            "search.next_match",
            NextMatch,
            Global,
            Search,
            All(&["Mod+G"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Go, 40, "menu-previous-match")],
        ..shortcut!(
            "search.previous_match",
            PreviousMatch,
            Global,
            Search,
            All(&["Mod+Shift+G"])
        )
    },
    shortcut!(
        "search.dismiss",
        DismissSearch,
        SearchPane,
        Search,
        All(&["Escape"])
    ),
    shortcut!(
        "search.toggle_regex",
        ToggleRegex,
        Global,
        Search,
        MacOther(&["Mod+Alt+R"], &["Alt+R"])
    ),
    shortcut!(
        "search.toggle_case",
        ToggleCaseSensitive,
        Global,
        Search,
        MacOther(&["Mod+Alt+C"], &["Alt+C"])
    ),
    shortcut!(
        "search.toggle_live",
        ToggleLiveSearch,
        Global,
        Search,
        All(&[])
    ),
    shortcut!(
        "search.copy_results",
        CopyAllResults,
        Global,
        Search,
        All(&[])
    ),
    shortcut!(
        "search.open_result",
        OpenSelectedResult,
        SearchResults,
        Search,
        All(&["Enter"])
    ),
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 10, "menu-toggle-tailing")],
        ..shortcut!(
            "follow.toggle",
            ToggleTailFollow,
            Global,
            Log,
            All(&["Mod+Shift+F"])
        )
    },
    shortcut!(
        "follow.toggle_in_log",
        ToggleTailFollow,
        LogView,
        Log,
        All(&["F"])
    ),
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Go, 10, "menu-jump-top")],
        ..shortcut!(
            "log.jump_top",
            JumpToTop,
            Global,
            Log,
            MacOther(&["Mod+Up"], &["Ctrl+Home"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Go, 20, "menu-jump-bottom")],
        ..shortcut!(
            "log.jump_bottom",
            JumpToBottom,
            Global,
            Log,
            MacOther(&["Mod+Down"], &["Ctrl+End"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::Go, 25, "menu-go-to-line")],
        ..shortcut!("log.go_to_line", GoToLine, Global, Log, All(&["Mod+L"]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 15, "menu-text-encoding")],
        ..shortcut!("log.encoding", ChooseEncoding, Global, Log, All(&[]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 20, "menu-toggle-wrap-lines")],
        ..shortcut!(
            "log.toggle_wrap",
            ToggleWrapLines,
            Global,
            Log,
            MacOther(&["Mod+Alt+Z"], &["Alt+Z"])
        )
    },
    shortcut!(
        "rows.previous",
        SelectPreviousRow,
        Lists,
        Rows,
        All(&["Up"])
    ),
    shortcut!("rows.next", SelectNextRow, Lists, Rows, All(&["Down"])),
    shortcut!(
        "rows.page_up",
        SelectPreviousPage,
        Lists,
        Rows,
        All(&["PageUp"])
    ),
    shortcut!(
        "rows.page_down",
        SelectNextPage,
        Lists,
        Rows,
        All(&["PageDown"])
    ),
    shortcut!("rows.first", SelectFirstRow, Lists, Rows, All(&["Home"])),
    shortcut!("rows.last", SelectLastRow, Lists, Rows, All(&["End"])),
    shortcut!(
        "rows.extend_up",
        ExtendSelectionUp,
        Lists,
        Rows,
        All(&["Shift+Up"])
    ),
    shortcut!(
        "rows.extend_down",
        ExtendSelectionDown,
        Lists,
        Rows,
        All(&["Shift+Down"])
    ),
    shortcut!(
        "rows.extend_page_up",
        ExtendSelectionPageUp,
        Lists,
        Rows,
        All(&["Shift+PageUp"])
    ),
    shortcut!(
        "rows.extend_page_down",
        ExtendSelectionPageDown,
        Lists,
        Rows,
        All(&["Shift+PageDown"])
    ),
    shortcut!("rows.scroll_left", ScrollLeft, Lists, Rows, All(&["Left"])),
    shortcut!(
        "rows.scroll_right",
        ScrollRight,
        Lists,
        Rows,
        All(&["Right"])
    ),
    shortcut!(
        "rows.show_menu",
        ShowRowMenu,
        Lists,
        Rows,
        All(&["Shift+F10"])
    ),
    shortcut!(
        "tabs.next",
        NextTab,
        Global,
        Tabs,
        All(&["Mod+Shift+]", "Ctrl+Tab"])
    ),
    shortcut!(
        "tabs.previous",
        PreviousTab,
        Global,
        Tabs,
        All(&["Mod+Shift+[", "Ctrl+Shift+Tab"])
    ),
    shortcut!(
        "tabs.move_left",
        MoveTabLeft,
        Global,
        Tabs,
        All(&["Mod+Shift+PageUp"])
    ),
    shortcut!(
        "tabs.move_right",
        MoveTabRight,
        Global,
        Tabs,
        All(&["Mod+Shift+PageDown"])
    ),
    shortcut!("tabs.go_to_1", ActivateTab1, Global, Tabs, All(&["Mod+1"])),
    shortcut!("tabs.go_to_2", ActivateTab2, Global, Tabs, All(&["Mod+2"])),
    shortcut!("tabs.go_to_3", ActivateTab3, Global, Tabs, All(&["Mod+3"])),
    shortcut!("tabs.go_to_4", ActivateTab4, Global, Tabs, All(&["Mod+4"])),
    shortcut!("tabs.go_to_5", ActivateTab5, Global, Tabs, All(&["Mod+5"])),
    shortcut!("tabs.go_to_6", ActivateTab6, Global, Tabs, All(&["Mod+6"])),
    shortcut!("tabs.go_to_7", ActivateTab7, Global, Tabs, All(&["Mod+7"])),
    shortcut!("tabs.go_to_8", ActivateTab8, Global, Tabs, All(&["Mod+8"])),
    shortcut!(
        "tabs.go_to_last",
        ActivateLastTab,
        Global,
        Tabs,
        All(&["Mod+9"])
    ),
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 30, "menu-zoom-in").after_separator()],
        ..shortcut!(
            "view.zoom_in",
            ZoomIn,
            Global,
            TextSize,
            All(&["Mod+=", "Mod+Plus"])
        )
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 40, "menu-zoom-out")],
        ..shortcut!("view.zoom_out", ZoomOut, Global, TextSize, All(&["Mod+-"]))
    },
    ShortcutDef {
        menu: &[MenuSlot::new(MenuName::View, 50, "menu-reset-zoom")],
        ..shortcut!(
            "view.reset_zoom",
            ResetZoom,
            Global,
            TextSize,
            All(&["Mod+0"])
        )
    },
];

#[must_use]
pub fn find(id: &str) -> Option<&'static ShortcutDef> {
    SHORTCUTS.iter().find(|def| def.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Default,
    Fixed,
    User,
    Invalid(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct EffectiveShortcut {
    pub def: &'static ShortcutDef,
    pub accelerators: Vec<Accelerator>,
    pub source: Source,
}

impl PartialEq for ShortcutDef {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ShortcutDef {}

impl std::fmt::Debug for ShortcutDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShortcutDef")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[must_use]
pub fn effective_shortcuts(config: &ShortcutsConfig, os: ShortcutOs) -> Vec<EffectiveShortcut> {
    let mut resolved: Vec<EffectiveShortcut> = SHORTCUTS
        .iter()
        .filter(|def| def.is_available(os))
        .map(|def| EffectiveShortcut {
            def,
            accelerators: def.default_accelerators(os),
            source: if def.is_fixed(os) {
                Source::Fixed
            } else {
                Source::Default
            },
        })
        .collect();

    for index in 0..resolved.len() {
        let def = resolved[index].def;
        if def.is_fixed(os) {
            continue;
        }

        let Some(values) = config.get(def.id) else {
            continue;
        };

        let mut accelerators = Vec::with_capacity(values.len());
        let mut rejected = Vec::new();
        for value in values {
            match value.parse::<Accelerator>() {
                Ok(accel) if !conflicts::is_blocked(&accel, def, &resolved, os) => accelerators.push(accel),
                _ => rejected.push(value.clone()),
            }
        }

        if rejected.is_empty() {
            resolved[index].accelerators = accelerators;
            resolved[index].source = Source::User;
        } else {
            warn!(
                id = def.id,
                ?rejected,
                "Ignoring unusable shortcut in the configuration file"
            );

            resolved[index].source = Source::Invalid(rejected);
        }
    }

    resolved
}

#[must_use]
pub fn is_default(def: &ShortcutDef, accelerators: &[Accelerator], os: ShortcutOs) -> bool {
    let defaults = def.default_accelerators(os);
    defaults.len() == accelerators.len()
        && defaults
            .iter()
            .zip(accelerators)
            .all(|(a, b)| a.same_keys(b, os))
}

#[must_use]
pub fn check(
    candidate: &Accelerator,
    target: &'static ShortcutDef,
    effective: &[EffectiveShortcut],
    shadowed_in_text_fields: &[Accelerator],
    os: ShortcutOs,
) -> Verdict {
    conflicts::validate(candidate, target, effective, shadowed_in_text_fields, os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique() {
        let mut seen = HashSet::new();
        for def in SHORTCUTS {
            assert!(seen.insert(def.id), "duplicate id {}", def.id);
        }
    }

    #[test]
    fn every_default_parses_everywhere() {
        for def in SHORTCUTS {
            for os in ShortcutOs::ALL {
                for text in def.defaults.on(os) {
                    assert!(text.parse::<Accelerator>().is_ok(), "{}: {text}", def.id);
                }
            }
        }
    }

    #[test]
    fn defaults_do_not_conflict() {
        for os in ShortcutOs::ALL {
            let effective = effective_shortcuts(&ShortcutsConfig::default(), os);
            for (i, a) in effective.iter().enumerate() {
                for b in &effective[i + 1..] {
                    if !a.def.scope.overlaps(b.def.scope) {
                        continue;
                    }

                    for ka in &a.accelerators {
                        for kb in &b.accelerators {
                            assert!(
                                !ka.same_keys(kb, os),
                                "{os:?}: {} and {} both use {ka}",
                                a.def.id,
                                b.def.id
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn configurable_defaults_are_not_reserved() {
        for os in ShortcutOs::ALL {
            let effective = effective_shortcuts(&ShortcutsConfig::default(), os);
            for shortcut in effective.iter().filter(|s| !s.def.is_fixed(os)) {
                for accel in &shortcut.accelerators {
                    assert!(
                        !conflicts::is_blocked(accel, shortcut.def, &effective, os),
                        "{os:?}: default {accel} of {} is blocked",
                        shortcut.def.id
                    );
                }
            }
        }
    }

    #[test]
    fn the_empty_window_offers_open_settings_and_about() {
        let rows: Vec<_> = SHORTCUTS
            .iter()
            .filter_map(|def| {
                def.empty_state
                    .as_ref()
                    .map(|slot| (def.id, slot.label_key))
            })
            .collect();

        assert_eq!(
            rows,
            [
                ("file.open", "empty-open-file"),
                ("app.settings", "empty-settings"),
                ("app.about", "empty-about")
            ]
        );
    }

    #[test]
    fn standard_operations_are_fixed_per_platform() {
        let quit = find("app.quit").unwrap();
        assert!(quit.is_fixed(ShortcutOs::Mac));
        assert!(quit.is_fixed(ShortcutOs::Linux));
        assert!(!quit.is_fixed(ShortcutOs::Windows));
        assert_eq!(quit.default_accelerators(ShortcutOs::Windows), Vec::new());
        let settings = find("app.settings").unwrap();
        assert!(settings.is_fixed(ShortcutOs::Mac));
        assert!(!settings.is_fixed(ShortcutOs::Linux));
        for id in ["edit.copy", "edit.select_all", "tabs.close", "settings.close"] {
            for os in ShortcutOs::ALL {
                assert!(find(id).unwrap().is_fixed(os), "{id} on {os:?}");
            }
        }
    }

    #[test]
    fn copy_and_select_all_act_only_in_row_lists() {
        for id in ["edit.copy", "edit.select_all"] {
            assert_eq!(
                find(id).unwrap().scope.contexts(),
                [Some(LOG_VIEW_CONTEXT), Some(SEARCH_RESULTS_CONTEXT)]
            );
        }
    }

    #[test]
    fn every_label_is_translated() {
        let english = include_str!("../../../../crates/watch-tower-localization/locales/en.ftl");
        let defined = |key: &str| {
            english
                .lines()
                .any(|line| line.starts_with(&format!("{key} =")))
        };

        for def in SHORTCUTS {
            assert!(defined(&def.label_key()), "missing {}", def.label_key());
        }

        for group in Group::ALL {
            assert!(defined(group.label_key()), "missing {}", group.label_key());
            if let Some(key) = group.description_key() {
                assert!(defined(key), "missing {key}");
            }
        }
    }

    fn config(entries: &[(&str, &[&str])]) -> ShortcutsConfig {
        let mut config = ShortcutsConfig::default();
        for (id, keys) in entries {
            config.set(id, keys.iter().map(|k| (*k).to_owned()).collect(), false);
        }

        config
    }

    fn keys_of(effective: &[EffectiveShortcut], id: &str) -> Vec<String> {
        effective
            .iter()
            .find(|s| s.def.id == id)
            .unwrap()
            .accelerators
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn overrides_replace_defaults() {
        let effective = effective_shortcuts(&config(&[("follow.toggle", &["Mod+K"])]), ShortcutOs::Linux);
        assert_eq!(keys_of(&effective, "follow.toggle"), ["Mod+K"]);
        assert_eq!(keys_of(&effective, "view.reset_zoom"), ["Mod+0"]);
    }

    #[test]
    fn empty_list_unbinds() {
        let effective = effective_shortcuts(&config(&[("follow.toggle", &[])]), ShortcutOs::Mac);
        assert_eq!(keys_of(&effective, "follow.toggle"), Vec::<String>::new());
    }

    #[test]
    fn unusable_values_fall_back_to_defaults() {
        for (value, os) in [
            ("Mod+Nonsense", ShortcutOs::Mac),
            ("Mod+Q", ShortcutOs::Mac),
            ("Alt+F4", ShortcutOs::Windows),
            ("Super+K", ShortcutOs::Linux),
            ("K", ShortcutOs::Linux),
        ] {
            let effective = effective_shortcuts(&config(&[("follow.toggle", &[value])]), os);
            assert_eq!(
                keys_of(&effective, "follow.toggle"),
                ["Mod+Shift+F"],
                "{value} on {os:?}"
            );

            let shortcut = effective
                .iter()
                .find(|s| s.def.id == "follow.toggle")
                .unwrap();

            assert_eq!(shortcut.source, Source::Invalid(vec![value.to_owned()]));
        }
    }

    #[test]
    fn fixed_shortcuts_ignore_the_configuration() {
        let effective = effective_shortcuts(&config(&[("edit.copy", &["Mod+K"])]), ShortcutOs::Windows);
        assert_eq!(keys_of(&effective, "edit.copy"), ["Mod+C"]);
    }

    #[test]
    fn recognizes_defaults_by_keys() {
        let def = find("follow.toggle").unwrap();
        let ctrl_f: Accelerator = "Ctrl+Shift+F".parse().unwrap();
        assert!(is_default(
            def,
            std::slice::from_ref(&ctrl_f),
            ShortcutOs::Linux
        ));
        assert!(!is_default(def, &[ctrl_f], ShortcutOs::Mac));
    }
}
