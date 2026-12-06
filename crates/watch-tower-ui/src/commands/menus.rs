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

//! The application menus: only what is needed to quit and to close a tab.

use crate::commands::actions::{CloseActiveTab, Quit};
use gpui_kit::{App, Menu, MenuItem};
use tracing::debug;
use watch_tower_localization::translate;

fn app_menus() -> Vec<Menu> {
    let close_tab = MenuItem::action(translate!("menu-close-tab"), CloseActiveTab);
    if cfg!(target_os = "macos") {
        vec![
            Menu::new(translate!("app-name")).items([MenuItem::action(translate!("menu-quit-app"), Quit)]),
            Menu::new(translate!("menu-file")).items([close_tab]),
        ]
    } else {
        let quit = if cfg!(target_os = "windows") {
            translate!("menu-exit")
        } else {
            translate!("menu-quit")
        };
        vec![Menu::new(translate!("menu-file")).items([close_tab, MenuItem::separator(), MenuItem::action(quit, Quit)])]
    }
}

/// Sets the application menus.
pub fn set_app_menus(cx: &App) {
    debug!("Setting the application menus");
    cx.set_menus(app_menus());
}
