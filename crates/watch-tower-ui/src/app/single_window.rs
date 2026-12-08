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

//! Keeps windows such as Settings to a single instance.

use gpui_kit::{AnyWindowHandle, App};

/// Brings `handle`'s window to the front if it is still open, and reports
/// whether it was.
///
/// An action from the window's own menu or shortcut runs while gpui has that
/// window checked out for the update, so updating it at that moment fails
/// even though it is open. It is then still listed in [`App::windows`], and
/// is brought forward once the current update has finished instead.
pub fn bring_to_front(handle: Option<AnyWindowHandle>, cx: &mut App) -> bool {
    let Some(handle) = handle.filter(|handle| cx.windows().contains(handle)) else {
        return false;
    };
    if handle
        .update(cx, |_, window, _| window.activate_window())
        .is_err()
    {
        cx.defer(move |cx| {
            // The window may close before the deferred call runs; there is
            // then nothing left to bring forward.
            handle
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        });
    }
    true
}
