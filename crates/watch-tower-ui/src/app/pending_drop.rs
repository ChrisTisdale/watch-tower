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

//! A tab released outside its window, until it is known which window is under
//! the pointer. On Wayland only the source window hears of the pointer during
//! a drag. After the release, the compositor sends the pointer to the window
//! really under it, usually within a millisecond.

use crate::app::application::MoveSource;
use crate::app::drop_target::Target;
use crate::app::main_windows::Released;
use gpui_kit::{AnyWindowHandle, App, Global, Point, ScaledPixels};
use std::time::{Duration, Instant};
use tracing::debug;

const AFTER_LEAVING: Duration = Duration::from_millis(10);

const AT_MOST: Duration = Duration::from_millis(150);

const CONFIRMING_DISTANCE: f32 = 48.0;

#[derive(Debug, Clone, Copy)]
pub struct Proposal {
    pub pointer: Point<ScaledPixels>,
    pub target: Option<Target>,
}

#[derive(Debug)]
pub struct PendingDrop {
    id: u64,
    source: MoveSource,
    released: Released,
    far: bool,
    released_at: Instant,
    left_source: bool,
    proposal: Option<Proposal>,
}

#[derive(Debug, Default)]
struct Drops {
    pending: Option<PendingDrop>,
    last_id: u64,
    expired: Option<Instant>,
}

impl Global for Drops {}

impl PendingDrop {
    #[must_use]
    pub const fn source(&self) -> &MoveSource {
        &self.source
    }

    #[must_use]
    pub fn is_confirmed_at(&self, pointer: Point<ScaledPixels>) -> bool {
        self.proposal.is_none_or(|proposal| {
            let moved = pointer - proposal.pointer;
            let is_near = moved.x.as_f32().hypot(moved.y.as_f32()) <= CONFIRMING_DISTANCE;
            if !is_near {
                debug!(?moved, "The pointer is too far from the release");
            }

            is_near
        })
    }

    #[must_use]
    pub fn proposed_in(&self, window: AnyWindowHandle) -> Option<Target> {
        self.proposal?
            .target
            .filter(|target| target.window == window)
    }

    pub fn over_no_window(self, cx: &mut App) {
        if !self.far {
            debug!("Released near the window's edge; the tab stays");
            return;
        }

        cx.defer(move |cx| self.source.move_to_new_window(self.released, cx));
    }
}

pub fn wait(source: MoveSource, released: Released, far: bool, proposal: Option<Proposal>, cx: &mut App) {
    let drops = cx.default_global::<Drops>();
    drops.last_id += 1;
    let id = drops.last_id;
    drops.expired = None;
    drops.pending = Some(PendingDrop {
        id,
        source,
        released,
        far,
        released_at: Instant::now(),
        left_source: false,
        proposal,
    });

    debug!("A tab was released outside its window; waiting for the pointer");
    expire_after(AT_MOST, id, cx);
}

fn expire_after(wait: Duration, id: u64, cx: &App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            let drops = cx.default_global::<Drops>();
            let Some(drop) = drops.pending.take_if(|drop| drop.id == id) else {
                return;
            };

            drops.expired = Some(drop.released_at);
            debug!(since_release = ?drop.released_at.elapsed(), "No main window got the pointer");
            drop.over_no_window(cx);
        });
    })
    .detach();
}

#[must_use]
pub fn is_awaited(cx: &App) -> bool {
    cx.try_global::<Drops>()
        .is_some_and(|drops| drops.pending.is_some() || drops.expired.is_some())
}

pub fn pointer_arrived(window: AnyWindowHandle, cx: &mut App) -> Option<PendingDrop> {
    let drops = cx.default_global::<Drops>();
    let window = window.window_id();
    if let Some(released_at) = drops.expired.take() {
        debug!(?window, since_release = ?released_at.elapsed(), "A window got the pointer after the wait");
    }

    let drop = drops.pending.take()?;
    debug!(?window, since_release = ?drop.released_at.elapsed(), "A window got the pointer");
    Some(drop)
}

pub fn pointer_left(window: AnyWindowHandle, cx: &mut App) {
    let drop = cx
        .default_global::<Drops>()
        .pending
        .as_mut()
        .filter(|drop| drop.source.window() == window && !drop.left_source);

    if let Some(drop) = drop {
        drop.left_source = true;
        debug!(since_release = ?drop.released_at.elapsed(), "The pointer left the source window");
        let id = drop.id;
        expire_after(AFTER_LEAVING, id, cx);
    }
}

pub fn discard(cx: &mut App) {
    let drops = cx.default_global::<Drops>();
    drops.expired = None;
    if drops.pending.take().is_some() {
        debug!("A button was pressed; the released tab stays");
    }
}
