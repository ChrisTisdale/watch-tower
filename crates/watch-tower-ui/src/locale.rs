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

use gpui_kit::component::set_locale;
use watch_tower_config::LocaleConfig;
use watch_tower_localization::{configure, current_language};

/// Applies the locale settings to the application's text and to the text
/// built into GPUI Kit's components, which has translations of its own.
pub fn apply(locale: &LocaleConfig) {
    configure(
        locale.locale.as_deref(),
        &locale.number_format(),
        locale.group_line_numbers.is_on(),
    );

    set_locale(&current_language());
}
