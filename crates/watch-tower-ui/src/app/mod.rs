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

pub mod about_dialog;
pub mod application;
pub mod drag_out;
pub mod drop_target;
pub mod empty_state;
pub mod encoding_menu;
pub mod go_to_line;
#[cfg(target_os = "macos")]
pub mod install_command;
pub mod license_dialog;
mod licenses;
pub mod main_windows;
pub mod menu_bar;
pub mod pending_drop;
pub mod requests;
pub mod single_window;
pub mod status_bar;
