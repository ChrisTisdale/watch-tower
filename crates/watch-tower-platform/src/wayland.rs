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
//! with a queue of its own. `wl_registry` can't be destroyed, so the view,
//! its registry and the bound `xdg_activation_v1` are made once and kept for
//! the life of the process.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::io;
use std::sync::{Mutex, PoisonError};
use tracing::debug;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};

/// The state of the queue. It handles no events.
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
        reason = "GPUI's Wayland surface is only reachable as a raw pointer"
    )]
    // SAFETY: the pointer comes from a handle borrowed from `window` for the
    // whole call, so the surface stays alive while it is used. Its interface
    // is checked against `WlSurface`.
    let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }
        .map_err(io::Error::other)?;

    let address = display.display.as_ptr().addr();
    let mut bound = BOUND.lock().unwrap_or_else(PoisonError::into_inner);
    if bound.is_none() {
        *bound = Some(Bound::new(display.display.as_ptr(), address)?);
    }

    let sent = match bound.as_mut() {
        Some(bound) if bound.display == address => bound.activate(surface, token),
        Some(_) => {
            debug!("The window is on another Wayland display than the first one");
            Ok(false)
        }
        None => Ok(false),
    };

    drop(bound);
    sent
}

/// The view of GPUI's display, made on the first activation. GPUI has one
/// display for the life of the process.
static BOUND: Mutex<Option<Bound>> = Mutex::new(None);

/// A view of GPUI's display with a queue of its own, and what was bound on it.
struct Bound {
    /// The address of the display it views.
    display: usize,
    connection: Connection,
    queue: EventQueue<Activation>,
    /// `None` when the compositor has no `xdg_activation_v1`.
    activation: Option<XdgActivationV1>,
}

impl Bound {
    fn new(display: *mut std::ffi::c_void, address: usize) -> io::Result<Self> {
        #[expect(
            unsafe_code,
            reason = "GPUI's Wayland display is only reachable as a raw pointer"
        )]
        // SAFETY: the display is GPUI's, which keeps it open for the life of
        // the process; this view is kept in a static that is never dropped,
        // so it is never used after the display is closed. The backend
        // borrows the display without owning it.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<Activation>(&connection).map_err(io::Error::other)?;
        let activation = globals
            .bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ())
            .ok();

        if activation.is_some() {
            debug!("Bound xdg_activation_v1 on GPUI's Wayland display");
        } else {
            debug!("The compositor has no xdg_activation_v1");
        }

        Ok(Self {
            display: address,
            connection,
            queue,
            activation,
        })
    }

    fn activate(&mut self, surface: ObjectId, token: &str) -> io::Result<bool> {
        self.queue
            .dispatch_pending(&mut Activation)
            .map_err(io::Error::other)?;

        let Some(activation) = &self.activation else {
            return Ok(false);
        };

        let surface = WlSurface::from_id(&self.connection, surface).map_err(io::Error::other)?;
        activation.activate(token.to_owned(), &surface);
        self.connection.flush().map_err(io::Error::other)?;
        Ok(true)
    }
}
