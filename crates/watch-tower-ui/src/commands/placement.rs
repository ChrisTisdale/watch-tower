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

use crate::commands::accelerator::ShortcutOs;
use gpui_kit::OsAction;
use gpui_kit::component::IconName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuName {
    App,
    File,
    Edit,
    View,
    Go,
    Window,
    Help,
}

impl MenuName {
    pub const ALL: [Self; 7] = [
        Self::App,
        Self::File,
        Self::Edit,
        Self::View,
        Self::Go,
        Self::Window,
        Self::Help,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::App => "app-name",
            Self::File => "menu-file",
            Self::Edit => "menu-edit",
            Self::View => "menu-view",
            Self::Go => "menu-go",
            Self::Window => "menu-window",
            Self::Help => "menu-help",
        }
    }

    #[must_use]
    pub const fn is_available(self, os: ShortcutOs) -> bool {
        !matches!(self, Self::App) || matches!(os, ShortcutOs::Mac)
    }
}

#[derive(Clone)]
pub struct MenuSlot {
    pub menu: MenuName,
    pub order: u8,
    pub label_key: &'static str,
    pub separator_before: bool,
    pub os_action: Option<OsAction>,
    pub platforms: &'static [ShortcutOs],
}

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

    #[must_use]
    pub const fn after_separator(mut self) -> Self {
        self.separator_before = true;
        self
    }

    #[must_use]
    pub const fn with_platforms(mut self, platforms: &'static [ShortcutOs]) -> Self {
        self.platforms = platforms;
        self
    }

    #[must_use]
    pub const fn with_os_action(mut self, action: OsAction) -> Self {
        self.os_action = Some(action);
        self
    }

    #[must_use]
    pub fn is_available(&self, os: ShortcutOs) -> bool {
        self.platforms.contains(&os)
    }
}

#[derive(Clone)]
pub struct EmptySlot {
    pub label_key: &'static str,
    pub icon: IconName,
}

impl std::fmt::Debug for EmptySlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmptySlot")
            .field("label_key", &self.label_key)
            .finish_non_exhaustive()
    }
}
