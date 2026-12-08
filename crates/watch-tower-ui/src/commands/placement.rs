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

//! Where commands appear outside the keyboard: their menu items. Each
//! shortcut in the registry names its own places, so a new command is added
//! in one place.

use crate::commands::accelerator::ShortcutOs;
use gpui_kit::OsAction;
use gpui_kit::component::IconName;

/// A top-level menu, in menu-bar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuName {
    /// The application menu, on macOS only.
    App,
    File,
    Edit,
    View,
    Go,
    Help,
}

impl MenuName {
    pub const ALL: [Self; 6] = [Self::App, Self::File, Self::Edit, Self::View, Self::Go, Self::Help];

    /// The localization key of the menu's title.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::App => "app-name",
            Self::File => "menu-file",
            Self::Edit => "menu-edit",
            Self::View => "menu-view",
            Self::Go => "menu-go",
            Self::Help => "menu-help",
        }
    }

    /// Whether the menu exists on `os`.
    #[must_use]
    pub const fn is_available(self, os: ShortcutOs) -> bool {
        !matches!(self, Self::App) || matches!(os, ShortcutOs::Mac)
    }
}

/// A menu item for a command on some platforms. A command can have several,
/// such as Quit, which is in the application menu on macOS and in File
/// elsewhere.
#[derive(Clone, Copy)]
pub struct MenuSlot {
    pub menu: MenuName,
    /// Position within the menu; items are sorted by it.
    pub order: u8,
    /// The localization key of the item's text, which may differ from the
    /// shortcut's name on the Keyboard shortcuts page.
    pub label_key: &'static str,
    /// Whether a separator comes before the item.
    pub separator_before: bool,
    /// The operating-system action the item stands for, such as Copy.
    pub os_action: Option<OsAction>,
    pub platforms: &'static [ShortcutOs],
}

// `OsAction` has no `Debug`; it is shown as whether there is one.
impl std::fmt::Debug for MenuSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuSlot")
            .field("menu", &self.menu)
            .field("order", &self.order)
            .field("label_key", &self.label_key)
            .field("separator_before", &self.separator_before)
            .field("has_os_action", &self.os_action.is_some())
            .field("platforms", &self.platforms)
            .finish()
    }
}

impl MenuSlot {
    /// An item in `menu` at `order`, on every platform.
    #[must_use]
    pub const fn new(menu: MenuName, order: u8, label_key: &'static str) -> Self {
        Self {
            menu,
            order,
            label_key,
            separator_before: false,
            os_action: None,
            platforms: &ShortcutOs::ALL,
        }
    }

    /// The same item, after a separator.
    #[must_use]
    pub const fn after_separator(mut self) -> Self {
        self.separator_before = true;
        self
    }

    /// The same item, only on `platforms`.
    #[must_use]
    pub const fn on(mut self, platforms: &'static [ShortcutOs]) -> Self {
        self.platforms = platforms;
        self
    }

    /// The same item, standing for `action`.
    #[must_use]
    pub const fn os_action(mut self, action: OsAction) -> Self {
        self.os_action = Some(action);
        self
    }

    #[must_use]
    pub fn is_available(&self, os: ShortcutOs) -> bool {
        self.platforms.contains(&os)
    }
}

/// A row of the empty window's action list.
#[derive(Clone)]
pub struct EmptySlot {
    /// The localization key of the row's text, also its element id.
    pub label_key: &'static str,
    /// The icon drawn before the text.
    pub icon: IconName,
}

// `IconName` has no `Debug`; the label key identifies the row.
impl std::fmt::Debug for EmptySlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmptySlot")
            .field("label_key", &self.label_key)
            .finish_non_exhaustive()
    }
}
