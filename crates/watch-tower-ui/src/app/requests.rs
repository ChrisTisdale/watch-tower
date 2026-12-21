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

//! Files that clients send to this process, which is the server.
//!
//! Requests arrive on a channel from the connection threads. Each one gets a
//! task of its own, so that one with slow paths doesn't hold up the others:
//! its paths are sorted and resolved in the background for a short while, as
//! at startup, but waiting on a timer instead of blocking windows in use. The
//! request is then started, and its window chosen, in one turn of the main
//! thread.

use crate::app::application::{ResolvedFile, STARTUP_RESOLVE_TIMEOUT, resolve_files};
use crate::app::main_windows;
use crate::natural_sort;
use gpui_kit::{App, FutureExt as _};
use tracing::{debug, info};
use watch_tower_ipc::server::{PendingRequest, Requests, Server, Start};

/// Serves the requests of this process, which is the server. The first one
/// opens the first window; with none, the process quits after a while.
pub fn init(server: Server, requests: Requests, cx: &mut App) {
    server.mark_ready();
    main_windows::set_server(server.clone(), cx);
    let quitting = server;
    // Ends that start in GPUI or the system, such as Quit in the Dock, come
    // here without the Quit command.
    cx.on_app_quit(move |cx| {
        quitting.shut_down();
        let server = quitting.clone();
        // Gives the connections time to send their last messages; this must
        // not need the main thread.
        cx.background_executor()
            .spawn(async move { server.drain(watch_tower_ipc::limits::DRAIN) })
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(request) = requests.recv().await {
            cx.update(|cx| receive(request, cx));
        }
    })
    .detach();
    main_windows::quit_if_idle_later(cx);
}

fn receive(request: PendingRequest, cx: &mut App) {
    info!(
        files = request.paths.len(),
        new_window = request.new_window,
        wait_until_closed = request.wait_until_closed,
        "Received files to open"
    );
    debug!(paths = ?request.paths, "Files to open");
    main_windows::request_received(cx);
    let mut paths = request.paths.clone();
    paths.sort_by(|a, b| natural_sort::natural_path_cmp(a, b));
    let resolving = resolve_files(paths.clone(), false, cx);
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        let files = resolving
            .with_timeout(STARTUP_RESOLVE_TIMEOUT, &executor)
            .await
            .unwrap_or_else(|_| {
                // Expected on a slow or network drive.
                info!(
                    files = paths.len(),
                    timeout = ?STARTUP_RESOLVE_TIMEOUT,
                    "Files are slow to resolve; opening them by the paths given"
                );
                ResolvedFile::unresolved(paths)
            });
        cx.update(|cx| {
            carry_out(request, files, cx);
            main_windows::request_done(cx);
        });
    })
    .detach();
}

fn carry_out(request: PendingRequest, files: Vec<ResolvedFile>, cx: &mut App) {
    match request.start() {
        Start::Started(active) => main_windows::open_for_client(files, active, cx),
        Start::Cancelled => debug!("Skipped a request its client has given up on"),
        Start::ShuttingDown => debug!("Refused a request, as the application quits"),
    }
}
