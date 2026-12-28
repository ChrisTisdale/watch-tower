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

//! The monospace font that comes with Watch Tower, used where neither the
//! theme nor the user names one.

use gpui_kit::App;
use std::borrow::Cow;
use tracing::debug;

/// The name the font files give their family.
pub const MONO_FONT_FAMILY: &str = "RobotoMono Nerd Font Mono";

const REGULAR: &[u8] = include_bytes!("../../../../resources/fonts/roboto-mono/RobotoMonoNerdFontMono-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../../../resources/fonts/roboto-mono/RobotoMonoNerdFontMono-Bold.ttf");

pub const FILES: [&[u8]; 2] = [REGULAR, BOLD];

/// Makes the font available to the application.
///
/// # Errors
/// Returns an error if the platform can't read the font files.
pub fn register(cx: &App) -> Result<(), impl std::fmt::Display + use<>> {
    debug!(font = MONO_FONT_FAMILY, "Adding the bundled font");
    cx.text_system()
        .add_fonts(FILES.map(Cow::Borrowed).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_files_are_of_the_named_family() {
        // Font files store their names as big-endian UTF-16.
        let name: Vec<u8> = MONO_FONT_FAMILY
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();

        for file in [REGULAR, BOLD] {
            assert!(file.windows(name.len()).any(|bytes| bytes == name));
        }
    }
}
