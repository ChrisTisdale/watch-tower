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

//! Translations and number formatting.
//!
//! The Fluent catalogs in `locales/` are compiled in. [`configure`] picks the
//! display language and the number locale; [`translate!`] and [`translate()`]
//! look messages up in the display language, falling back to English.
//! Numbers passed as arguments stay numbers, so catalogs can select plural
//! forms, and are formatted with ICU for the number locale.

mod localizer;
mod resources;
mod translation_macro;
mod written_language;

pub use fluent::FluentArgs;
pub use localizer::{
    LocaleChoice, NumberFormat, available_locales, configure, current_language, current_language_name, english_text,
    format_line_number, number_format_locales, parse_line_number, system_locale_name, translate,
};
pub use written_language::WrittenLanguage;

/// Wraps `text` in Unicode first-strong and pop directional isolates, so a
/// right-to-left file name passed to a translation can't reorder the text
/// around it.
///
/// Catalogs are formatted without Fluent's own isolation (it
/// would wrap numbers and fixed labels too), so arguments that come from
/// file names use this.
#[must_use]
pub fn isolate(text: &str) -> String {
    format!("\u{2068}{text}\u{2069}")
}

/// A value passed to a translation: numbers stay numbers, so Fluent can pick
/// plural forms and format them for the number locale.
pub trait FluentArg {
    /// The value as a Fluent argument.
    fn into_fluent_arg(self) -> fluent::FluentValue<'static>;
}

macro_rules! numeric_fluent_arg {
    ($($ty:ty),*) => {$(
        impl FluentArg for $ty {
            fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
                fluent::FluentValue::from(self)
            }
        }
    )*};
}

numeric_fluent_arg!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

impl FluentArg for String {
    fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
        fluent::FluentValue::from(self)
    }
}

impl FluentArg for &str {
    fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
        fluent::FluentValue::from(self.to_owned())
    }
}

impl FluentArg for &String {
    fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
        fluent::FluentValue::from(self.clone())
    }
}

#[cfg(feature = "gpui")]
impl FluentArg for gpui_kit::SharedString {
    fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
        fluent::FluentValue::from(self.to_string())
    }
}

#[cfg(feature = "gpui")]
impl FluentArg for &gpui_kit::SharedString {
    fn into_fluent_arg(self) -> fluent::FluentValue<'static> {
        fluent::FluentValue::from(self.to_string())
    }
}
