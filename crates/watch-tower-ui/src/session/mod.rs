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

//! A file session: the file buffer that follows the file, its panel and the
//! log view, how rows, the gutter and the selection are drawn, and the tab
//! strip.

mod clipboard;
mod file_buffer;
pub mod file_session_panel;
pub mod line_gutter;
mod line_render;
mod log_output_view;
pub mod log_row;
mod row_selection;
pub mod tab_bar;
