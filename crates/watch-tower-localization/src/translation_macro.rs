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

/// Translates a message in the display language: `translate!(id)`, or
/// `translate!(id, { name => value, ... })` with arguments of any
/// [`FluentArg`](crate::FluentArg) type.
#[macro_export]
macro_rules! translate {
    ($id:expr) => {
        $crate::translate($id, None)
    };
    ($id:expr, { $($key:expr => $value:expr),* $(,)? }) => {{
        let mut args = $crate::FluentArgs::new();
        $(args.set($key, $crate::FluentArg::into_fluent_arg($value));)*
        $crate::translate($id, Some(&args))
    }};
}
