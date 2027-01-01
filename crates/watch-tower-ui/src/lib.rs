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

//! The Watch Tower window, built with GPUI: the application shell, one tab
//! per open file, and themes.
//!
//! [`run`] starts the application. Everything else is private to this crate;
//! the work that doesn't need GPUI (configuration, localization, text) lives
//! in crates of its own.

mod app;
mod commands;
mod controls;
mod highlight_engine;
mod locale;
mod log_read;
mod menu_button;
mod natural_sort;
mod notice;
mod pointer_exit;
mod press_focus;
mod resources;
mod rule_color;
mod search;
mod session;
mod session_state;
mod settings;
mod startup;
mod state;
mod style;
#[cfg(test)]
mod test_support;
mod theme;
#[cfg(test)]
mod translation_keys;
mod window_frame;

pub use startup::{Mode, run};
