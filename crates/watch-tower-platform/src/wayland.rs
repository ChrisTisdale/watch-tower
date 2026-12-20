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
//! Bringing a window to the front on Wayland for a later launch.
//!
//! Wayland lets a process focus its window only with an `xdg_activation_v1`
//! token that the compositor handed out for a user action, such as the
//! launch of a desktop entry or a command in a terminal. The launcher passes
//! it to the program it starts as `XDG_ACTIVATION_TOKEN`; a client hands it
//! to the running process, which activates its window with it here.
//!
//! GPUI takes such a token only for the first window of its own process, so
//! this makes the request itself, on GPUI's connection: a second view of it,
//! with a queue of its own, that lives only for the call.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::io;
use tracing::debug;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};

/// The state of the short-lived queue. It handles no events.
#[derive(Debug)]
struct Activation;

impl Dispatch<WlRegistry, GlobalListContents> for Activation {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for Activation {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: xdg_activation_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Asks the compositor to bring `window` to the front with `token`.
///
/// Returns whether the request was sent: not if the window isn't a Wayland
/// one or the compositor has no `xdg_activation_v1`. The compositor may still
/// refuse, as for a token it no longer knows; nothing tells the client.
///
/// # Errors
///
/// The connection failed, or the window's surface couldn't be found on it.
pub fn activate_with_token(window: &(impl HasWindowHandle + HasDisplayHandle), token: &str) -> io::Result<bool> {
    let (Ok(window_handle), Ok(display_handle)) = (window.window_handle(), window.display_handle()) else {
        return Ok(false);
    };
    let (RawWindowHandle::Wayland(surface), RawDisplayHandle::Wayland(display)) =
        (window_handle.as_raw(), display_handle.as_raw())
    else {
        return Ok(false);
    };

    #[expect(
        unsafe_code,
        reason = "GPUI's Wayland display and surface are only reachable as raw pointers"
    )]
    // SAFETY: both pointers come from handles borrowed from `window` for the
    // whole call, so the display and surface stay alive while they are used.
    // The backend borrows the display without owning it, and everything made
    // on it, the backend included, is dropped before this returns. The
    // surface's interface is checked against `WlSurface`.
    let (connection, surface) = unsafe {
        let backend = Backend::from_foreign_display(display.display.as_ptr().cast());
        let connection = Connection::from_backend(backend);
        let id =
            ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()).map_err(io::Error::other)?;
        (connection, id)
    };
    let surface = WlSurface::from_id(&connection, surface).map_err(io::Error::other)?;
    let (globals, queue) = registry_queue_init::<Activation>(&connection).map_err(io::Error::other)?;
    let Ok(activation) = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ()) else {
        debug!("The compositor has no xdg_activation_v1");
        return Ok(false);
    };
    activation.activate(token.to_owned(), &surface);
    activation.destroy();
    connection.flush().map_err(io::Error::other)?;
    Ok(true)
}
