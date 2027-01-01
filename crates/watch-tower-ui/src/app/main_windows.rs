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
//! The main windows of the process: opening them, knowing which one was used
//! last, and quitting once nothing is left open. The Settings window isn't a
//! main window, but the application stays open while it is.
//!
//! When this process is the server, files that clients send arrive through
//! [`open_for_client`]. GPUI opens a window in a later
//! turn of the main thread, so a request may join a window that is still being
//! opened; its tabs are added, and its client told, once that window exists.

use crate::app::application::{MoveSource, MovedTab, ResolvedFile, StartupFiles, WatchTower};
use crate::app::drop_target::{self, Target};
use crate::app::single_window;
use crate::commands::menus;
use crate::notice::{Notice, NoticeTimeout};
use crate::session::file_session_panel;
use crate::session_state::{SavedWindow, SessionStore, WindowGeometry, WindowKey};
use crate::settings;
use crate::state::AppState;
use crate::style::{
    MENU_BAR_HEIGHT, TAB_STRIP_IS_TITLE_BAR, TRAFFIC_LIGHT_INSET, TRAFFIC_LIGHT_POSITION, WINDOW_HAS_MENU_BAR,
    WINDOW_MIN_SIZE, default_window_bounds,
};
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, DisplayId, Entity, EntityId, Global, Pixels, PlatformDisplay, Point, Task,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowId, WindowOptions, point, px,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use tracing::{debug, error, info, trace, warn};
use watch_tower_config::error_field;
use watch_tower_config::{MissingRecentFiles, OpenFilesIn, SessionRestore};
use watch_tower_ipc::MAX_FOLDER_FILES;
use watch_tower_ipc::server::{ActiveRequest, Server, WaitGuard};
use watch_tower_localization::translate;
use watch_tower_platform as app_icon;

/// How far a new window is moved from the last one, so it doesn't hide it.
const CASCADE_OFFSET: Pixels = px(28.0);

const FIRST_TAB: Point<Pixels> = point(
    if TAB_STRIP_IS_TITLE_BAR {
        TRAFFIC_LIGHT_INSET
    } else {
        px(0.0)
    },
    if WINDOW_HAS_MENU_BAR {
        MENU_BAR_HEIGHT
    } else {
        px(0.0)
    },
);

/// How long after raising a window it is checked, and asks for attention if
/// the system kept it in the background.
const ATTENTION_DELAY: Duration = Duration::from_millis(500);

const TOO_MANY_FILES_TIMEOUT: Duration = Duration::from_secs(15);

/// Files a client sent, waiting for a window being opened.
type Pending = (Vec<ResolvedFile>, ActiveRequest);

pub type WindowTab = (WindowId, EntityId);

#[derive(Debug, PartialEq, Eq)]
enum WaitsFor {
    Tabs(HashSet<WindowTab>),
    Window(WindowId),
}

impl WaitsFor {
    fn tabs_changed(&mut self, window: WindowId, open: &HashSet<EntityId>) -> bool {
        match self {
            Self::Tabs(tabs) => {
                tabs.retain(|(tab_window, tab)| *tab_window != window || open.contains(tab));
                !tabs.is_empty()
            }
            Self::Window(_) => true,
        }
    }

    fn window_closed(&mut self, window: WindowId) -> bool {
        match self {
            Self::Tabs(_) => self.tabs_changed(window, &HashSet::new()),
            Self::Window(waited_for) => *waited_for != window,
        }
    }

    fn tab_moved(&mut self, from: WindowTab, to: WindowTab) {
        if let Self::Tabs(tabs) = self
            && tabs.remove(&from)
        {
            tabs.insert(to);
        }
    }
}

#[derive(Debug)]
struct Waiter {
    waits_for: WaitsFor,
    /// Kept only to be dropped, which tells the client.
    _guard: WaitGuard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWindow {
    pub handle: AnyWindowHandle,
    pub title: String,
}

/// The requests that wait for a window being opened. `None` once the window
/// exists and has taken them.
type Joins = Rc<RefCell<Option<Vec<Pending>>>>;

#[derive(Debug, Default)]
struct MainWindows {
    /// The open windows, in the order they were opened.
    open: Vec<OpenWindow>,
    by_activity: Vec<AnyWindowHandle>,
    /// What each window is saved as.
    keys: HashMap<WindowId, WindowKey>,
    /// Each window's view, which decides whether it may close.
    views: HashMap<WindowId, WeakEntity<WatchTower>>,
    /// The windows that were asked for and don't exist yet, with the requests
    /// that wait for them: GPUI opens a window in a later turn of the main
    /// thread.
    opening: Vec<(u64, Joins)>,
    last_opening: u64,
    /// Whether a window is asking before the application quits.
    confirming_quit: bool,
    waiters: Vec<Waiter>,
    /// Whether the windows the application starts with were opened.
    started: bool,
    /// Requests received and not yet carried out.
    in_flight: usize,
    server: Option<Server>,
    #[cfg(test)]
    fails_to_open: bool,
}

impl Global for MainWindows {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    bounds: WindowBounds,
    display: Option<DisplayId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Released {
    pub pointer: Point<Pixels>,
    pub offset: Point<Pixels>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Screen {
    id: DisplayId,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
}

impl Screen {
    fn of(display: &dyn PlatformDisplay) -> Self {
        Self {
            id: display.id(),
            bounds: display.bounds(),
            visible: display.visible_bounds(),
        }
    }
}

/// Starts keeping track of the windows. The application must run with
/// `QuitMode::Explicit`, as this ends it when its last window closes.
pub fn init(cx: &mut App) {
    cx.set_global(MainWindows::default());
    file_session_panel::register_panel(cx);
    cx.on_window_closed(|cx, id| {
        let windows = cx.global_mut::<MainWindows>();
        windows
            .by_activity
            .retain(|window| window.window_id() != id);

        // Tells the clients that waited for this window or its tabs.
        windows
            .waiters
            .retain_mut(|waiter| waiter.waits_for.window_closed(id));

        // Quitting doesn't come here, so the windows open then stay saved.
        let key = windows.keys.remove(&id);
        windows.views.remove(&id);
        let before = windows.open.len();
        windows
            .open
            .retain(|window| window.handle.window_id() != id);

        let open = windows.open.len();
        if open != before {
            update_menu(cx);
            drop_target::windows_changed(cx);
        }

        if let Some(key) = key {
            info!(window = %key, open, "Closed a window");
            SessionStore::global(cx).update(cx, |session, cx| session.remove_window(key, cx));
        }

        quit_if_unused(cx);
    })
    .detach();
}

/// Lists a main window that was just created. It counts as the most recently
/// active one, even if it never gets the focus.
pub fn add(window: AnyWindowHandle, key: WindowKey, view: WeakEntity<WatchTower>, cx: &mut App) {
    let windows = cx.default_global::<MainWindows>();
    windows.keys.insert(window.window_id(), key);
    windows.views.insert(window.window_id(), view);
    windows.open.push(OpenWindow {
        handle: window,
        title: translate!("app-title"),
    });

    mark_active(window, cx);
    update_menu(cx);
    drop_target::windows_changed(cx);
}

/// Closes `window`. A main window with several tabs may ask first; the
/// Settings window closes at once.
pub fn close(window: AnyWindowHandle, cx: &mut App) {
    let view = cx
        .try_global::<MainWindows>()
        .and_then(|windows| windows.views.get(&window.window_id()))
        .and_then(WeakEntity::upgrade);

    let closed = window.update(cx, |_, window, cx| {
        let may_close = view.is_none_or(|view| view.update(cx, |view, cx| view.may_close(window, cx)));
        if may_close {
            window.remove_window();
        }
    });

    if let Err(err) = closed {
        debug!(error = error_field(&*err), "Couldn't close the window");
    }
}

pub fn mark_active(window: AnyWindowHandle, cx: &mut App) {
    let windows = cx.default_global::<MainWindows>();
    windows.by_activity.retain(|other| *other != window);
    windows.by_activity.insert(0, window);
    if let Some(&key) = windows.keys.get(&window.window_id()) {
        SessionStore::global(cx).update(cx, |session, cx| session.raise_window(key, cx));
    }
}

/// Notes the title a main window shows. This is called for every frame, so it
/// does nothing while the title stays the same.
pub fn set_title(window: AnyWindowHandle, title: &str, cx: &mut App) {
    let changed = open_windows(cx)
        .iter()
        .any(|open| open.handle == window && open.title != title);

    if !changed {
        return;
    }

    for open in &mut cx.global_mut::<MainWindows>().open {
        if open.handle == window {
            title.clone_into(&mut open.title);
        }
    }

    update_menu(cx);
}

#[must_use]
pub fn open_windows(cx: &App) -> &[OpenWindow] {
    cx.try_global::<MainWindows>()
        .map_or(&[], |windows| &windows.open)
}

/// Lists the windows in the Window menu again, unless macOS keeps the list.
fn update_menu(cx: &mut App) {
    if menus::lists_windows() {
        cx.defer(menus::rebuild);
    }
}

#[must_use]
pub fn most_recent(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindows>()?.by_activity.first().copied()
}

pub fn by_activity(cx: &App) -> Vec<AnyWindowHandle> {
    cx.global::<MainWindows>().by_activity.clone()
}

#[must_use]
pub fn is_drop_target(window: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<MainWindows>().is_some_and(|windows| {
        windows
            .views
            .values()
            .filter_map(WeakEntity::upgrade)
            .any(|view| view.read(cx).drag_target() == Some(window))
    })
}

pub fn drop_on(target: Target, source: &MoveSource, cx: &mut App) {
    let view = cx
        .try_global::<MainWindows>()
        .and_then(|windows| windows.views.get(&target.window.window_id()))
        .and_then(WeakEntity::upgrade);

    let dropped = target.window.update(cx, |_, window, cx| {
        if let Some(view) = view {
            view.update(cx, |view, cx| {
                view.accept_tab(source, target.position, window, cx);
            });
        }
    });

    if dropped.is_err() {
        debug!("The window a tab was dropped on has closed");
    }
}

fn is_unused(cx: &App) -> bool {
    let windows = cx.global::<MainWindows>();
    cx.windows().is_empty()
        && windows.opening.is_empty()
        && windows.in_flight == 0
        && !windows.server.as_ref().is_some_and(Server::has_pending)
        && !settings::is_opening(cx)
}

/// How many main windows are open, and how many tabs they have in all.
fn open_tabs(cx: &App) -> (usize, usize) {
    let Some(windows) = cx.try_global::<MainWindows>() else {
        return (0, 0);
    };

    let views: Vec<_> = windows
        .views
        .values()
        .filter_map(WeakEntity::upgrade)
        .collect();

    let tabs = views.iter().map(|view| view.read(cx).tab_count()).sum();
    (views.len(), tabs)
}

/// Whether quitting with `tabs` open should ask first.
fn quit_asks(tabs: usize, cx: &App) -> bool {
    if tabs < 2 {
        return false;
    }

    let config = AppState::config(cx);
    config
        .windows
        .confirm_close
        .on_quit(config.startup.session_restore)
}

/// Quits, asking first in the window used last if more than one tab is open
/// and the settings say so.
pub fn quit(cx: &mut App) {
    let (windows, tabs) = open_tabs(cx);
    let asking_in = most_recent(cx).filter(|_| quit_asks(tabs, cx));
    let Some(window) = asking_in else {
        info!("Quitting");
        end(cx);
        return;
    };

    let main_windows = cx.global_mut::<MainWindows>();
    if main_windows.confirming_quit {
        return;
    }

    main_windows.confirming_quit = true;
    info!(windows, tabs, "Asking before quitting");
    let description = match AppState::config(cx).startup.session_restore {
        SessionRestore::PreviousWindows => translate!("quit-description-restored"),
        SessionRestore::EmptyWindow => translate!("quit-description"),
    };

    let asked = window.update(cx, |_, window, cx| {
        window.activate_window();
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .title(translate!("quit-title", { "windows" => windows, "tabs" => tabs }))
                .description(description.clone())
                .ok_text(translate!("quit-confirm"))
                .show_cancel(true)
                .on_ok(|_, _, cx| {
                    info!("Quitting, as confirmed");
                    end(cx);
                    true
                })
                .on_close(|_, _, cx| cx.global_mut::<MainWindows>().confirming_quit = false)
        });
    });

    if let Err(err) = asked {
        warn!(
            error = error_field(&*err),
            "Couldn't ask before quitting; quitting"
        );

        end(cx);
    }
}

/// Whether the application stays open with no windows, as macOS
/// applications can. It reopens one from the Dock.
fn keeps_running(cx: &App) -> bool {
    cfg!(target_os = "macos") && AppState::config(cx).windows.keep_running.is_on()
}

/// Whether closing the one window left quits the application, as it does
/// unless the settings keep it running.
#[must_use]
pub fn closing_quits(cx: &App) -> bool {
    cx.windows().len() == 1
        && cx.try_global::<MainWindows>().is_none_or(|windows| {
            windows.opening.is_empty()
                && windows.in_flight == 0
                && !windows.server.as_ref().is_some_and(Server::has_pending)
        })
        && !settings::is_opening(cx)
        && !keeps_running(cx)
}

/// Quits if nothing is open any more, unless the settings keep the
/// application running. GPUI can do this itself, but it doesn't know about
/// windows that are still being opened, or files handed on.
pub fn quit_if_unused(cx: &App) {
    if is_unused(cx) && !keeps_running(cx) {
        info!("No window is open or being opened; quitting");
        end(cx);
    }
}

/// Ends the application without asking. The server is marked as shutting
/// down in the same turn, as GPUI quits only in a later one: a request
/// answered in between would have its files disappear with the process.
fn end(cx: &App) {
    if let Some(server) = cx
        .try_global::<MainWindows>()
        .and_then(|windows| windows.server.as_ref())
    {
        server.shut_down();
    }

    cx.quit();
}

/// Notes that this process is the server, and serves its requests.
pub fn set_server(server: Server, cx: &mut App) {
    cx.default_global::<MainWindows>().server = Some(server);
}

/// Notes a request received from a client, until [`request_done`].
pub fn request_received(cx: &mut App) {
    cx.global_mut::<MainWindows>().in_flight += 1;
}

/// A request has been carried out or refused. A server that has never had a
/// window quits if it gets nothing to do for a while.
pub fn request_done(cx: &mut App) {
    let windows = cx.global_mut::<MainWindows>();
    windows.in_flight = windows.in_flight.saturating_sub(1);
    quit_if_idle_later(cx);
}

/// Quits after [`watch_tower_ipc::limits::IDLE`] if nothing is open then, so
/// that a server whose client went away leaves nothing behind. A server that
/// never opened its windows quits even if the settings keep the application
/// running, as nobody opened it.
pub fn quit_if_idle_later(cx: &App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(watch_tower_ipc::limits::IDLE)
            .await;

        cx.update(|cx| {
            if !cx.global::<MainWindows>().started && is_unused(cx) {
                info!("Started for a client that never came; quitting");
                end(cx);
            } else {
                quit_if_unused(cx);
            }
        });
    })
    .detach();
}

#[derive(Debug)]
enum Content {
    Files(StartupFiles),
    /// A window with the tabs and the search it had, and files to open in it
    /// after them.
    Saved(Box<SavedWindow>, Option<StartupFiles>),
    Moved(MovedTab),
}

/// Opens `files` in one new window, without the windows of the last run,
/// which belong to the running Watch Tower and stay saved as it left them.
pub fn open_standalone(files: StartupFiles, cx: &mut App) {
    cx.default_global::<MainWindows>().started = true;
    SessionStore::global(cx).update(cx, |session, _| session.leave_windows_to_server());
    open(files, cx);
}

/// Takes the windows of the last run that the application starts with: none
/// if the settings ask for an empty window. Removes missing recent files
/// first if the settings say so.
fn startup_windows(cx: &mut App) -> Vec<SavedWindow> {
    match AppState::config(cx).recent_files.missing {
        MissingRecentFiles::Keep => {}
        MissingRecentFiles::RemoveOnStartup => SessionStore::remove_missing_recent(cx),
    }

    let saved = SessionStore::global(cx).update(cx, |session, _| session.take_windows());
    match AppState::config(cx).startup.session_restore {
        SessionRestore::PreviousWindows => saved,
        SessionRestore::EmptyWindow => {
            if !saved.is_empty() {
                info!(
                    windows = saved.len(),
                    "Not restoring the windows of the last run, as set"
                );
            }

            Vec::new()
        }
    }
}

/// Opens the windows that were open when the application last quit, with
/// `files`, and the requests in `pending`, in the one used last.
fn restore(saved: Vec<SavedWindow>, mut files: Option<StartupFiles>, mut pending: Vec<Pending>, cx: &mut App) {
    info!(
        windows = saved.len(),
        "Restoring the windows of the last run"
    );

    let last = saved.len().saturating_sub(1);
    for (ix, window) in saved.into_iter().enumerate() {
        let placement = match window.geometry.clone() {
            Some(geometry) => saved_placement(geometry, window.display.as_deref(), cx),
            None => placement(cx),
        };

        // The last one was in front; files and a request that started this
        // go to it.
        let (files, joins) = if ix == last {
            (files.take(), std::mem::take(&mut pending))
        } else {
            (None, Vec::new())
        };

        open_at(
            placement,
            Content::Saved(Box::new(window), files),
            joins,
            cx,
        );
    }
}

/// Opens a window when the application is asked to come back with none open,
/// as macOS does when its Dock icon is clicked.
pub fn reopen(cx: &mut App) {
    let none_open = cx
        .try_global::<MainWindows>()
        .is_some_and(|windows| windows.open.is_empty() && windows.opening.is_empty());

    if none_open {
        info!("Reopening a window");
        let files = StartupFiles::new(Vec::new(), cx);
        open(files, cx);
    }
}

/// Opens files that a client sent: in the current window, in a window being
/// opened, or in a new one if the request asks for it, the settings say so or
/// it has no files. One with too many files opens none, and only shows a
/// notice there. The first request is the application's start: the
/// windows of the last run come back as the settings say, and its files go
/// to the one used last or to a window of their own.
///
/// Call this in the turn that started the request, so that the window can't
/// change in between.
pub fn open_for_client(files: Vec<ResolvedFile>, request: ActiveRequest, cx: &mut App) {
    let windows = cx.default_global::<MainWindows>();
    let first = !std::mem::replace(&mut windows.started, true) && windows.open.is_empty();
    let too_many_files = request.too_many_files;
    let in_new_tab = !request.new_window && AppState::config(cx).windows.open_files_in == OpenFilesIn::NewTab;
    if first {
        let saved = startup_windows(cx);
        if !saved.is_empty() {
            // A client that waits for its window to close, or asks for a new
            // one, gets one of its own.
            let joins_last = !request.wait_until_closed && !request.new_window && (files.is_empty() || in_new_tab);
            if joins_last {
                restore(saved, None, vec![(files, request)], cx);
            } else {
                restore(saved, None, Vec::new(), cx);
                let placement = placement(cx);
                open_at(
                    placement,
                    Content::Saved(Box::default(), None),
                    vec![(files, request)],
                    cx,
                );
            }

            return;
        }
    }

    if too_many_files.is_some() || (!request.new_window && !files.is_empty()) {
        let target = most_recent(cx).and_then(|handle| {
            let view = cx
                .global::<MainWindows>()
                .views
                .get(&handle.window_id())?
                .clone();

            Some((handle, view))
        });

        // As with files dropped on a window, a window without tabs takes them
        // even when they are set to open in a window of their own.
        let target = target.filter(|(_, view)| {
            in_new_tab
                || too_many_files.is_some()
                || view
                    .upgrade()
                    .is_some_and(|view| view.read(cx).tab_count() == 0)
        });

        if let Some((handle, view)) = target {
            let opened = handle.update(cx, |_, window, cx| {
                if let Some(count) = too_many_files {
                    show_too_many_files(count, window, cx);
                }

                view.update(cx, |this, cx| this.open_resolved_files(files, window, cx))
            });

            if let Ok(Ok(tabs)) = opened {
                let token = request.activation_token.clone();
                add_waiter(handle.window_id(), tabs, request.opened(), cx);
                raise(handle, token, cx);
            } else {
                request.window_failed("the window closed");
            }

            return;
        }

        let joins = cx
            .global::<MainWindows>()
            .opening
            .iter()
            .rev()
            .map(|(_, joins)| Rc::clone(joins))
            .find(|joins| joins.borrow().is_some());

        if (in_new_tab || too_many_files.is_some())
            && let Some(joins) = joins
            && let Some(waiting) = joins.borrow_mut().as_mut()
        {
            debug!("Joining a window being opened");
            waiting.push((files, request));
            return;
        }
    }

    let placement = placement(cx);
    open_at(
        placement,
        Content::Saved(Box::default(), None),
        vec![(files, request)],
        cx,
    );
}

pub fn show_too_many_files(count: usize, window: &mut Window, cx: &mut App) {
    info!(count, "Showing that the folders have too many files");
    Notice::warning(translate!("folder-too-many-files", { "count" => count, "limit" => MAX_FOLDER_FILES }))
        .with_title(translate!("folder-too-many-files-title"))
        .with_timeout(NoticeTimeout::After(TOO_MANY_FILES_TIMEOUT))
        .show(window, cx);
}

/// Keeps the guard of a client that waits until `tabs` are closed, or, if
/// there are none, until the window is.
fn add_waiter(window: WindowId, tabs: Vec<EntityId>, guard: WaitGuard, cx: &mut App) {
    if !guard.is_waited_on() {
        return;
    }

    debug!(tabs = tabs.len(), "A client waits for its tabs to close");
    let waits_for = if tabs.is_empty() {
        WaitsFor::Window(window)
    } else {
        WaitsFor::Tabs(tabs.into_iter().map(|tab| (window, tab)).collect())
    };

    cx.global_mut::<MainWindows>().waiters.push(Waiter {
        waits_for,
        _guard: guard,
    });
}

/// Notes which tabs `window` still has. A client whose tabs are all closed is
/// told so.
pub fn tabs_changed(window: WindowId, open: &HashSet<EntityId>, cx: &mut App) {
    if !cx.has_global::<MainWindows>() {
        return;
    }

    cx.global_mut::<MainWindows>().waiters.retain_mut(|waiter| {
        let waits = waiter.waits_for.tabs_changed(window, open);
        if !waits {
            debug!("The tabs a client waited for are closed");
        }

        waits
    });
}

/// Has the clients that wait for the tab `from` wait for `to`, which took its
/// place. This must come before `from`'s window reports it closed.
pub fn tab_moved(from: WindowTab, to: WindowTab, cx: &mut App) {
    for waiter in &mut cx.default_global::<MainWindows>().waiters {
        waiter.waits_for.tab_moved(from, to);
    }
}

/// Brings a window to the front for files a client sent. The system may
/// keep it in the background; it then asks for attention instead. On Wayland
/// only the client's activation token, if it has one, lets it come forward.
fn raise(handle: AnyWindowHandle, token: Option<String>, cx: &mut App) {
    cx.activate(true);
    single_window::bring_to_front(Some(handle), cx);
    if let Some(token) = token {
        let activated = handle.update(cx, |_, window, _| {
            watch_tower_platform::activate_with_token(window, &token)
        });

        match activated {
            Ok(Ok(true)) => debug!("Asked the compositor to activate the window"),
            Ok(Ok(false)) => trace!("The activation token isn't used here"),
            Ok(Err(err)) => warn!(
                error = error_field(&err),
                "Couldn't activate the window with the token"
            ),
            Err(_) => trace!("The window closed before it could be activated"),
        }
    }

    cx.spawn(async move |cx| {
        cx.background_executor().timer(ATTENTION_DELAY).await;
        cx.update(|cx| {
            let asked = handle.update(cx, |_, window, _| {
                if !window.is_window_active() {
                    debug!("The window stayed in the background; asking for attention");
                    window.request_attention();
                }
            });

            if asked.is_err() {
                trace!("The window closed before it could ask for attention");
            }
        });
    })
    .detach();
}

/// Adds the tabs of the requests that waited for a window being opened, and
/// tells their clients. Runs before the window first appears.
fn finish_requests(pending: Vec<Pending>, window: &Window, cx: &mut Context<WatchTower>) {
    if pending.is_empty() {
        return;
    }

    cx.defer_in(window, move |this, window, cx| {
        let handle = window.window_handle();
        // A token is used once, so the newest request's is the one to use.
        let mut token = None;
        for (files, request) in pending {
            let tabs = this.open_resolved_files(files, window, cx);
            if let Some(count) = request.too_many_files {
                show_too_many_files(count, window, cx);
            }

            token = request.activation_token.clone().or(token);
            add_waiter(handle.window_id(), tabs, request.opened(), cx);
        }

        cx.defer(move |cx| raise(handle, token, cx));
    });
}

/// Opens a new main window with `files` in tabs.
///
/// This must not use `App::defer`: GPUI runs the startup code outside of an
/// update, so the call would wait, with no window, until some event arrives.
/// A window's own action must defer this itself, as the new window is placed
/// next to that one, which can't be read while it handles the action.
pub fn open(files: StartupFiles, cx: &mut App) {
    let placement = placement(cx);
    open_at(placement, Content::Files(files), Vec::new(), cx);
}

pub fn open_moved(tab: MovedTab, released: Option<Released>, cx: &mut App) {
    mark_active(tab.source().window(), cx);
    let placement = released
        .and_then(|released| released_placement(released, cx))
        .unwrap_or_else(|| placement(cx));

    open_at(placement, Content::Moved(tab), Vec::new(), cx);
}

type OpenedWindow = gpui_kit::Result<(AnyWindowHandle, Entity<WatchTower>)>;

fn open_window(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<WatchTower> + 'static,
) -> Task<OpenedWindow> {
    #[cfg(test)]
    if cx.global::<MainWindows>().fails_to_open {
        return Task::ready(Err(
            std::io::Error::other("no window, as the test asked").into()
        ));
    }

    gpui_kit::open_window(options, cx, build)
}

fn open_at(Placement { bounds, display }: Placement, content: Content, pending: Vec<Pending>, cx: &mut App) {
    let windows = cx.global_mut::<MainWindows>();
    windows.last_opening += 1;
    let opening_id = windows.last_opening;
    let joins: Joins = Rc::new(RefCell::new(Some(pending)));
    windows.opening.push((opening_id, Rc::clone(&joins)));
    let joined = Rc::clone(&joins);
    debug!(?bounds, "Opening a main window");
    let saved = SavedWindow {
        display: display
            .and_then(|id| cx.find_display(id))
            .and_then(|display| display_uuid(&*display)),
        geometry: Some(WindowGeometry {
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
            ..WindowGeometry::from(bounds.get_bounds())
        }),
        ..match &content {
            Content::Files(_) | Content::Moved(_) => SavedWindow::default(),
            Content::Saved(window, _) => SavedWindow::clone(window),
        }
    };

    let key = SessionStore::global(cx).update(cx, |session, cx| session.add_window(saved, cx));
    // macOS animates maximizing a window that is on screen, which takes about
    // a third of a second. A hidden one changes size at once, so show it after.
    let show_after_maximizing = cfg!(target_os = "macos") && matches!(bounds, WindowBounds::Maximized(_));
    let options = WindowOptions {
        show: !show_after_maximizing,
        window_bounds: Some(bounds),
        display_id: display,
        window_min_size: Some(WINDOW_MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some(translate!("app-title").into()),
            appears_transparent: TAB_STRIP_IS_TITLE_BAR,
            traffic_light_position: TAB_STRIP_IS_TITLE_BAR.then_some(TRAFFIC_LIGHT_POSITION),
        }),
        app_owns_titlebar_drag: TAB_STRIP_IS_TITLE_BAR,
        app_id: Some(app_icon::APP_ID.to_owned()),
        icon: app_icon::window_icon(),
        ..Default::default()
    };

    let moved_from = match &content {
        Content::Moved(tab) => Some(tab.source().clone()),
        Content::Files(_) | Content::Saved(..) => None,
    };

    let opening = open_window(options, cx, move |window, cx| {
        if show_after_maximizing {
            // GPUI has already queued the maximizing, and this is queued behind it.
            window.activate_window();
        }

        // From now on, requests no longer join this window but find it open.
        let pending = joined.borrow_mut().take().unwrap_or_default();
        cx.new(|cx| {
            let watch_tower = WatchTower::new(key, window, cx);
            match content {
                Content::Files(files) => WatchTower::open_startup_files(files, window, cx),
                Content::Moved(tab) => WatchTower::take_tab(tab, window, cx),
                Content::Saved(saved, files) => {
                    // Both are deferred, so the files open after the tabs.
                    if let Some(layout) = saved.layout {
                        WatchTower::restore_layout(layout, saved.all_files, window, cx);
                    }

                    if let Some(files) = files {
                        WatchTower::open_startup_files(files, window, cx);
                    }
                }
            }

            finish_requests(pending, window, cx);
            watch_tower
        })
    });

    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            cx.global_mut::<MainWindows>()
                .opening
                .retain(|(id, _)| *id != opening_id);

            if result.is_ok() {
                info!(window = %key, "Opened a window");
            }

            if let Err(err) = &result {
                error!(error = error_field(&**err), "Couldn't open a main window");
                for (_, request) in joins.borrow_mut().take().unwrap_or_default() {
                    request.window_failed("the window couldn't be opened");
                }

                SessionStore::global(cx).update(cx, |session, cx| session.remove_window(key, cx));
                if let Some(source) = moved_from {
                    source.move_failed(cx);
                }

                if is_unused(cx) && cx.global::<MainWindows>().server.is_none() {
                    // Without a window there is nothing to show the error in, and on
                    // macOS quitting doesn't return to `main`, so report it and exit.
                    eprintln!("Watch Tower couldn't open its window: {err:#}");
                    watch_tower_config::finish_logging();
                    std::process::exit(1);
                }
            }

            quit_if_unused(cx);
        });
    })
    .detach();
}

struct RecentWindow {
    bounds: Bounds<Pixels>,
    display: Option<Rc<dyn PlatformDisplay>>,
}

fn recent_window(cx: &mut App) -> Option<RecentWindow> {
    let saved = SessionStore::global(cx).read(cx).state().window.clone();
    most_recent(cx)?
        .update(cx, |_, window, cx| {
            // A maximized window's own bounds fill the screen. The saved
            // ones are those it had before.
            let bounds = match saved {
                Some(saved) if window.is_maximized() => saved.bounds(),
                _ => window.window_bounds().get_bounds(),
            };

            RecentWindow {
                bounds,
                display: window.display(cx),
            }
        })
        .ok()
}

/// The first window goes where the last one was when the application was used
/// before, and any other goes next to the most recently active one.
fn placement(cx: &mut App) -> Placement {
    if let Some(RecentWindow { bounds, display }) = recent_window(cx) {
        let visible = display.as_ref().map(|display| display.visible_bounds());
        return Placement {
            bounds: WindowBounds::Windowed(cascaded(bounds, visible)),
            display: display.map(|display| display.id()),
        };
    }

    let saved = SessionStore::global(cx).read(cx).state().window.clone();
    let bounds = match saved {
        Some(saved) if saved.maximized => WindowBounds::Maximized(saved.bounds()),
        Some(saved) => WindowBounds::Windowed(WindowGeometry::bounds(saved)),
        None => WindowBounds::Windowed(default_window_bounds(None, cx)),
    };

    Placement {
        bounds,
        display: None,
    }
}

fn released_placement(released: Released, cx: &mut App) -> Option<Placement> {
    let RecentWindow { bounds, display } = recent_window(cx)?;
    let origin = released.pointer - released.offset - FIRST_TAB;
    let bounds = Bounds::new(origin, bounds.size);
    if cfg!(target_os = "macos") {
        let own = Screen::of(&*display?);
        Some(placed_from_display(bounds, released.pointer, own))
    } else {
        let screens: Vec<Screen> = cx
            .displays()
            .iter()
            .map(|display| Screen::of(&**display))
            .collect();

        placed_among_displays(bounds, released.pointer, &screens)
    }
}

/// On macOS, positions are relative to the window's display, and GPUI doesn't
/// tell where the others are. The same offset leads to the right place on
/// them, but their edges aren't known.
fn placed_from_display(bounds: Bounds<Pixels>, pointer: Point<Pixels>, own: Screen) -> Placement {
    let bounds = if own.bounds.contains(&pointer) {
        kept_inside(bounds, own.visible)
    } else {
        bounds
    };

    Placement {
        bounds: WindowBounds::Windowed(bounds),
        display: Some(own.id),
    }
}

fn placed_among_displays(bounds: Bounds<Pixels>, pointer: Point<Pixels>, screens: &[Screen]) -> Option<Placement> {
    let screen = screens
        .iter()
        .find(|screen| screen.bounds.contains(&pointer))?;

    Some(Placement {
        bounds: WindowBounds::Windowed(kept_inside(bounds, screen.visible)),
        display: Some(screen.id),
    })
}

fn kept_inside(bounds: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = bounds.size.min(&visible.size);
    let last = visible.bottom_right() - point(size.width, size.height);
    Bounds::new(bounds.origin.clamp(&visible.origin, &last), size)
}

#[must_use]
pub fn display_uuid(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|uuid| uuid.to_string())
}

/// Where a window was in the last run. If its display is gone, it opens in the
/// usual place, as its position may not be on any screen.
fn saved_placement(geometry: WindowGeometry, display: Option<&str>, cx: &App) -> Placement {
    let found = cx
        .displays()
        .into_iter()
        .find(|found| display.is_some() && display_uuid(&**found).as_deref() == display);

    let maximized = geometry.maximized;
    let bounds = if display.is_some() && found.is_none() {
        default_window_bounds(None, cx)
    } else {
        geometry.bounds()
    };

    Placement {
        bounds: if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        },
        display: found.map(|display| display.id()),
    }
}

/// `bounds` moved down and to the right. A window that would then leave the
/// screen starts again at its top-left corner.
fn cascaded(bounds: Bounds<Pixels>, visible: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let moved = Bounds::new(
        bounds.origin + point(CASCADE_OFFSET, CASCADE_OFFSET),
        bounds.size,
    );

    let Some(visible) = visible else {
        return moved;
    };

    let size = moved.size.min(&visible.size);
    let fits = moved.right() <= visible.right() && moved.bottom() <= visible.bottom();
    Bounds::new(if fits { moved.origin } else { visible.origin }, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::actions::{ActivateWindow, CloseWindow, NewWindow, register_global_actions};
    use crate::search::pane::{SavedResults, SavedSearch};
    use crate::session::file_session_panel::{FileSessionPanel, SavedTab};
    use crate::state::Changed;
    use crate::test_support::settle;
    use gpui_kit::{TestAppContext, size};
    use std::path::{Path, PathBuf};
    use watch_tower_config::{ConfirmClose, MatchOptions, Toggle};
    use watch_tower_tail::{EncodingChoice, LegacyEncoding, TextEncoding};

    fn start(state_dir: &Path, cx: &TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(state_dir));
            SessionStore::init_in(state_dir.to_path_buf(), cx);
            init(cx);
            register_global_actions(cx);
        });
    }

    fn open_with(files: Vec<PathBuf>, cx: &TestAppContext) -> AnyWindowHandle {
        cx.update(|cx| {
            let files = StartupFiles::new(files, cx);
            open(files, cx);
        });

        cx.run_until_parked();
        cx.update(|cx| most_recent(cx)).expect("a window opened")
    }

    fn activate(window: AnyWindowHandle, cx: &mut TestAppContext) {
        window
            .update(cx, |_, window, _| window.activate_window())
            .expect("the window is open");

        cx.run_until_parked();
    }

    fn close(window: AnyWindowHandle, cx: &mut TestAppContext) {
        window
            .update(cx, |_, window, _| window.remove_window())
            .expect("the window is open");

        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_window_opens_at_startup_without_waiting_for_an_event(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        {
            // As at startup, not in `cx.update`, which runs deferred calls.
            let mut app = cx.app.borrow_mut();
            let files = StartupFiles::new(Vec::new(), &app);
            open(files, &mut app);
        }

        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn the_last_active_window_is_the_most_recent(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        let first = open_with(Vec::new(), cx);
        let second = open_with(Vec::new(), cx);
        assert_ne!(first, second);
        assert_eq!(cx.windows().len(), 2);

        activate(first, cx);
        assert_eq!(cx.update(|cx| most_recent(cx)), Some(first));
        activate(second, cx);
        assert_eq!(cx.update(|cx| most_recent(cx)), Some(second));
        let listed = |cx: &TestAppContext| -> Vec<AnyWindowHandle> {
            cx.update(|cx| {
                open_windows(cx)
                    .iter()
                    .map(|window| window.handle)
                    .collect()
            })
        };

        assert_eq!(listed(cx), [first, second], "the list keeps its order");

        cx.dispatch_action(second, ActivateWindow { window: first });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| most_recent(cx)), Some(first));
        close(second, cx);
        assert_eq!(cx.update(|cx| most_recent(cx)), Some(first));
        assert_eq!(listed(cx), [first]);
    }

    #[gpui_kit::test]
    fn the_application_is_used_until_its_last_window_closes(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        let first = open_with(Vec::new(), cx);
        let second = open_with(Vec::new(), cx);
        close(first, cx);
        assert!(!cx.update(|cx| is_unused(cx)), "one window is left");

        cx.update(|cx| {
            let files = StartupFiles::new(Vec::new(), cx);
            open(files, cx);
            second
                .update(cx, |_, window, _| window.remove_window())
                .expect("the window is open");

            assert!(!is_unused(cx), "a window is being opened");
        });

        cx.run_until_parked();
        assert!(!cx.update(|cx| is_unused(cx)));

        let third = cx.update(|cx| most_recent(cx)).expect("a window opened");
        close(third, cx);
        assert!(cx.update(|cx| is_unused(cx)));
        assert_eq!(cx.update(|cx| most_recent(cx)), None);
    }

    #[gpui_kit::test]
    fn settings_is_no_main_window_but_keeps_the_application_open(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        let main = open_with(Vec::new(), cx);
        cx.update(settings::open_window);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        assert_eq!(cx.update(|cx| most_recent(cx)), Some(main));

        close(main, cx);
        assert!(!cx.update(|cx| is_unused(cx)), "Settings is open");
        assert_eq!(cx.update(|cx| most_recent(cx)), None);
    }

    #[gpui_kit::test]
    fn the_commands_open_a_window_and_close_the_active_one(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        let first = open_with(Vec::new(), cx);
        activate(first, cx);
        cx.dispatch_action(first, NewWindow);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        activate(first, cx);
        cx.dispatch_action(first, CloseWindow);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        assert!(!cx.windows().contains(&first));
    }

    #[gpui_kit::test]
    fn windows_share_one_session(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let logs = ["a.log", "b.log"].map(|name| tmp.path().join(name));
        for log in &logs {
            std::fs::write(log, "one\n").expect("write the log");
        }

        // Files are watched from threads of their own.
        cx.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, cx);
        open_with(vec![logs[0].clone()], cx);
        open_with(vec![logs[1].clone()], cx);

        let expected = [logs[1].clone(), logs[0].clone()];
        let recent = cx.update(|cx| {
            SessionStore::global(cx)
                .read(cx)
                .state()
                .recent_files
                .clone()
        });

        assert_eq!(recent, expected);
        let titles: Vec<String> = cx.update(|cx| {
            open_windows(cx)
                .iter()
                .map(|window| window.title.clone())
                .collect()
        });

        assert_eq!(titles.len(), 2);
        assert!(titles[0].contains("a.log"), "{titles:?}");
        assert!(titles[1].contains("b.log"), "{titles:?}");
        let saved = crate::session_state::SessionState::load_from(&state_dir);
        assert_eq!(
            saved.recent_files, expected,
            "neither window's file is lost"
        );
    }

    fn restart(state_dir: &Path, files: Vec<PathBuf>, cx: &TestAppContext) {
        restart_with(state_dir, files, |_| {}, cx);
    }

    /// Starts again from what `state_dir` saved, with settings changed by
    /// `configure`.
    fn restart_with(
        state_dir: &Path,
        files: Vec<PathBuf>,
        configure: impl FnOnce(&mut watch_tower_config::Config),
        cx: &TestAppContext,
    ) {
        cx.executor().allow_parking();
        start(state_dir, cx);
        cx.update(|cx| AppState::update(cx, Changed::empty(), configure));
        let endpoint = handed_on::serve();
        handed_on::send(files, false, &endpoint, cx);
        cx.run_until_parked();
    }

    fn titles(cx: &TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            open_windows(cx)
                .iter()
                .map(|window| window.title.clone())
                .collect()
        })
    }

    fn logs<const N: usize>(dir: &Path, names: [&str; N]) -> [PathBuf; N] {
        names.map(|name| {
            let log = dir.join(name);
            std::fs::write(&log, "one\n").expect("write the log");
            log
        })
    }

    #[gpui_kit::test]
    fn open_windows_are_restored_and_closed_ones_are_not(first: &mut TestAppContext, second: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c, d] = logs(tmp.path(), ["a.log", "b.log", "c.log", "d.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        let tabs = open_with(vec![a.clone(), b, c], first);
        let closed = open_with(vec![d], first);
        let empty = open_with(Vec::new(), first);
        close(closed, first);
        first.dispatch_action(tabs, crate::commands::actions::ActivateTab2);
        activate(empty, first);
        activate(tabs, first);
        let recent = crate::session_state::SessionState::load_from(&state_dir).recent_files;

        first.update(App::shutdown);
        restart(&state_dir, Vec::new(), second);
        let titles = titles(second);
        assert_eq!(titles.len(), 2, "{titles:?}");
        assert!(!titles[0].contains(".log"), "{titles:?}");
        assert!(
            titles[1].contains("b.log"),
            "the same tab is shown: {titles:?}"
        );

        second.update(|cx| {
            let session = SessionStore::global(cx).read(cx).state();
            assert_eq!(
                session.recent_files, recent,
                "restoring a file isn't using it"
            );

            let layout = session.windows[1].layout.as_ref().expect("it has tabs");
            let tabs = &layout.center.children[0];
            assert_eq!(tabs.children.len(), 3);
            assert_eq!(tabs.info.active_index(), Some(1));
        });

        let window = second.update(|cx| most_recent(cx)).expect("restored");
        second.dispatch_action(window, crate::commands::actions::OpenRecentFile { path: a });
        second.run_until_parked();
        second.update(|cx| {
            let session = SessionStore::global(cx).read(cx).state();
            let layout = session.windows[1].layout.as_ref().expect("it has tabs");
            assert_eq!(layout.center.children[0].children.len(), 3);
            assert_eq!(layout.center.children[0].info.active_index(), Some(0));
        });
    }

    #[cfg(unix)]
    #[gpui_kit::test]
    fn a_tab_whose_path_is_not_unicode_is_restored(first: &TestAppContext, second: &TestAppContext) {
        use gpui_kit::component::dock::PanelInfo;
        use std::os::unix::ffi::OsStrExt as _;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let file = tmp.path().join(std::ffi::OsStr::from_bytes(b"\xe9.log"));
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![file.clone()], first);
        restart(&state_dir, Vec::new(), second);
        second.update(|cx| {
            let session = SessionStore::global(cx).read(cx).state();
            assert_eq!(session.recent_files, std::slice::from_ref(&file));
            let layout = session.windows[0].layout.as_ref().expect("it has tabs");
            let tab = &layout.center.children[0].children[0];
            let PanelInfo::Panel(info) = &tab.info else {
                panic!("the tab has a file: {tab:?}");
            };

            assert_eq!(
                info["path"].as_str(),
                Some(watch_tower_ipc::to_text(&file).as_str())
            );
        });
    }

    #[gpui_kit::test]
    fn an_empty_window_opens_after_all_were_closed(first: &mut TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        for file in [a, b] {
            open_with(vec![file], first);
        }

        for window in first.windows() {
            close(window, first);
        }

        restart(&state_dir, Vec::new(), second);
        let titles = titles(second);
        assert_eq!(titles.len(), 1);
        assert!(!titles[0].contains(".log"), "{titles:?}");
    }

    #[gpui_kit::test]
    fn an_empty_window_opens_instead_of_the_saved_ones_when_set(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        open_with(vec![b], first);
        let recent = crate::session_state::SessionState::load_from(&state_dir).recent_files;

        first.update(App::shutdown);
        restart_with(
            &state_dir,
            Vec::new(),
            |config| config.startup.session_restore = SessionRestore::EmptyWindow,
            second,
        );

        let titles = titles(second);
        assert_eq!(titles.len(), 1, "{titles:?}");
        assert!(!titles[0].contains(".log"), "{titles:?}");
        let saved = crate::session_state::SessionState::load_from(&state_dir);
        assert_eq!(saved.windows.len(), 1, "the others are forgotten");
        assert_eq!(saved.recent_files, recent, "the recent files are kept");
    }

    #[gpui_kit::test]
    fn files_on_the_command_line_open_in_the_window_used_last(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        open_with(vec![b], first);
        restart(&state_dir, vec![c], second);
        let titles = titles(second);
        assert_eq!(titles.len(), 2, "{titles:?}");
        assert!(titles[0].contains("a.log"), "{titles:?}");
        assert!(titles[1].contains("c.log"), "{titles:?}");
        let window = second.update(|cx| most_recent(cx)).expect("restored");
        assert_eq!(tab_count(window, second), 2, "b.log and c.log");
    }

    #[gpui_kit::test]
    fn files_on_the_command_line_open_in_a_new_window_when_set(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        open_with(vec![b], first);
        restart_with(
            &state_dir,
            vec![c],
            |config| config.windows.open_files_in = OpenFilesIn::NewWindow,
            second,
        );

        let titles = titles(second);
        assert_eq!(titles.len(), 3, "{titles:?}");
        assert!(titles[2].contains("c.log"), "{titles:?}");
        let saved = crate::session_state::SessionState::load_from(&state_dir);
        assert_eq!(saved.windows.len(), 3);
    }

    #[gpui_kit::test]
    fn files_on_the_command_line_replace_an_empty_start(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        restart_with(
            &state_dir,
            vec![b],
            |config| config.startup.session_restore = SessionRestore::EmptyWindow,
            second,
        );

        let titles = titles(second);
        assert_eq!(titles.len(), 1, "{titles:?}");
        assert!(titles[0].contains("b.log"), "{titles:?}");
    }

    fn view(window: AnyWindowHandle, cx: &TestAppContext) -> Entity<WatchTower> {
        cx.update(|cx| {
            cx.global::<MainWindows>().views[&window.window_id()]
                .upgrade()
                .expect("the window is open")
        })
    }

    fn tab_count(window: AnyWindowHandle, cx: &TestAppContext) -> usize {
        view(window, cx).read_with(cx, |view, _| view.sessions().len())
    }

    fn first_tab(window: AnyWindowHandle, cx: &TestAppContext) -> Entity<FileSessionPanel> {
        view(window, cx).read_with(cx, |view, _| view.sessions()[0].clone())
    }

    const WESTERN: EncodingChoice = EncodingChoice::Use(TextEncoding::Legacy(LegacyEncoding::ALL[2]));

    fn searched_tab() -> SavedTab {
        SavedTab {
            encoding: Some("windows-1252".to_owned()),
            search_visible: false,
            search_set_aside: true,
            follow_tail: false,
            search: SavedSearch {
                query: "error".to_owned(),
                options: MatchOptions {
                    is_regex: Toggle::On,
                    case_sensitive: Toggle::On,
                },
                results: SavedResults::Live,
            },
        }
    }

    fn search_and_restart(restore_search: bool, first: &mut TestAppContext, second: &TestAppContext) -> SavedTab {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a] = logs(tmp.path(), ["a.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        let window = open_with(vec![a], first);
        let tab = first_tab(window, first);
        window
            .update(first, |_, window, cx| {
                tab.update(cx, |tab, cx| {
                    tab.restore(searched_tab(), window, cx);
                    tab.buffer()
                        .update(cx, |buffer, cx| buffer.set_encoding(WESTERN, cx));
                });
            })
            .expect("the window is open");

        first.run_until_parked();
        first.update(App::shutdown);

        restart_with(
            &state_dir,
            Vec::new(),
            |config| config.startup.restore_search = restore_search.into(),
            second,
        );

        let window = second.update(|cx| most_recent(cx)).expect("restored");
        let tab = first_tab(window, second);
        second.update(|cx| tab.read(cx).saved(cx))
    }

    #[gpui_kit::test]
    fn restored_tabs_get_back_their_search(first: &mut TestAppContext, second: &TestAppContext) {
        assert_eq!(search_and_restart(true, first, second), searched_tab());
    }

    #[gpui_kit::test]
    fn restored_tabs_start_a_new_search_when_set(first: &mut TestAppContext, second: &TestAppContext) {
        let restored = search_and_restart(false, first, second);
        assert_eq!(restored.search, SavedSearch::default());
        assert!(restored.search_visible);
        assert_eq!(
            restored.encoding,
            searched_tab().encoding,
            "the encoding isn't part of the search"
        );
    }

    #[gpui_kit::test]
    fn a_window_saved_with_a_split_opens_with_one_strip(first: &mut TestAppContext, second: &TestAppContext) {
        use gpui_kit::component::Placement as Side;
        use gpui_kit::test::TestWindowExt as _;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let files = logs(tmp.path(), ["a.log", "b.log", "c.log", "d.log", "e.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        let window = open_with(files.to_vec(), first);
        let app = view(window, first);
        first.dispatch_action(window, crate::commands::actions::ActivateTab2);
        first.run_until_parked();
        for (ix, side) in [(4, Side::Right), (3, Side::Bottom)] {
            window
                .update(first, |_, window, cx| {
                    app.update(cx, |app, cx| app.split_off(ix, side, window, cx));
                })
                .expect("the window is open");

            first.run_until_parked();
        }

        let saved = app.read_with(first, WatchTower::file_names_by_group);
        assert_eq!(saved.len(), 3, "{saved:?}");
        first.update(App::shutdown);

        restart(&state_dir, Vec::new(), second);
        let window = second.update(|cx| most_recent(cx)).expect("restored");
        let restored = view(window, second).read_with(second, WatchTower::file_names_by_group);
        assert_eq!(restored, [saved.concat()]);
        let titles = titles(second);
        assert!(titles[0].contains("b.log"), "{titles:?}");
        let (width, strip) = gpui_kit::VisualTestContext::from_window(window, second).update(|window, cx| {
            window.render_frame(cx);
            let strip = window.find("active-panel").bounds();
            (window.viewport_size().width, strip.size.width)
        });

        assert_eq!(strip, width, "nothing is left of the split");
    }

    /// Searches two files at once, restarts, and checks the search is still
    /// on. Returns its search and how many matches it lists.
    fn search_all_and_restart(
        restore_search: bool,
        first: &mut TestAppContext,
        second: &TestAppContext,
    ) -> (SavedSearch, usize) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let files = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        let window = open_with(files.to_vec(), first);
        activate(window, first);
        first.dispatch_action(window, crate::commands::actions::SearchAllFiles);
        first.run_until_parked();
        let search = view(window, first)
            .read_with(first, |view, _| view.all_files().cloned())
            .expect("the search is open");

        window
            .update(first, |_, window, cx| {
                search.update(cx, |search, cx| search.restore(searched_all(), window, cx));
            })
            .expect("the window is open");

        first.run_until_parked();
        first.update(App::shutdown);

        restart_with(
            &state_dir,
            Vec::new(),
            |config| config.startup.restore_search = restore_search.into(),
            second,
        );

        let window = second.update(|cx| most_recent(cx)).expect("restored");
        assert_eq!(tab_count(window, second), 2, "it isn't a file");
        settle(second);
        let search = view(window, second)
            .read_with(second, |view, _| view.all_files().cloned())
            .expect("the search is back");

        second.update(|cx| {
            let session = SessionStore::global(cx).read(cx).state();
            let layout = session.windows[0].layout.as_ref().expect("it has tabs");
            assert_eq!(layout.center.children.len(), 1, "only the files have tabs");
            let search = search.read(cx);
            (search.saved(cx), search.results_view().read(cx).len())
        })
    }

    fn searched_all() -> SavedSearch {
        SavedSearch {
            query: "o.e".to_owned(),
            options: MatchOptions {
                is_regex: Toggle::On,
                case_sensitive: Toggle::On,
            },
            results: SavedResults::Paused,
        }
    }

    #[gpui_kit::test]
    fn the_search_across_files_is_restored(first: &mut TestAppContext, second: &TestAppContext) {
        let (search, matches) = search_all_and_restart(true, first, second);
        assert_eq!(search, searched_all());
        assert_eq!(matches, 2, "it runs again");
    }

    #[gpui_kit::test]
    fn the_search_across_files_is_restored_empty_when_set(first: &mut TestAppContext, second: &TestAppContext) {
        let (search, matches) = search_all_and_restart(false, first, second);
        assert_eq!(search.query, "");
        assert_eq!(search.options, MatchOptions::default());
        assert_eq!(matches, 0);
    }

    fn all_files_on(window: AnyWindowHandle, cx: &TestAppContext) -> bool {
        view(window, cx).read_with(cx, |view, _| view.all_files().is_some())
    }

    fn own_searches_shown(window: AnyWindowHandle, cx: &TestAppContext) -> Vec<bool> {
        view(window, cx).read_with(cx, |view, cx| {
            view.sessions()
                .iter()
                .map(|session| session.read(cx).shows_search())
                .collect()
        })
    }

    fn search_all_by_default(on: bool, cx: &TestAppContext) {
        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.search.all_files = on.into();
            });
        });
    }

    #[gpui_kit::test]
    fn windows_search_all_files_from_the_start_when_set(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        let before = open_with(vec![a.clone()], cx);
        assert!(!all_files_on(before, cx), "it is off unless set");

        search_all_by_default(true, cx);
        assert!(!all_files_on(before, cx), "an open window stays as it is");
        let window = open_with(vec![a, b], cx);
        assert!(all_files_on(window, cx));
        assert_eq!(own_searches_shown(window, cx), [false, false]);
        let watch_tower = view(window, cx);
        cx.clone()
            .update_window(window, |_, window, cx| {
                watch_tower.update(cx, |_, cx| {
                    WatchTower::open_files(vec![c], window, cx);
                });
            })
            .expect("the window is open");

        cx.run_until_parked();
        assert_eq!(
            own_searches_shown(window, cx),
            [false, false, false],
            "a file opened later leaves its log the room too"
        );

        let empty = open_with(Vec::new(), cx);
        assert!(!all_files_on(empty, cx), "nothing to search");
    }

    /// Restarts with All files `on` and the setting the other way around.
    fn restart_against_the_default(
        on: bool,
        restore_search: bool,
        first: &TestAppContext,
        second: &TestAppContext,
    ) -> (bool, Vec<bool>) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let files = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        search_all_by_default(on, first);
        let window = open_with(files.to_vec(), first);
        assert_eq!(all_files_on(window, first), on);
        first.update(App::shutdown);

        restart_with(
            &state_dir,
            Vec::new(),
            |config| {
                config.search.all_files = (!on).into();
                config.startup.restore_search = restore_search.into();
            },
            second,
        );

        let window = second.update(|cx| most_recent(cx)).expect("restored");
        (
            all_files_on(window, second),
            own_searches_shown(window, second),
        )
    }

    #[gpui_kit::test]
    fn a_restored_window_keeps_all_files_on(first: &TestAppContext, second: &TestAppContext) {
        let restored = restart_against_the_default(true, true, first, second);
        assert_eq!(restored, (true, vec![false, false]));
    }

    #[gpui_kit::test]
    fn a_restored_window_keeps_all_files_on_without_its_search(first: &TestAppContext, second: &TestAppContext) {
        let restored = restart_against_the_default(true, false, first, second);
        assert_eq!(restored, (true, vec![false, false]));
    }

    #[gpui_kit::test]
    fn a_restored_window_keeps_all_files_off(first: &TestAppContext, second: &TestAppContext) {
        let restored = restart_against_the_default(false, true, first, second);
        assert_eq!(restored, (false, vec![true, true]));
    }

    #[gpui_kit::test]
    fn the_recent_files_follow_their_settings(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        let recent = |cx: &TestAppContext| {
            cx.update(|cx| {
                SessionStore::global(cx)
                    .read(cx)
                    .state()
                    .recent_files
                    .clone()
            })
        };

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| config.recent_files.limit = 2);
        });

        for file in [a, b.clone(), c.clone()] {
            open_with(vec![file], cx);
        }

        assert_eq!(recent(cx), vec![c.clone(), b], "only two are kept");

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| config.recent_files.limit = 1);
            SessionStore::global(cx).update(cx, SessionStore::apply_recent_limit);
        });

        assert_eq!(
            recent(cx),
            vec![c.clone()],
            "lowering the limit drops the rest"
        );

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.recent_files.remember = Toggle::Off;
            });

            SessionStore::global(cx).update(cx, SessionStore::apply_recent_limit);
        });

        assert_eq!(
            recent(cx),
            Vec::<PathBuf>::new(),
            "turning them off clears them"
        );

        open_with(vec![c], cx);
        assert_eq!(recent(cx), Vec::<PathBuf>::new(), "and none are added");
    }

    #[gpui_kit::test]
    fn missing_recent_files_are_removed_at_startup_when_set(first: &mut TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        for file in [a.clone(), b.clone()] {
            let window = open_with(vec![file], first);
            close(window, first);
        }

        std::fs::remove_file(&a).expect("delete the log");
        restart_with(
            &state_dir,
            Vec::new(),
            |config| config.recent_files.missing = MissingRecentFiles::RemoveOnStartup,
            second,
        );

        let recent = second.update(|cx| {
            SessionStore::global(cx)
                .read(cx)
                .state()
                .recent_files
                .clone()
        });

        assert_eq!(recent, vec![b]);
    }

    #[gpui_kit::test]
    fn missing_recent_files_are_kept_by_default(first: &mut TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a] = logs(tmp.path(), ["a.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        let window = open_with(vec![a.clone()], first);
        close(window, first);
        std::fs::remove_file(&a).expect("delete the log");
        restart(&state_dir, Vec::new(), second);
        let recent = second.update(|cx| {
            SessionStore::global(cx)
                .read(cx)
                .state()
                .recent_files
                .clone()
        });

        assert_eq!(recent, vec![a]);
    }

    fn close_with_command(window: AnyWindowHandle, cx: &mut TestAppContext) {
        activate(window, cx);
        cx.dispatch_action(window, CloseWindow);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn closing_a_window_with_several_tabs_asks_first(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        let several = open_with(vec![a, b], cx);
        let one = open_with(vec![c], cx);

        close_with_command(several, cx);
        assert!(cx.windows().contains(&several), "it asks first");
        let asking = several
            .update(cx, |_, window, cx| window.has_active_dialog(cx))
            .expect("the window is open");

        assert!(asking);
        close_with_command(several, cx);
        assert!(
            cx.windows().contains(&several),
            "asking again doesn't close it"
        );

        close_with_command(one, cx);
        assert!(!cx.windows().contains(&one), "one tab closes at once");
    }

    #[gpui_kit::test]
    fn closing_the_last_window_asks_when_quitting_asks(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c, d] = logs(tmp.path(), ["a.log", "b.log", "c.log", "d.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.windows.confirm_close = ConfirmClose::Quit;
            });
        });

        let first = open_with(vec![a, b], cx);
        let last = open_with(vec![c, d], cx);

        close_with_command(first, cx);
        assert!(
            !cx.windows().contains(&first),
            "closing a window that doesn't quit doesn't ask"
        );

        close_with_command(last, cx);
        assert!(
            cx.windows().contains(&last),
            "closing the last one quits, so it asks"
        );

        let asking = last
            .update(cx, |_, window, cx| window.has_active_dialog(cx))
            .expect("the window is open");

        assert!(asking);
    }

    #[gpui_kit::test]
    fn closing_several_tabs_doesnt_ask_when_set(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.windows.confirm_close = ConfirmClose::Never;
            });
        });

        let several = open_with(vec![a, b], cx);
        let other = open_with(Vec::new(), cx);
        close_with_command(several, cx);
        assert!(!cx.windows().contains(&several));
        assert!(cx.windows().contains(&other));
    }

    #[gpui_kit::test]
    fn quitting_with_several_tabs_asks_when_set(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
        cx.executor().allow_parking();
        start(&tmp.path().join("state"), cx);
        let first = open_with(vec![a], cx);
        let second = open_with(vec![b], cx);
        let asking = |window: AnyWindowHandle, cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| window.has_active_dialog(cx))
                .expect("the window is open")
        };

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.windows.confirm_close = ConfirmClose::Quit;
            });
        });

        assert!(
            cx.update(|cx| quit_asks(2, cx)),
            "two tabs across two windows"
        );
        assert!(!cx.update(|cx| quit_asks(1, cx)), "one tab doesn't ask");

        cx.update(quit);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2, "nothing closed yet");
        assert!(asking(second, cx), "it asks in the window used last");
        assert!(!asking(first, cx));
        cx.update(quit);
        cx.run_until_parked();
        assert!(!asking(first, cx), "asking again doesn't ask twice");

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.windows.confirm_close = ConfirmClose::QuitWhenNotRestored;
            });
        });

        assert!(
            !cx.update(|cx| quit_asks(2, cx)),
            "the tabs will be restored"
        );

        cx.update(|cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.startup.session_restore = SessionRestore::EmptyWindow;
            });
        });

        assert!(
            cx.update(|cx| quit_asks(2, cx)),
            "the tabs won't be restored"
        );
    }

    #[gpui_kit::test]
    fn a_window_reopens_only_when_none_is_open(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        start(tmp.path(), cx);
        let window = open_with(Vec::new(), cx);
        cx.update(reopen);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1, "one is open already");

        close(window, cx);
        cx.update(reopen);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn a_standalone_window_leaves_the_saved_windows_alone(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        open_with(vec![b], first);

        second.executor().allow_parking();
        start(&state_dir, second);
        second.update(|cx| {
            let files = StartupFiles::new(vec![c], cx);
            open_standalone(files, cx);
        });

        second.run_until_parked();
        let shown = titles(second);
        assert_eq!(shown.len(), 1, "only its own window: {shown:?}");
        assert!(shown[0].contains("c.log"), "{shown:?}");

        let saved = crate::session_state::SessionState::load_from(&state_dir);
        assert_eq!(saved.windows.len(), 2, "the running one's windows are kept");
    }

    mod handed_on {
        use super::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::mpsc;
        use watch_tower_ipc::client::{self, Opened};
        use watch_tower_ipc::scope::Scope;
        use watch_tower_ipc::server::{self, Requests, Start};
        use watch_tower_platform::test_support::in_time;

        pub(super) fn serve() -> (Server, Requests) {
            serve_scope().1
        }

        pub(super) fn serve_scope() -> (Scope, (Server, Requests)) {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = format!(
                "/watch-tower-ui-test/{}/{}",
                watch_tower_platform::ipc::test_process_number().expect("process number"),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );

            let scope = watch_tower_ipc::scope::current(Path::new(&dir));
            let server::Bind::Bound(endpoint) = server::bind(&scope).expect("bind") else {
                panic!("already running");
            };

            (scope, endpoint.start().expect("start"))
        }

        pub(super) fn send(
            files: Vec<PathBuf>,
            new_window: bool,
            (server, requests): &(Server, Requests),
            cx: &TestAppContext,
        ) {
            let request = client::OpenFiles {
                paths: files,
                new_window,
                ..client::OpenFiles::default()
            };

            send_request(request, (server, requests), cx);
        }

        fn send_request(files: client::OpenFiles, (server, requests): (&Server, &Requests), cx: &TestAppContext) {
            let paths = files.paths.clone();
            server.open_own_files(files);
            let Ok(request) = requests.try_recv() else {
                panic!("no request");
            };

            let Start::Started(active) = request.start() else {
                panic!("not started");
            };

            cx.update(|cx| open_for_client(ResolvedFile::unresolved(paths), active, cx));
        }

        fn notices(handle: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
            use gpui_kit::component::WindowExt as _;
            handle
                .update(cx, |_, window, cx| window.notifications(cx).len())
                .expect("the window is open")
        }

        fn too_many_files() -> client::OpenFiles {
            client::OpenFiles {
                too_many_files: Some(MAX_FOLDER_FILES + 1),
                ..client::OpenFiles::default()
            }
        }

        #[gpui_kit::test]
        fn too_many_files_show_a_notice_in_the_current_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a] = logs(tmp.path(), ["a.log"]);
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            cx.update(|cx| {
                AppState::update(cx, Changed::empty(), |config| {
                    config.windows.open_files_in = OpenFilesIn::NewWindow;
                });
            });

            let (server, requests) = serve();
            let window = open_with(vec![a], cx);
            send_request(too_many_files(), (&server, &requests), cx);
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 1, "no window was opened");
            assert_eq!(notices(window, cx), 1);
        }

        #[gpui_kit::test]
        fn too_many_files_at_the_start_show_a_notice_in_the_first_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            let (server, requests) = serve();
            send_request(too_many_files(), (&server, &requests), cx);
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 1);
            let window = cx.windows()[0];
            assert_eq!(notices(window, cx), 1);
        }

        #[gpui_kit::test]
        fn files_go_to_the_most_recently_active_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            let endpoint = serve();
            let first = open_with(vec![a], cx);
            let second = open_with(Vec::new(), cx);
            activate(first, cx);
            send(vec![b], false, &endpoint, cx);
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 2, "no window was opened");
            let shown = titles(cx);
            assert!(shown[0].contains("b.log"), "{shown:?}");
            assert!(!shown[1].contains(".log"), "{shown:?}");

            activate(second, cx);
            send(vec![c], true, &endpoint, cx);
            cx.run_until_parked();
            let shown = titles(cx);
            assert_eq!(shown.len(), 3, "{shown:?}");
            assert!(shown[2].contains("c.log"), "{shown:?}");
        }

        #[gpui_kit::test]
        fn requests_without_a_window_share_the_one_being_opened(cx: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            let endpoint = serve();
            send(vec![a], false, &endpoint, cx);
            send(vec![b], false, &endpoint, cx);
            assert!(!cx.update(|cx| is_unused(cx)), "a window is being opened");
            cx.run_until_parked();
            let shown = titles(cx);
            assert_eq!(shown.len(), 1, "{shown:?}");
            assert!(
                shown[0].contains("b.log"),
                "the last file is in front: {shown:?}"
            );

            let window = cx.update(|cx| most_recent(cx)).expect("a window");
            let tabs = cx.update(|cx| {
                let view = cx.global::<MainWindows>().views[&window.window_id()].clone();
                view.upgrade().expect("open").read(cx).tab_count()
            });

            assert_eq!(tabs, 2);
        }

        #[gpui_kit::test]
        fn the_first_request_without_files_restores_the_last_windows(first: &TestAppContext, second: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
            first.executor().allow_parking();
            let state_dir = tmp.path().join("state");
            start(&state_dir, first);
            open_with(vec![a], first);
            open_with(vec![b], first);
            first.update(App::shutdown);

            second.executor().allow_parking();
            start(&state_dir, second);
            let endpoint = serve();
            send(Vec::new(), false, &endpoint, second);
            second.run_until_parked();
            assert_eq!(titles(second).len(), 2, "both windows are back");
            send(Vec::new(), false, &endpoint, second);
            second.run_until_parked();
            assert_eq!(titles(second).len(), 3, "later ones open a new window");
        }

        #[gpui_kit::test]
        fn a_first_request_for_a_new_window_gets_one(first: &TestAppContext, second: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
            first.executor().allow_parking();
            let state_dir = tmp.path().join("state");
            start(&state_dir, first);
            open_with(vec![a], first);
            open_with(vec![b], first);
            first.update(App::shutdown);

            second.executor().allow_parking();
            start(&state_dir, second);
            let endpoint = serve();
            send(Vec::new(), true, &endpoint, second);
            second.run_until_parked();
            assert_eq!(
                titles(second).len(),
                3,
                "both windows are back, and a new one"
            );
        }

        #[gpui_kit::test]
        fn a_waiting_client_returns_when_its_tab_is_closed_by_the_action(cx: &mut TestAppContext) {
            a_waiting_client_returns_when_its_tab_closes(
                |window, view, cx| {
                    window
                        .update(cx, |_, window, cx| {
                            view.update(cx, |this, cx| this.close_active_tab(window, cx))
                        })
                        .expect("the window is open")
                        .expect("the view is open");
                },
                cx,
            );
        }

        #[gpui_kit::test]
        fn a_waiting_client_returns_when_its_tab_is_closed_by_its_button(cx: &mut TestAppContext) {
            a_waiting_client_returns_when_its_tab_closes(
                |window, _, cx| {
                    use gpui_kit::test::TestWindowExt as _;
                    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
                    cx.update(|window, cx| {
                        window.render_frame(cx);
                        window.click(("close-tab", 1_usize), cx);
                    });
                },
                cx,
            );
        }

        pub(super) fn wait_in_client(
            paths: Vec<PathBuf>,
            new_window: bool,
            (scope, requests): (Scope, &Requests),
            cx: &TestAppContext,
        ) -> mpsc::Receiver<Result<(), client::ServerEnded>> {
            let (done, finished) = mpsc::channel();
            let files = client::OpenFiles {
                paths: paths.clone(),
                new_window,
                wait_until_closed: true,
                activation_token: None,
                too_many_files: None,
            };

            std::thread::spawn(move || {
                let opened = client::open_in_server(&scope, &files, &mut || {
                    Err(std::io::Error::other("no server"))
                });

                let Ok(Opened::Waiting(waiting)) = opened else {
                    panic!("not waiting: {opened:?}");
                };

                done.send(waiting.wait()).expect("send");
            });

            let requests = requests.clone();
            let request = in_time(move || requests.recv_blocking().expect("a request")).expect("arrives in time");
            let Start::Started(active) = request.start() else {
                panic!("not started");
            };

            cx.update(|cx| open_for_client(ResolvedFile::unresolved(paths), active, cx));
            cx.run_until_parked();
            finished
        }

        fn a_waiting_client_returns_when_its_tab_closes(
            close: impl FnOnce(AnyWindowHandle, WeakEntity<WatchTower>, &mut TestAppContext),
            cx: &mut TestAppContext,
        ) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            let (scope, (server, requests)) = serve_scope();
            server.mark_ready();
            let window = open_with(vec![b], cx);

            let finished = wait_in_client(vec![a], false, (scope, &requests), cx);
            assert_eq!(titles(cx).len(), 1, "the file went to the open window");
            assert!(
                finished.recv_timeout(Duration::from_millis(100)).is_err(),
                "the tab is still open"
            );

            let view = cx.update(|cx| cx.global::<MainWindows>().views[&window.window_id()].clone());
            close(window, view.clone(), cx);
            cx.run_until_parked();
            let result = finished
                .recv_timeout(Duration::from_secs(5))
                .expect("the client returned");

            assert_eq!(result, Ok(()));
            let tabs = cx.update(|cx| view.upgrade().expect("open").read(cx).tab_count());
            assert_eq!(tabs, 1, "the other tab stays");
        }

        #[gpui_kit::test]
        fn quitting_shuts_the_server_down(cx: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            start(tmp.path(), cx);
            let (server, _requests) = serve();
            cx.update(|cx| {
                set_server(server.clone(), cx);
                quit(cx);
            });

            assert!(server.is_shutting_down());
        }
    }

    mod moving {
        use super::*;
        use crate::commands::actions::{CloseActiveTab, MoveTabToNewWindow, SearchAllFiles};
        use gpui_kit::component::dock::PanelId;
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{Focusable as _, VisualTestContext};
        use std::io::Write as _;

        pub(super) fn open_tabs<const N: usize>(
            dir: &Path,
            names: [&str; N],
            cx: &mut TestAppContext,
        ) -> AnyWindowHandle {
            let files = logs(dir, names);
            cx.executor().allow_parking();
            start(&dir.join("state"), cx);
            let window = open_with(files.to_vec(), cx);
            activate(window, cx);
            window
        }

        pub(super) fn names(window: AnyWindowHandle, cx: &TestAppContext) -> Vec<String> {
            view(window, cx).read_with(cx, |view, cx| {
                view.sessions()
                    .iter()
                    .map(|tab| file_name(tab.read(cx).path()))
                    .collect()
            })
        }

        fn file_name(path: &Path) -> String {
            crate::controls::display_file_name(path)
        }

        pub(super) fn tab(window: AnyWindowHandle, name: &str, cx: &TestAppContext) -> Entity<FileSessionPanel> {
            view(window, cx).read_with(cx, |view, cx| {
                view.sessions()
                    .iter()
                    .find(|tab| file_name(tab.read(cx).path()) == name)
                    .expect("the file is open")
                    .clone()
            })
        }

        pub(super) fn request_move(window: AnyWindowHandle, name: &str, cx: &mut TestAppContext) {
            let panel = PanelId::from(tab(window, name, cx).entity_id());
            let view = view(window, cx);
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.move_tab_to_new_window(panel, window, cx);
                    });
                })
                .expect("the window is open");
        }

        fn move_tab(window: AnyWindowHandle, name: &str, cx: &mut TestAppContext) -> AnyWindowHandle {
            let before = cx.windows();
            request_move(window, name, cx);
            cx.run_until_parked();
            let opened: Vec<_> = cx
                .windows()
                .into_iter()
                .filter(|window| !before.contains(window))
                .collect();

            assert_eq!(opened.len(), 1, "one window opened");
            assert_eq!(names(opened[0], cx), [name]);
            opened[0]
        }

        pub(super) fn draw(window: AnyWindowHandle, cx: &TestAppContext) {
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_accessibility_activation();
            visual.update(TestWindowExt::render_frame);
        }

        fn append(path: &Path, text: &str) {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .expect("open the log");

            file.write_all(text.as_bytes()).expect("append to the log");
        }

        fn line_count(tab: &Entity<FileSessionPanel>, cx: &TestAppContext) -> usize {
            tab.read_with(cx, FileSessionPanel::line_count)
        }

        #[gpui_kit::test]
        fn a_moved_tab_looks_the_same(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let path = tmp.path().join("b.log");
            append(&path, &"error or not\n".repeat(500));
            settle(cx);
            let old = tab(window, "b.log", cx);
            window
                .update(cx, |_, window, cx| {
                    old.update(cx, |tab, cx| {
                        tab.restore(searched_tab(), window, cx);
                        tab.jump_to_line(200, cx);
                    });

                    let (buffer, log) = {
                        let tab = old.read(cx);
                        (tab.buffer().clone(), tab.log_view().clone())
                    };

                    buffer.update(cx, |buffer, cx| buffer.set_tailing(false, cx));
                    log.update(cx, |log, cx| log.select_row(205, cx));
                })
                .expect("the window is open");

            settle(cx);
            draw(window, cx);
            let state = |tab: &Entity<FileSessionPanel>, cx: &TestAppContext| {
                tab.read_with(cx, |tab, cx| {
                    let log = tab.log_view();
                    (
                        tab.buffer().entity_id(),
                        log.entity_id(),
                        log.read(cx).position(),
                        log.read(cx).is_following(),
                        tab.buffer().read(cx).is_tailing(),
                        tab.search_query(cx),
                    )
                })
            };

            let before = state(&old, cx);
            let (scrolled, selected) = before.2.clone();
            assert!(scrolled > px(0.0));
            assert_eq!(selected, [205]);
            assert!(!before.3 && !before.4);

            let moved_to = move_tab(window, "b.log", cx);
            settle(cx);
            draw(moved_to, cx);
            let new = tab(moved_to, "b.log", cx);
            assert_ne!(new.entity_id(), old.entity_id());
            assert_eq!(state(&new, cx), before);
            let results = new.read_with(cx, |tab, cx| {
                tab.search_pane().read(cx).results_view().read(cx).len()
            });

            assert_eq!(results, 500, "the search ran again");
            assert_eq!(names(window, cx), ["a.log"]);

            append(&path, "while paused\n");
            settle(cx);
            assert_eq!(line_count(&new, cx), 501);
            new.update(cx, |tab, cx| {
                tab.buffer()
                    .update(cx, |buffer, cx| buffer.set_tailing(true, cx));
            });

            settle(cx);
            assert_eq!(line_count(&new, cx), 502, "it still reads the file");
        }

        #[gpui_kit::test]
        fn hiding_the_search_pane_moves_with_the_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let shown =
                |tab: &Entity<FileSessionPanel>, cx: &TestAppContext| tab.read_with(cx, |tab, _| tab.shows_search());

            cx.dispatch_action(window, crate::commands::actions::ToggleSearchPane);
            cx.run_until_parked();
            assert!(!shown(&tab(window, "b.log", cx), cx));
            let moved_to = move_tab(window, "b.log", cx);
            assert!(!shown(&tab(moved_to, "b.log", cx), cx));
        }

        #[gpui_kit::test]
        fn a_tab_that_follows_shows_lines_written_while_it_moves(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            append(&tmp.path().join("b.log"), &"line\n".repeat(500));
            settle(cx);
            let old = tab(window, "b.log", cx);
            old.update(cx, |tab, cx| tab.jump_to_bottom(cx));
            request_move(window, "b.log", cx);
            append(&tmp.path().join("b.log"), "written meanwhile\n");
            settle(cx);
            let moved_to = cx.update(|cx| most_recent(cx)).expect("a window");
            assert_ne!(moved_to, window);
            let new = tab(moved_to, "b.log", cx);
            assert_eq!(line_count(&new, cx), 502);
            draw(moved_to, cx);
            draw(moved_to, cx);
            let at_end = new.read_with(cx, |tab, cx| tab.log_view().read(cx).position().0);
            new.update(cx, |tab, cx| tab.jump_to_bottom(cx));
            draw(moved_to, cx);
            draw(moved_to, cx);
            let end = new.read_with(cx, |tab, cx| tab.log_view().read(cx).position().0);
            assert!(end > px(0.0));
            assert_eq!(at_end, end);
        }

        #[gpui_kit::test]
        fn a_missing_file_can_be_moved(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            std::fs::remove_file(tmp.path().join("b.log")).expect("delete the log");
            settle(cx);
            let moved_to = move_tab(window, "b.log", cx);
            logs(tmp.path(), ["b.log"]);
            append(&tmp.path().join("b.log"), "two\nthree\n");
            settle(cx);
            assert_eq!(line_count(&tab(moved_to, "b.log", cx), cx), 3);
        }

        #[gpui_kit::test]
        fn the_source_window_shows_the_right_tab_and_keeps_the_keyboard(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log", "c.log"], cx);
            let shown = |cx: &TestAppContext| {
                titles(cx)
                    .first()
                    .cloned()
                    .expect("the first window is listed first")
            };

            assert!(shown(cx).contains("c.log"));
            let moved_to = move_tab(window, "a.log", cx);
            assert!(shown(cx).contains("c.log"), "an inactive tab was moved");
            assert_eq!(
                cx.update(|cx| most_recent(cx)),
                Some(moved_to),
                "the new window is in front"
            );

            let focused = |window: AnyWindowHandle, name: &str, cx: &mut TestAppContext| {
                let tab = tab(window, name, cx);
                window
                    .update(cx, |_, window, cx| {
                        tab.focus_handle(cx).contains_focused(window, cx)
                    })
                    .expect("the window is open")
            };

            assert!(focused(moved_to, "a.log", cx));

            activate(window, cx);
            cx.dispatch_action(window, MoveTabToNewWindow);
            cx.run_until_parked();
            assert_eq!(names(window, cx), ["b.log"], "the active tab was moved");
            assert!(shown(cx).contains("b.log"));
            draw(window, cx);
            assert!(focused(window, "b.log", cx));

            activate(window, cx);
            cx.dispatch_action(window, MoveTabToNewWindow);
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 3, "the only tab stays");
            cx.dispatch_action(window, CloseActiveTab);
            cx.run_until_parked();
            assert_eq!(tab_count(window, cx), 0);
        }

        #[gpui_kit::test]
        fn the_command_needs_two_tabs(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let available = |cx: &mut TestAppContext| {
                draw(window, cx);
                window
                    .update(cx, |_, window, cx| {
                        window.is_action_available(&MoveTabToNewWindow, cx)
                    })
                    .expect("the window is open")
            };

            assert!(available(cx));
            move_tab(window, "b.log", cx);
            assert!(!available(cx));
        }

        #[gpui_kit::test]
        fn moving_every_tab_at_once_leaves_one(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            for name in ["a.log", "a.log", "b.log"] {
                request_move(window, name, cx);
            }

            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(names(window, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn a_moved_file_works_without_the_window_it_came_from(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let moved_to = move_tab(window, "b.log", cx);
            close(window, cx);
            activate(moved_to, cx);
            let tab = tab(moved_to, "b.log", cx);
            moved_to
                .update(cx, |_, window, cx| {
                    tab.read(cx)
                        .search_pane()
                        .clone()
                        .update(cx, |pane, cx| pane.focus_input(window, cx));

                    window.input("one", cx);
                })
                .expect("the window is open");

            settle(cx);
            let found = tab.read_with(cx, |tab, cx| {
                tab.search_pane().read(cx).results_view().read(cx).len()
            });

            assert_eq!(found, 1);

            moved_to
                .update(cx, |_, window, cx| {
                    let log = tab.read(cx).log_view().clone();
                    log.update(cx, |log, cx| {
                        log.select_row(0, cx);
                        log.copy_selection(window, cx);
                    });
                })
                .expect("the window is open");

            settle(cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("one"));
        }

        #[gpui_kit::test]
        fn a_copy_goes_on_in_the_new_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let log = tab(window, "b.log", cx).read_with(cx, |tab, _| tab.log_view().clone());
            window
                .update(cx, |_, window, cx| {
                    log.update(cx, |log, cx| {
                        log.select_row(0, cx);
                        log.copy_selection(window, cx);
                    });
                })
                .expect("the window is open");

            move_tab(window, "b.log", cx);
            settle(cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("one"));
        }

        #[gpui_kit::test]
        fn a_tab_stays_if_its_window_cannot_open(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let old = tab(window, "b.log", cx);
            cx.update(|cx| cx.global_mut::<MainWindows>().fails_to_open = true);
            request_move(window, "b.log", cx);
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(names(window, cx), ["a.log", "b.log"]);
            assert_eq!(tab(window, "b.log", cx), old);
            let notified = window
                .update(cx, |_, window, cx| window.notifications(cx).len())
                .expect("the window is open");

            assert_eq!(notified, 1);
            let saved = cx.update(|cx| SessionStore::global(cx).read(cx).state().windows.len());
            assert_eq!(saved, 1);

            cx.update(|cx| cx.global_mut::<MainWindows>().fails_to_open = false);
            move_tab(window, "b.log", cx);
        }

        #[gpui_kit::test]
        fn a_tab_closed_while_it_moves_opens_in_the_new_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            request_move(window, "b.log", cx);
            let app = view(window, cx);
            window
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| app.close_active_tab(window, cx));
                })
                .expect("the window is open");

            cx.run_until_parked();
            assert_eq!(names(window, cx), ["a.log"]);
            let moved_to = cx.update(|cx| most_recent(cx)).expect("a window");
            assert_eq!(names(moved_to, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn a_moved_tab_leaves_the_search_across_files(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            search_all_by_default(true, cx);
            cx.dispatch_action(window, SearchAllFiles);
            settle(cx);
            window
                .update(cx, |_, window, cx| window.input("one", cx))
                .expect("the window is open");

            settle(cx);
            let found = |cx: &TestAppContext| {
                let search = view(window, cx)
                    .read_with(cx, |view, _| view.all_files().cloned())
                    .expect("the search is on");

                search.read_with(cx, |search, cx| {
                    search
                        .results_view()
                        .read(cx)
                        .shown()
                        .into_iter()
                        .map(|(name, _)| name)
                        .collect::<Vec<_>>()
                })
            };

            assert_eq!(found(cx), ["a.log", "b.log"]);
            let highlighted = |tab: &Entity<FileSessionPanel>, cx: &TestAppContext| {
                tab.read_with(cx, |tab, cx| {
                    tab.log_view().read(cx).highlighted("one two").concat()
                })
            };

            assert_eq!(highlighted(&tab(window, "b.log", cx), cx), "one");
            assert_eq!(own_searches_shown(window, cx), [false, false]);

            let moved_to = move_tab(window, "b.log", cx);
            settle(cx);
            assert_eq!(found(cx), ["a.log"]);
            assert_eq!(own_searches_shown(window, cx), [false]);
            assert!(
                !all_files_on(moved_to, cx),
                "even if the settings turn it on"
            );
            assert_eq!(own_searches_shown(moved_to, cx), [true]);
            assert_eq!(highlighted(&tab(moved_to, "b.log", cx), cx), "");
        }

        #[gpui_kit::test]
        fn a_moved_tab_is_restored_in_its_new_window_only(first: &mut TestAppContext, second: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], first);
            let recent = |cx: &TestAppContext| {
                cx.update(|cx| {
                    SessionStore::global(cx)
                        .read(cx)
                        .state()
                        .recent_files
                        .clone()
                })
            };

            let before = recent(first);
            move_tab(window, "a.log", first);
            assert_eq!(recent(first), before, "moving a file isn't using it");
            first.update(App::shutdown);

            restart(&tmp.path().join("state"), Vec::new(), second);
            let mut tabs: Vec<_> = second
                .windows()
                .into_iter()
                .map(|window| names(window, second))
                .collect();

            tabs.sort();
            assert_eq!(tabs, [["a.log"], ["b.log"]]);
        }

        #[gpui_kit::test]
        fn a_file_opened_again_shows_the_moved_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let moved_to = move_tab(window, "b.log", cx);
            let path = tmp.path().join("b.log");
            cx.dispatch_action(moved_to, crate::commands::actions::OpenRecentFile { path });
            cx.run_until_parked();
            assert_eq!(names(moved_to, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_no_longer_has_the_pointer_when_that_leaves_the_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let mut cx = VisualTestContext::from_window(window, cx);
            let tab = dragging::tab_center(&mut cx, 0);
            cx.simulate_mouse_move(tab, None, gpui_kit::Modifiers::none());
            assert_eq!(cx.update(|window, _| window.mouse_position()), tab);

            cx.simulate_event(gpui_kit::MouseExitEvent::default());
            let position = cx.update(|window, _| window.mouse_position());
            assert!(position.x < px(0.0) && position.y < px(0.0), "{position:?}");
        }

        #[gpui_kit::test]
        fn a_new_window_opens_beside_the_one_the_tab_came_from(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let other = open_with(Vec::new(), cx);
            assert_eq!(cx.update(|cx| most_recent(cx)), Some(other));
            let bounds = |window: AnyWindowHandle, cx: &mut TestAppContext| {
                window
                    .update(cx, |_, window, _| window.bounds())
                    .expect("the window is open")
            };

            let from = bounds(window, cx);
            let moved_to = move_tab(window, "b.log", cx);
            let expected = cx.update(|cx| {
                let visible = cx.primary_display().map(|display| display.visible_bounds());
                cascaded(from, visible)
            });

            assert_eq!(bounds(moved_to, cx), expected);
        }

        pub(super) fn close_tab(window: AnyWindowHandle, name: &str, cx: &mut TestAppContext) {
            let panel = PanelId::from(tab(window, name, cx).entity_id());
            let view = view(window, cx);
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.close_tab(panel, window, cx));
                })
                .expect("the window is open");

            cx.run_until_parked();
        }

        const STILL_WAITING: Duration = Duration::from_millis(100);
        const RETURNS_WITHIN: Duration = Duration::from_secs(5);

        #[gpui_kit::test]
        fn a_waiting_client_follows_its_file_to_the_new_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let [b] = logs(tmp.path(), ["b.log"]);
            let finished = handed_on::wait_in_client(vec![b], false, (scope, &requests), cx);
            let moved_to = move_tab(window, "b.log", cx);
            assert!(
                finished.recv_timeout(STILL_WAITING).is_err(),
                "it was moved"
            );

            close(window, cx);
            assert!(
                finished.recv_timeout(STILL_WAITING).is_err(),
                "its old window closed"
            );

            close_tab(moved_to, "b.log", cx);
            assert_eq!(finished.recv_timeout(RETURNS_WITHIN), Ok(Ok(())));
        }

        fn waits_for_both_files(moved_first: bool, cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let files = logs(tmp.path(), ["b.log", "c.log"]).to_vec();
            let finished = handed_on::wait_in_client(files, false, (scope, &requests), cx);
            let moved_to = move_tab(window, "b.log", cx);
            let mut order = [(moved_to, "b.log"), (window, "c.log")];
            if !moved_first {
                order.reverse();
            }

            let [(first, first_name), (last, last_name)] = order;
            close_tab(first, first_name, cx);
            assert!(
                finished.recv_timeout(STILL_WAITING).is_err(),
                "the other file is still open"
            );

            close_tab(last, last_name, cx);
            assert_eq!(finished.recv_timeout(RETURNS_WITHIN), Ok(Ok(())));
        }

        #[gpui_kit::test]
        fn a_client_waits_for_the_file_left_behind(cx: &mut TestAppContext) {
            waits_for_both_files(true, cx);
        }

        #[gpui_kit::test]
        fn a_client_waits_for_the_file_moved_away(cx: &mut TestAppContext) {
            waits_for_both_files(false, cx);
        }

        #[gpui_kit::test]
        fn a_client_that_waits_for_a_window_ignores_moved_tabs(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            open_tabs(tmp.path(), ["a.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let finished = handed_on::wait_in_client(Vec::new(), true, (scope, &requests), cx);
            let window = cx.update(|cx| most_recent(cx)).expect("a window");
            let files = logs(tmp.path(), ["b.log", "c.log"]);
            let app = view(window, cx);
            window
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.open_resolved_files(ResolvedFile::unresolved(files.to_vec()), window, cx)
                    });
                })
                .expect("the window is open");

            cx.run_until_parked();
            move_tab(window, "b.log", cx);
            assert!(finished.recv_timeout(STILL_WAITING).is_err());
            close(window, cx);
            assert_eq!(
                finished.recv_timeout(RETURNS_WITHIN),
                Ok(Ok(())),
                "though the moved file is still open"
            );
        }
    }

    mod dragging {
        use super::moving::{names, open_tabs, tab};
        use super::*;
        use crate::commands::actions::About;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext};

        pub(super) const LEFT: Option<MouseButton> = Some(MouseButton::Left);

        pub(super) fn move_to(cx: &mut VisualTestContext, position: Point<Pixels>, button: Option<MouseButton>) {
            cx.simulate_mouse_move(position, button, Modifiers::none());
        }

        pub(super) fn release(cx: &mut VisualTestContext, position: Point<Pixels>) {
            cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        }

        pub(super) fn tab_center(cx: &mut VisualTestContext, ix: usize) -> Point<Pixels> {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.find(("session-tab", ix)).bounds().center()
            })
        }

        pub(super) fn pick_up(cx: &mut VisualTestContext, ix: usize) {
            let center = tab_center(cx, ix);
            cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
            move_to(cx, center + point(px(10.0), px(0.0)), LEFT);
            move_to(cx, center + point(px(12.0), px(0.0)), LEFT);
            assert!(cx.update(|_, cx| cx.has_active_drag()), "a tab is dragged");
        }

        pub(super) fn below(cx: &mut VisualTestContext, distance: f32) -> Point<Pixels> {
            cx.update(|window, _| point(px(300.0), window.viewport_size().height + px(distance)))
        }

        pub(super) fn drag_active(cx: &mut VisualTestContext) -> bool {
            cx.update(|_, cx| cx.has_active_drag())
        }

        #[gpui_kit::test]
        fn a_tab_released_far_outside_moves_to_a_new_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log", "c.log"], cx);
            let drag_out = |ix: usize, cx: &TestAppContext| {
                let mut cx = VisualTestContext::from_window(window, cx);
                pick_up(&mut cx, ix);
                let outside = below(&mut cx, 100.0);
                move_to(&mut cx, outside, LEFT);
                release(&mut cx, outside);
                assert!(!drag_active(&mut cx));
            };

            drag_out(0, cx);
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(names(window, cx), ["b.log", "c.log"], "an inactive tab");
            assert!(titles(cx)[0].contains("c.log"), "the shown tab stays shown");
            let moved_to = cx.update(|cx| most_recent(cx)).expect("a window");
            assert_eq!(names(moved_to, cx), ["a.log"]);

            activate(window, cx);
            drag_out(1, cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(window, cx), ["b.log"], "the active tab");
            assert!(titles(cx)[0].contains("b.log"));
        }

        #[gpui_kit::test]
        fn the_new_window_has_its_tab_under_the_pointer(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_resize(size(px(700.0), px(500.0)));
            pick_up(&mut visual, 0);
            let origin = visual.update(|window, _| window.bounds().origin);
            let released = point(px(720.0), px(140.0)) + point(px(100.0), px(0.0));
            move_to(&mut visual, released, LEFT);
            release(&mut visual, released);
            let moved_to = cx.update(|cx| most_recent(cx)).expect("a window");
            assert_ne!(moved_to, window);
            let mut visual = VisualTestContext::from_window(moved_to, cx);
            let (bounds, tab) = visual.update(|window, cx| {
                window.render_frame(cx);
                (
                    window.bounds(),
                    window.find(("session-tab", 0_usize)).bounds(),
                )
            });

            assert_eq!(bounds.size, size(px(700.0), px(500.0)));
            let pointer = origin + released - bounds.origin;
            assert!(tab.contains(&pointer), "{pointer:?} is on the tab {tab:?}");
        }

        fn stays_after(
            distance: f32,
            cancel: impl FnOnce(&mut VisualTestContext, Point<Pixels>),
            cx: &mut TestAppContext,
        ) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            pick_up(&mut visual, 0);
            let outside = below(&mut visual, distance);
            move_to(&mut visual, outside, LEFT);
            cancel(&mut visual, outside);
            release(&mut visual, outside);
            assert!(!drag_active(&mut visual));
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(names(window, cx), ["a.log", "b.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_released_near_the_edge_stays(cx: &mut TestAppContext) {
            stays_after(47.0, |_, _| {}, cx);
        }

        #[gpui_kit::test]
        fn escape_cancels_the_drag(cx: &mut TestAppContext) {
            stays_after(
                100.0,
                |cx, _| {
                    cx.simulate_keystrokes("escape");
                    assert!(!drag_active(cx));
                },
                cx,
            );
        }

        #[gpui_kit::test]
        fn losing_the_focus_cancels_the_drag(cx: &mut TestAppContext) {
            stays_after(
                100.0,
                |cx, _| {
                    cx.deactivate_window();
                    cx.run_until_parked();
                    assert!(!drag_active(cx));
                },
                cx,
            );
        }

        #[gpui_kit::test]
        fn a_release_that_got_lost_cancels_the_drag(cx: &mut TestAppContext) {
            stays_after(
                100.0,
                |cx, outside| {
                    move_to(cx, outside, None);
                    assert!(!drag_active(cx));
                },
                cx,
            );
        }

        #[gpui_kit::test]
        fn a_release_of_the_right_button_leaves_the_tab(cx: &mut TestAppContext) {
            stays_after(
                100.0,
                |cx, outside| {
                    cx.simulate_mouse_up(outside, MouseButton::Right, Modifiers::none());
                    assert!(!drag_active(cx));
                },
                cx,
            );
        }

        #[gpui_kit::test]
        fn a_dialog_opened_during_the_drag_keeps_the_tab(cx: &mut TestAppContext) {
            stays_after(100.0, |cx, _| cx.dispatch_action(About), cx);
        }

        #[gpui_kit::test]
        fn another_window_losing_the_focus_cancels_nothing(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let other = open_with(Vec::new(), cx);
            activate(other, cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            pick_up(&mut visual, 0);
            let mut other_visual = VisualTestContext::from_window(other, cx);
            other_visual.deactivate_window();
            other_visual.simulate_keystrokes("escape");
            assert!(drag_active(&mut visual));
            let outside = below(&mut visual, 100.0);
            move_to(&mut visual, outside, LEFT);
            release(&mut visual, outside);
            assert_eq!(names(window, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn only_the_window_of_a_dragged_tab_shows_its_preview(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            let other = open_with(Vec::new(), cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            pick_up(&mut visual, 0);
            let shows_preview = |window: AnyWindowHandle, cx: &TestAppContext| {
                VisualTestContext::from_window(window, cx).update(|window, cx| {
                    window.render_frame(cx);
                    window.try_find("tab-drag-preview").is_some()
                })
            };

            assert!(shows_preview(window, cx));
            assert!(!shows_preview(other, cx), "though it repaints");
        }

        #[gpui_kit::test]
        fn escape_during_a_drag_leaves_the_search_alone(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            cx.update(crate::commands::shortcuts::apply);
            let shown = tab(window, "b.log", cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            let focus_search = |cx: &mut VisualTestContext| {
                cx.update(|window, cx| {
                    let pane = shown.read(cx).search_pane().clone();
                    pane.update(cx, |pane, cx| pane.focus_input(window, cx));
                    window.render_frame(cx);
                });
            };

            focus_search(&mut visual);
            visual.update(|window, cx| window.input("one", cx));
            settle(cx);
            let query = |cx: &TestAppContext| {
                shown.read_with(cx, |tab, cx| {
                    tab.search_query(cx).map(|(query, _)| query.to_string())
                })
            };

            pick_up(&mut visual, 0);
            focus_search(&mut visual);
            visual.simulate_keystrokes("escape");
            assert_eq!(query(cx).as_deref(), Some("one"));
            assert!(!drag_active(&mut visual));

            visual.simulate_keystrokes("escape");
            assert_eq!(query(cx), None, "without a drag it clears the search");
        }

        fn tab_order(cx: &mut VisualTestContext) -> Vec<String> {
            cx.update(|window, cx| {
                window.render_frame(cx);
                (0..5_usize)
                    .map_while(|ix| window.try_find(("session-tab", ix)))
                    .filter_map(|tab| {
                        tab.label()
                            .map(|path| crate::controls::display_file_name(Path::new(path)))
                    })
                    .collect()
            })
        }

        fn reorder(cx: &mut VisualTestContext) {
            pick_up(cx, 0);
            let last = tab_center(cx, 2);
            move_to(cx, last, LEFT);
            release(cx, last);
        }

        #[gpui_kit::test]
        fn dragging_a_splitter_outside_after_a_reorder_moves_no_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log", "c.log"], cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            reorder(&mut visual);
            assert_ne!(tab_order(&mut visual), ["a.log", "b.log", "c.log"]);

            let splitter = visual.update(|window, cx| {
                window.render_frame(cx);
                window.find(("resizable-handle", 0_usize)).bounds().center()
            });

            visual.simulate_mouse_down(splitter, MouseButton::Left, Modifiers::none());
            move_to(&mut visual, splitter + point(px(0.0), px(6.0)), LEFT);
            assert!(drag_active(&mut visual), "the splitter is dragged");
            let outside = below(&mut visual, 200.0);
            move_to(&mut visual, outside, LEFT);
            release(&mut visual, outside);
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(tab_count(window, cx), 3);
        }

        #[gpui_kit::test]
        fn the_only_tab_cannot_be_dragged(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log"], cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            let center = tab_center(&mut visual, 0);
            visual.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
            for distance in [90.0, 100.0] {
                let outside = below(&mut visual, distance);
                move_to(&mut visual, outside, LEFT);
            }

            assert!(!drag_active(&mut visual));
            let outside = below(&mut visual, 100.0);
            release(&mut visual, outside);
            assert_eq!(cx.windows().len(), 1);
        }

        pub(super) fn across_content(size: gpui_kit::Size<Pixels>) -> [Point<Pixels>; 5] {
            let (width, height) = (size.width, size.height);
            [(0.5, 0.5), (0.03, 0.5), (0.97, 0.5), (0.5, 0.12), (0.5, 0.9)].map(|(x, y)| point(width * x, height * y))
        }

        #[gpui_kit::test]
        fn a_tab_dropped_on_its_own_content_changes_nothing(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log", "b.log", "c.log"], cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            let title = titles(cx);
            let size = visual.update(|window, _| window.viewport_size());
            for position in across_content(size) {
                pick_up(&mut visual, 0);
                move_to(&mut visual, position - point(px(5.0), px(0.0)), LEFT);
                move_to(&mut visual, position, LEFT);
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    let content = window.find("active-panel").bounds();
                    assert!(content.contains(&position), "{position:?}");
                    assert!(window.try_find("drop-highlight").is_none());
                });

                release(&mut visual, position);
                assert!(!drag_active(&mut visual));
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    assert!(window.try_find("tab-drag-preview").is_none());
                });

                let order = view(window, cx).read_with(cx, WatchTower::file_names_by_group);
                assert_eq!(order, [["a.log", "b.log", "c.log"]], "{position:?}");
                assert_eq!(titles(cx), title, "the same tab is shown");
            }

            assert_eq!(cx.windows().len(), 1);
        }
    }

    mod joining {
        use super::dragging::{LEFT, across_content, below, drag_active, move_to, pick_up, release, tab_center};
        use super::moving::{close_tab, draw, names, open_tabs, request_move, tab};
        use super::*;
        use crate::app::drop_target::{Targeting, stand_in};
        use crate::commands::actions::{About, SearchAllFiles};
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Focusable as _, Modifiers, MouseButton, MouseExitEvent, VisualTestContext};

        fn join_after_release(cx: &mut App) {
            stand_in::install(Targeting::AfterRelease, cx);
        }

        fn two_windows<const N: usize, const M: usize>(
            dir: &Path,
            from: [&str; N],
            to: [&str; M],
            cx: &mut TestAppContext,
        ) -> (AnyWindowHandle, AnyWindowHandle) {
            let first = open_tabs(dir, from, cx);
            cx.update(join_after_release);
            let second = open_with(logs(dir, to).to_vec(), cx);
            draw(second, cx);
            activate(second, cx);
            activate(first, cx);
            (first, second)
        }

        fn drop_outside(window: AnyWindowHandle, ix: usize, distance: f32, cx: &TestAppContext) {
            let mut cx = VisualTestContext::from_window(window, cx);
            pick_up(&mut cx, ix);
            let outside = below(&mut cx, distance);
            move_to(&mut cx, outside, LEFT);
            release(&mut cx, outside);
        }

        fn enter(window: AnyWindowHandle, position: Point<Pixels>, cx: &TestAppContext) {
            let mut cx = VisualTestContext::from_window(window, cx);
            move_to(&mut cx, position, None);
            cx.run_until_parked();
        }

        fn leave(window: AnyWindowHandle, cx: &TestAppContext) {
            VisualTestContext::from_window(window, cx).simulate_event(MouseExitEvent::default());
        }

        fn wait(millis: u64, cx: &TestAppContext) {
            cx.executor().advance_clock(Duration::from_millis(millis));
            cx.run_until_parked();
        }

        fn window_size(window: AnyWindowHandle, cx: &TestAppContext) -> gpui_kit::Size<Pixels> {
            VisualTestContext::from_window(window, cx).update(|window, _| window.viewport_size())
        }

        fn content(window: AnyWindowHandle, cx: &TestAppContext) -> Point<Pixels> {
            let size = window_size(window, cx);
            point(size.width / 2.0, size.height / 3.0)
        }

        fn on_tab(window: AnyWindowHandle, ix: usize, part: f32, cx: &TestAppContext) -> Point<Pixels> {
            VisualTestContext::from_window(window, cx).update(|window, cx| {
                window.render_frame(cx);
                let bounds = window.find_all(("session-tab", ix))[0].bounds();
                bounds.origin + point(bounds.size.width * part, bounds.size.height / 2.0)
            })
        }

        fn order(window: AnyWindowHandle, cx: &TestAppContext) -> Vec<Vec<String>> {
            view(window, cx).read_with(cx, WatchTower::file_names_by_group)
        }

        fn is_highlighted(window: AnyWindowHandle, cx: &TestAppContext) -> bool {
            VisualTestContext::from_window(window, cx).update(|window, cx| {
                window.render_frame(cx);
                let content = window.find("active-panel").bounds();
                let highlight = window
                    .try_find("drop-highlight")
                    .map(|highlight| highlight.bounds());

                assert!(highlight.is_none_or(|highlight| highlight == content));
                highlight.is_some()
            })
        }

        fn has_focus(window: AnyWindowHandle, name: &str, cx: &mut TestAppContext) -> bool {
            let tab = tab(window, name, cx);
            window
                .update(cx, |_, window, cx| {
                    tab.focus_handle(cx).contains_focused(window, cx)
                })
                .expect("the window is open")
        }

        #[gpui_kit::test]
        fn a_tab_joins_the_window_that_gets_the_pointer(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(
                tmp.path(),
                ["a.log", "b.log", "c.log", "d.log", "e.log"],
                ["x.log", "y.log"],
                cx,
            );

            let log = |window, name: &str, cx: &TestAppContext| {
                tab(window, name, cx).read_with(cx, |tab, _| tab.log_view().entity_id())
            };

            let moved = log(from, "a.log", cx);
            drop_outside(from, 0, 100.0, cx);
            assert_eq!(names(from, cx).len(), 5, "it stays until it is taken");
            leave(from, cx);
            enter(to, on_tab(to, 0, 0.25, cx), cx);
            assert_eq!(order(to, cx), [["a.log", "x.log", "y.log"]], "left half");
            assert_eq!(log(to, "a.log", cx), moved, "its log moved as it is");
            assert_eq!(names(from, cx), ["b.log", "c.log", "d.log", "e.log"]);
            assert!(has_focus(to, "a.log", cx));
            assert!(titles(cx)[1].contains("a.log"), "it is shown");
            let is_active = to.update(cx, |_, window, _| window.is_window_active());
            assert!(is_active.expect("the window is open"));

            drop_outside(from, 0, 20.0, cx);
            enter(to, on_tab(to, 1, 0.75, cx), cx);
            assert_eq!(
                order(to, cx),
                [["a.log", "x.log", "b.log", "y.log"]],
                "right half, from close to the edge"
            );

            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(order(to, cx)[0].last().map(String::as_str), Some("c.log"));
            drop_outside(from, 0, 100.0, cx);
            let past_the_last = on_tab(to, 4, 1.05, cx);
            enter(to, past_the_last, cx);
            assert_eq!(
                order(to, cx),
                [["a.log", "x.log", "b.log", "y.log", "c.log", "d.log"]],
                "after the last tab"
            );

            wait(500, cx);
            assert_eq!(cx.windows().len(), 2, "no window was opened");
            assert_eq!(names(from, cx), ["e.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_released_over_no_window_waits_for_the_pointer_first(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            drop_outside(from, 0, 47.0, cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(names(from, cx).len(), 3, "too close to the edge");

            drop_outside(from, 0, 100.0, cx);
            wait(140, cx);
            assert_eq!(cx.windows().len(), 2, "the pointer may still arrive");
            wait(20, cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(from, cx), ["b.log", "c.log"]);

            activate(from, cx);
            drop_outside(from, 0, 100.0, cx);
            leave(from, cx);
            wait(5, cx);
            assert_eq!(cx.windows().len(), 3);
            wait(6, cx);
            assert_eq!(cx.windows().len(), 4, "a short wait once it left");
            enter(to, content(to, cx), cx);
            assert_eq!(names(to, cx), ["x.log"], "the pointer came too late");
        }

        #[gpui_kit::test]
        fn the_pointer_back_in_the_source_ends_the_wait(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drop_outside(from, 0, 20.0, cx);
            enter(from, content(from, cx), cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(from, cx).len(), 2);
            assert_eq!(names(to, cx), ["x.log"]);
            drop_outside(from, 0, 100.0, cx);
            enter(from, content(from, cx), cx);
            assert_eq!(cx.windows().len(), 3, "without waiting any longer");
        }

        #[gpui_kit::test]
        fn a_press_forgets_the_released_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            for pressed in [from, to] {
                drop_outside(from, 0, 100.0, cx);
                let position = content(pressed, cx);
                let mut visual = VisualTestContext::from_window(pressed, cx);
                visual.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
                enter(to, content(to, cx), cx);
                wait(200, cx);
                assert_eq!(cx.windows().len(), 2);
                assert_eq!(names(from, cx).len(), 2);
                assert_eq!(names(to, cx), ["x.log"]);
            }
        }

        #[gpui_kit::test]
        fn an_old_wait_does_not_end_a_new_one(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            wait(100, cx);
            drop_outside(from, 0, 100.0, cx);
            wait(100, cx);
            assert_eq!(
                cx.windows().len(),
                2,
                "the first wait is over, not this one"
            );

            enter(to, content(to, cx), cx);
            enter(to, content(to, cx), cx);
            wait(200, cx);
            assert_eq!(order(to, cx), [["x.log", "a.log", "b.log"]]);
            assert_eq!(names(from, cx), ["c.log"]);
            assert_eq!(cx.windows().len(), 2);
        }

        #[gpui_kit::test]
        fn a_tab_joins_under_an_open_menu(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            let mut visual = VisualTestContext::from_window(to, cx);
            let position = tab_center(&mut visual, 0);
            visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
            visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
            draw(to, cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, position + point(px(10.0), px(10.0)), cx);
            assert_eq!(names(to, cx).len(), 2);
        }

        #[gpui_kit::test]
        fn a_dialog_keeps_other_tabs_out(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            cx.dispatch_action(to, About);
            cx.run_until_parked();
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2, "no window opens instead");
            assert_eq!(names(from, cx).len(), 2);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_joins_the_strip_after_a_cancelled_drag(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log", "y.log"], cx);
            let size = window_size(to, cx);
            let right = point(size.width - px(20.0), size.height / 3.0);
            let mut visual = VisualTestContext::from_window(to, cx);
            pick_up(&mut visual, 0);
            move_to(&mut visual, right, LEFT);
            draw(to, cx);
            visual.simulate_keystrokes("escape");
            assert!(!drag_active(&mut visual));
            release(&mut visual, right);
            drop_outside(from, 0, 100.0, cx);
            enter(to, right, cx);
            assert_eq!(order(to, cx), [["x.log", "y.log", "a.log"]]);
        }

        #[gpui_kit::test]
        fn a_file_open_in_both_windows_keeps_one_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["a.log", "x.log"], cx);
            let kept = tab(to, "a.log", cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(from, cx), ["b.log"]);
            assert_eq!(names(to, cx), ["a.log", "x.log"]);
            assert_eq!(tab(to, "a.log", cx), kept);
            assert!(titles(cx)[1].contains("a.log"), "it is shown");
            assert!(has_focus(to, "a.log", cx));
        }

        #[cfg(unix)]
        #[gpui_kit::test]
        fn a_file_open_under_another_path_keeps_one_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            logs(tmp.path(), ["a.log"]);
            let link = tmp.path().join("link.log");
            std::os::unix::fs::symlink(tmp.path().join("a.log"), &link).expect("create a link");
            let (from, to) = two_windows(tmp.path(), ["b.log"], ["x.log"], cx);
            for (window, path) in [(from, tmp.path().join("a.log")), (to, link)] {
                let app = view(window, cx);
                window
                    .update(cx, |_, window, cx| {
                        app.update(cx, |_, cx| {
                            WatchTower::open_files(vec![path], window, cx);
                        });
                    })
                    .expect("the window is open");

                settle(cx);
                draw(window, cx);
            }

            assert_eq!(names(to, cx), ["x.log", "link.log"]);
            drop_outside(from, 1, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(from, cx), ["b.log"]);
            assert_eq!(names(to, cx), ["x.log", "link.log"], "it is the same file");
        }

        #[gpui_kit::test]
        fn closing_the_target_leaves_the_usual_rule(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drop_outside(from, 0, 100.0, cx);
            close(to, cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2, "a new window opened");
            assert_eq!(names(from, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn nothing_happens_if_the_tab_or_its_window_closed(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            drop_outside(from, 0, 100.0, cx);
            close_tab(from, "a.log", cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(to, cx), ["x.log"]);
            drop_outside(from, 0, 100.0, cx);
            close_tab(from, "b.log", cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2);

            for arrives in [true, false] {
                let from = open_with(logs(tmp.path(), ["e.log", "f.log"]).to_vec(), cx);
                let before = cx.windows().len();
                drop_outside(from, 0, 100.0, cx);
                close(from, cx);
                if arrives {
                    enter(to, content(to, cx), cx);
                }

                wait(200, cx);
                assert_eq!(cx.windows().len(), before - 1);
                assert_eq!(names(to, cx), ["x.log"]);
            }
        }

        #[gpui_kit::test]
        fn a_tab_being_moved_already_is_not_taken(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drop_outside(from, 1, 100.0, cx);
            request_move(from, "b.log", cx);
            enter(to, content(to, cx), cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(to, cx), ["x.log"]);
            assert_eq!(names(from, cx), ["a.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_dropped_beside_the_strip_goes_to_its_end(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let files = ["a.log", "b.log", "c.log", "d.log", "e.log", "f.log", "g.log"];
            let (from, to) = two_windows(tmp.path(), files, ["x.log", "y.log"], cx);
            let size = window_size(to, cx);
            let status_bar = point(size.width / 2.0, size.height - px(3.0));
            let mut expected = vec!["x.log", "y.log"];
            for (position, file) in across_content(size)
                .into_iter()
                .chain([status_bar])
                .zip(files)
            {
                drop_outside(from, 0, 100.0, cx);
                assert!(!is_highlighted(to, cx), "Wayland doesn't tell in time");
                enter(to, position, cx);
                expected.push(file);
                assert_eq!(order(to, cx), [expected.as_slice()], "{position:?}");
                assert!(has_focus(to, file, cx));
                draw(to, cx);
            }
        }

        #[gpui_kit::test]
        fn a_window_without_tabs_takes_one(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], [], cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(to, cx), ["a.log"]);
            assert_eq!(names(from, cx), ["b.log"]);
        }

        #[gpui_kit::test]
        fn a_joined_tab_is_searched_with_the_others(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            activate(to, cx);
            cx.dispatch_action(to, SearchAllFiles);
            settle(cx);
            to.update(cx, |_, window, cx| window.input("one", cx))
                .expect("the window is open");

            settle(cx);
            activate(from, cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            settle(cx);
            let highlighted = tab(to, "a.log", cx).read_with(cx, |tab, cx| {
                tab.log_view().read(cx).highlighted("one two").concat()
            });

            assert_eq!(highlighted, "one");
            assert_eq!(own_searches_shown(to, cx), [false, false]);
        }

        #[gpui_kit::test]
        fn a_waiting_client_follows_its_files_into_another_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log"], ["x.log", "c.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let files = logs(tmp.path(), ["b.log", "c.log"]).to_vec();
            let finished = handed_on::wait_in_client(files, false, (scope, &requests), cx);
            assert_eq!(names(from, cx), ["a.log", "b.log", "c.log"]);
            for _ in 0..2 {
                activate(from, cx);
                drop_outside(from, 1, 100.0, cx);
                enter(to, content(to, cx), cx);
            }

            assert_eq!(names(to, cx), ["x.log", "c.log", "b.log"]);
            let still_waits = Duration::from_millis(100);
            assert!(finished.recv_timeout(still_waits).is_err());
            close_tab(to, "b.log", cx);
            assert!(
                finished.recv_timeout(still_waits).is_err(),
                "the tab that was open there counts too"
            );

            close_tab(to, "c.log", cx);
            assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Ok(Ok(())));
        }

        #[gpui_kit::test]
        fn a_joined_tab_is_restored_in_its_new_window_only(first: &mut TestAppContext, second: &TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log", "b.log"], ["x.log"], first);
            drop_outside(from, 0, 100.0, first);
            enter(to, on_tab(to, 0, 0.25, first), first);
            first.run_until_parked();
            first.update(App::shutdown);

            restart(&tmp.path().join("state"), Vec::new(), second);
            let mut tabs: Vec<_> = second
                .windows()
                .into_iter()
                .map(|window| names(window, second))
                .collect();

            tabs.sort();
            assert_eq!(tabs, [vec!["a.log", "x.log"], vec!["b.log"]]);
        }

        #[gpui_kit::test]
        fn a_windows_only_tab_can_join_another(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log"], ["x.log"], cx);
            let saved = |cx: &TestAppContext| cx.update(|cx| SessionStore::global(cx).read(cx).state().windows.len());
            assert_eq!(saved(cx), 2);
            drop_outside(from, 0, 100.0, cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2, "over nothing it stays");
            assert_eq!(names(from, cx), ["a.log"]);

            drop_outside(from, 0, 100.0, cx);
            enter(to, on_tab(to, 0, 0.25, cx), cx);
            assert_eq!(cx.windows(), [to], "its window closed");
            assert_eq!(order(to, cx), [["a.log", "x.log"]]);
            assert!(has_focus(to, "a.log", cx));
            assert_eq!(saved(cx), 1);
        }

        #[gpui_kit::test]
        fn a_window_whose_only_file_is_open_in_the_target_closes(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = two_windows(tmp.path(), ["a.log"], ["a.log", "x.log"], cx);
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(cx.windows(), [to]);
            assert_eq!(names(to, cx), ["a.log", "x.log"]);
        }

        #[gpui_kit::test]
        fn an_only_tab_can_be_dragged_while_there_is_another_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let window = open_tabs(tmp.path(), ["a.log"], cx);
            cx.update(join_after_release);
            let center = on_tab(window, 0, 0.5, cx);
            let can_drag = |cx: &TestAppContext| {
                let mut cx = VisualTestContext::from_window(window, cx);
                cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
                move_to(&mut cx, center + point(px(10.0), px(0.0)), LEFT);
                let dragged = drag_active(&mut cx);
                release(&mut cx, center);
                dragged
            };

            assert!(!can_drag(cx));
            let other = open_with(logs(tmp.path(), ["x.log"]).to_vec(), cx);
            assert!(can_drag(cx));
            close(other, cx);
            assert!(!can_drag(cx));
        }

        #[gpui_kit::test]
        fn dragging_an_only_tab_highlights_nothing_in_its_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, _) = two_windows(tmp.path(), ["a.log"], ["x.log"], cx);
            let mut visual = VisualTestContext::from_window(from, cx);
            pick_up(&mut visual, 0);
            let position = content(from, cx);
            move_to(&mut visual, position, LEFT);
            assert!(!is_highlighted(from, cx));
            release(&mut visual, position);
            assert_eq!(order(from, cx), [["a.log"]]);
        }

        #[gpui_kit::test]
        fn a_client_that_waits_for_an_emptied_window_returns(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (_, to) = two_windows(tmp.path(), ["a.log"], ["x.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let finished = handed_on::wait_in_client(Vec::new(), true, (scope, &requests), cx);
            let from = cx.update(|cx| most_recent(cx)).expect("a window");
            let files = logs(tmp.path(), ["b.log"]);
            let app = view(from, cx);
            from.update(cx, |_, window, cx| {
                app.update(cx, |app, cx| {
                    app.open_resolved_files(ResolvedFile::unresolved(files.to_vec()), window, cx)
                });
            })
            .expect("the window is open");

            cx.run_until_parked();
            let still_waits = Duration::from_millis(100);
            assert!(finished.recv_timeout(still_waits).is_err());
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(names(to, cx), ["x.log", "b.log"]);
            assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Ok(Ok(())));
        }

        #[gpui_kit::test]
        fn a_waiting_client_follows_an_only_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (_, to) = two_windows(tmp.path(), ["a.log"], ["x.log"], cx);
            let (scope, (server, requests)) = handed_on::serve_scope();
            server.mark_ready();
            let file = logs(tmp.path(), ["b.log"]).to_vec();
            let finished = handed_on::wait_in_client(file, true, (scope, &requests), cx);
            let from = cx.update(|cx| most_recent(cx)).expect("a window");
            drop_outside(from, 0, 100.0, cx);
            enter(to, content(to, cx), cx);
            assert_eq!(cx.windows().len(), 2);
            let still_waits = Duration::from_millis(100);
            assert!(finished.recv_timeout(still_waits).is_err());
            close_tab(to, "b.log", cx);
            assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Ok(Ok(())));
        }

        fn side_by_side<const N: usize, const M: usize>(
            dir: &Path,
            from: [&str; N],
            to: [&str; M],
            cx: &mut TestAppContext,
        ) -> (AnyWindowHandle, AnyWindowHandle) {
            let from = logs(dir, from).to_vec();
            let to = logs(dir, to).to_vec();
            cx.executor().allow_parking();
            start(&dir.join("state"), cx);
            cx.update(|cx| stand_in::install(Targeting::ByPosition, cx));
            let [from, to] =
                [(from, 0.0), (to, 910.0)].map(|(files, x)| open_in_place(files, rect(x, 50.0, 900.0, 600.0), cx));

            activate(from, cx);
            (from, to)
        }

        fn open_in_place(files: Vec<PathBuf>, bounds: Bounds<Pixels>, cx: &mut TestAppContext) -> AnyWindowHandle {
            cx.update(|cx| {
                let placement = Placement {
                    bounds: WindowBounds::Windowed(bounds),
                    display: cx.primary_display().map(|display| display.id()),
                };

                let files = StartupFiles::new(files, cx);
                open_at(placement, Content::Files(files), Vec::new(), cx);
            });

            cx.run_until_parked();
            let window = cx.update(|cx| most_recent(cx)).expect("a window opened");
            activate(window, cx);
            draw(window, cx);
            window
        }

        fn drag_over(
            from: AnyWindowHandle,
            ix: usize,
            to: AnyWindowHandle,
            position: Point<Pixels>,
            cx: &TestAppContext,
        ) -> Point<Pixels> {
            let origin = |window| VisualTestContext::from_window(window, cx).update(|window, _| window.bounds().origin);
            let outside = origin(to) + position - origin(from);
            let mut cx = VisualTestContext::from_window(from, cx);
            pick_up(&mut cx, ix);
            move_to(&mut cx, outside, LEFT);
            outside
        }

        fn drop_over(
            from: AnyWindowHandle,
            ix: usize,
            to: AnyWindowHandle,
            position: Point<Pixels>,
            cx: &TestAppContext,
        ) {
            let outside = drag_over(from, ix, to, position, cx);
            release(&mut VisualTestContext::from_window(from, cx), outside);
        }

        #[gpui_kit::test]
        fn a_tab_joins_the_window_at_its_position(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            drop_over(from, 0, to, on_tab(to, 0, 0.25, cx), cx);
            assert_eq!(order(to, cx), [["a.log", "x.log"]]);
            assert!(has_focus(to, "a.log", cx));
            drop_over(from, 0, to, on_tab(to, 0, 0.75, cx), cx);
            assert_eq!(order(to, cx), [["a.log", "b.log", "x.log"]]);
            drop_over(from, 0, to, content(to, cx), cx);
            assert_eq!(cx.windows(), [to], "the window left empty closed");
            assert_eq!(names(to, cx).len(), 4);
        }

        #[gpui_kit::test]
        fn a_tab_released_beside_every_window_gets_its_own(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            let below = point(px(300.0), px(700.0));
            drop_over(from, 0, to, below, cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(from, cx), ["b.log", "c.log"]);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_does_not_join_a_covered_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            cx.update(|cx| cx.global_mut::<stand_in::System>().covered = true);
            drop_over(from, 0, to, content(to, cx), cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_released_by_a_fast_pointer_joins(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            let outside = drag_over(from, 0, to, on_tab(to, 0, 0.25, cx), cx);
            cx.update(|cx| cx.global_mut::<stand_in::System>().covered = true);
            release(&mut VisualTestContext::from_window(from, cx), outside);
            assert_eq!(order(to, cx), [["a.log", "x.log"]]);
            assert_eq!(cx.windows().len(), 2);
        }

        #[gpui_kit::test]
        fn a_tab_released_beside_the_last_target_gets_its_own_window(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drag_over(from, 0, to, content(to, cx), cx);
            let mut visual = VisualTestContext::from_window(from, cx);
            let beside = below(&mut visual, 100.0);
            release(&mut visual, beside);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_joins_the_front_one_of_two_windows(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, back) = side_by_side(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            let front = open_in_place(
                logs(tmp.path(), ["y.log"]).to_vec(),
                rect(1000.0, 50.0, 800.0, 600.0),
                cx,
            );

            activate(from, cx);
            drop_over(from, 0, back, content(back, cx), cx);
            assert_eq!(names(front, cx), ["y.log", "a.log"]);
            activate(back, cx);
            activate(from, cx);
            drop_over(from, 0, back, content(back, cx), cx);
            assert_eq!(names(back, cx), ["x.log", "b.log"]);
        }

        #[gpui_kit::test]
        fn a_dialog_in_the_window_at_the_pointer_keeps_the_tab_out(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            cx.dispatch_action(to, About);
            cx.run_until_parked();
            drop_over(from, 0, to, content(to, cx), cx);
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(names(from, cx).len(), 2);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        fn right_side(window: AnyWindowHandle, cx: &TestAppContext) -> Point<Pixels> {
            let size = window_size(window, cx);
            point(size.width - px(20.0), size.height / 2.0)
        }

        fn shows_preview(window: AnyWindowHandle, cx: &TestAppContext) -> bool {
            draw(window, cx);
            VisualTestContext::from_window(window, cx).update(|window, _| window.try_find("tab-drag-preview").is_some())
        }

        #[gpui_kit::test]
        fn the_window_at_the_pointer_shows_that_it_takes_the_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let files = ["a.log", "b.log", "c.log", "d.log", "e.log", "f.log"];
            let (from, to) = side_by_side(tmp.path(), files, ["x.log"], cx);
            let mut expected = vec!["x.log"];
            for (position, file) in across_content(window_size(to, cx)).into_iter().zip(files) {
                let outside = drag_over(from, 0, to, position, cx);
                assert!(is_highlighted(to, cx), "{position:?}");
                assert!(shows_preview(to, cx));
                assert!(!is_highlighted(from, cx));
                assert!(!shows_preview(from, cx));
                release(&mut VisualTestContext::from_window(from, cx), outside);
                expected.push(file);
                assert_eq!(order(to, cx), [expected.as_slice()], "{position:?}");
                assert!(has_focus(to, file, cx));
                assert!(!is_highlighted(to, cx));
                activate(from, cx);
            }
        }

        #[gpui_kit::test]
        fn a_tab_over_the_strip_shades_no_content(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drag_over(from, 0, to, on_tab(to, 0, 0.25, cx), cx);
            assert!(shows_preview(to, cx));
            assert!(!is_highlighted(to, cx));
        }

        #[gpui_kit::test]
        fn a_window_the_pointer_left_shows_no_drop(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            drag_over(from, 0, to, right_side(to, cx), cx);
            assert!(is_highlighted(to, cx));
            let mut visual = VisualTestContext::from_window(from, cx);
            let beside = below(&mut visual, 100.0);
            move_to(&mut visual, beside, LEFT);
            assert!(drag_active(&mut visual));
            assert!(!is_highlighted(to, cx));
            assert!(!shows_preview(to, cx));
            assert!(shows_preview(from, cx));
        }

        #[gpui_kit::test]
        fn a_cancelled_drag_leaves_no_highlight_behind(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            let mut visual = VisualTestContext::from_window(from, cx);
            drag_over(from, 0, to, right_side(to, cx), cx);
            assert!(is_highlighted(to, cx));
            visual.simulate_keystrokes("escape");
            assert!(!drag_active(&mut visual));
            assert!(!is_highlighted(to, cx));
            assert_eq!(names(from, cx).len(), 2);
            pick_up(&mut visual, 0);
            assert!(!is_highlighted(to, cx), "nor during the next drag");
        }

        #[gpui_kit::test]
        fn a_dropped_tab_leaves_no_highlight_behind(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log", "c.log"], ["x.log"], cx);
            drop_over(from, 0, to, right_side(to, cx), cx);
            assert_eq!(order(to, cx), [["x.log", "a.log"]]);
            assert!(!is_highlighted(to, cx));
            pick_up(&mut VisualTestContext::from_window(from, cx), 0);
            assert!(!is_highlighted(to, cx), "nor during the next drag");
        }

        #[gpui_kit::test]
        fn a_window_with_a_dialog_shows_no_drop(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            cx.dispatch_action(to, About);
            cx.run_until_parked();
            drag_over(from, 0, to, right_side(to, cx), cx);
            assert!(!is_highlighted(to, cx));
            assert!(!shows_preview(to, cx));
            assert!(shows_preview(from, cx));
        }

        #[gpui_kit::test]
        fn a_target_that_closes_during_the_drag_is_left_alone(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = side_by_side(tmp.path(), ["a.log", "b.log"], ["x.log"], cx);
            let outside = drag_over(from, 0, to, content(to, cx), cx);
            to.update(cx, |_, window, _| window.remove_window())
                .expect("the window is open");

            cx.run_until_parked();
            let mut visual = VisualTestContext::from_window(from, cx);
            move_to(&mut visual, outside, LEFT);
            assert!(shows_preview(from, cx));
            release(&mut visual, outside);
            assert_eq!(names(from, cx), ["b.log"]);
            assert_eq!(cx.windows().len(), 2, "the tab got a window of its own");
        }

        fn to_be_confirmed<const N: usize>(
            dir: &Path,
            from: [&str; N],
            cx: &mut TestAppContext,
        ) -> (AnyWindowHandle, AnyWindowHandle) {
            let windows = side_by_side(dir, from, ["x.log"], cx);
            cx.update(|cx| stand_in::install(Targeting::Confirmed, cx));
            draw(windows.0, cx);
            windows
        }

        #[gpui_kit::test]
        fn a_confirmed_tab_goes_where_it_was_released(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = to_be_confirmed(tmp.path(), ["a.log", "b.log", "c.log"], cx);
            let right = right_side(to, cx);
            let outside = drag_over(from, 0, to, right, cx);
            assert!(is_highlighted(to, cx));
            release(&mut VisualTestContext::from_window(from, cx), outside);
            assert_eq!(names(from, cx).len(), 3, "until the pointer confirms it");
            assert!(!is_highlighted(to, cx));
            enter(to, right - point(px(15.0), px(0.0)), cx);
            assert_eq!(order(to, cx), [["x.log", "a.log"]]);

            let before = on_tab(to, 0, 0.4, cx);
            drop_over(from, 0, to, before, cx);
            enter(to, on_tab(to, 0, 0.6, cx), cx);
            assert_eq!(
                order(to, cx),
                [["b.log", "x.log", "a.log"]],
                "where it was released"
            );

            wait(200, cx);
            assert_eq!(cx.windows().len(), 2);
        }

        #[gpui_kit::test]
        fn a_pointer_far_from_the_release_confirms_nothing(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = to_be_confirmed(tmp.path(), ["a.log", "b.log"], cx);
            let released = content(to, cx);
            drop_over(from, 0, to, released, cx);
            let scale = VisualTestContext::from_window(to, cx).update(|window, _| window.scale_factor());
            enter(to, released + point(px(50.0 / scale), px(0.0)), cx);
            assert_eq!(names(to, cx), ["x.log"]);
            assert_eq!(names(from, cx), ["b.log"]);
            assert_eq!(cx.windows().len(), 3, "the tab got a window of its own");
        }

        #[gpui_kit::test]
        fn a_window_the_pointer_does_not_confirm_gets_no_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = to_be_confirmed(tmp.path(), ["a.log", "b.log"], cx);
            drop_over(from, 0, to, content(to, cx), cx);
            wait(149, cx);
            assert_eq!(cx.windows().len(), 2);
            wait(1, cx);
            assert_eq!(cx.windows().len(), 3);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn a_tab_joins_the_window_that_is_really_in_front(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, raised) = to_be_confirmed(tmp.path(), ["a.log", "b.log"], cx);
            let bounds = rect(910.0, 50.0, 900.0, 600.0);
            let proposed = open_in_place(logs(tmp.path(), ["y.log"]).to_vec(), bounds, cx);
            activate(from, cx);
            let position = right_side(raised, cx);
            let outside = drag_over(from, 0, raised, position, cx);
            assert!(is_highlighted(proposed, cx), "it was active last");
            release(&mut VisualTestContext::from_window(from, cx), outside);
            enter(raised, position, cx);
            assert_eq!(names(proposed, cx), ["y.log"]);
            assert_eq!(order(raised, cx), [["x.log", "a.log"]], "at the end");
        }

        #[gpui_kit::test]
        fn a_confirmed_window_with_a_dialog_gets_no_tab(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let (from, to) = to_be_confirmed(tmp.path(), ["a.log", "b.log"], cx);
            cx.dispatch_action(to, About);
            cx.run_until_parked();
            let position = content(to, cx);
            drop_over(from, 0, to, position, cx);
            enter(to, position, cx);
            wait(200, cx);
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(names(from, cx).len(), 2);
            assert_eq!(names(to, cx), ["x.log"]);
        }

        #[gpui_kit::test]
        fn other_systems_open_a_new_window_at_once(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let from = open_tabs(tmp.path(), ["a.log", "b.log"], cx);
            open_with(logs(tmp.path(), ["x.log"]).to_vec(), cx);
            activate(from, cx);
            drop_outside(from, 0, 100.0, cx);
            assert_eq!(cx.windows().len(), 3);
        }
    }

    #[test]
    fn a_client_waits_for_its_tabs_in_whichever_window_they_are() {
        let [here, there] = [1_u64, 2].map(WindowId::from);
        let [a, b, other] = [11_u64, 12, 13].map(EntityId::from);
        let two_files = || WaitsFor::Tabs(HashSet::from([(here, a), (there, b)]));

        let mut waits_for = two_files();
        assert!(waits_for.tabs_changed(here, &HashSet::from([a, other])));
        assert_eq!(waits_for, two_files(), "both are still open");
        assert!(waits_for.tabs_changed(here, &HashSet::from([other])));
        assert!(!waits_for.tabs_changed(there, &HashSet::new()));

        let mut waits_for = two_files();
        assert!(
            waits_for.window_closed(there),
            "the other file is still open"
        );
        assert!(!waits_for.window_closed(here));
    }

    #[test]
    fn a_client_waits_for_a_moved_tab_in_its_new_window() {
        let [here, there] = [1_u64, 2].map(WindowId::from);
        let [a, b, moved] = [11_u64, 12, 13].map(EntityId::from);
        let mut waits_for = WaitsFor::Tabs(HashSet::from([(here, a)]));
        waits_for.tab_moved((here, b), (there, moved));
        assert_eq!(waits_for, WaitsFor::Tabs(HashSet::from([(here, a)])));
        waits_for.tab_moved((here, a), (there, moved));
        assert!(waits_for.tabs_changed(here, &HashSet::new()));
        assert!(!waits_for.window_closed(there));

        let mut waits_for = WaitsFor::Window(here);
        waits_for.tab_moved((here, a), (there, moved));
        assert_eq!(waits_for, WaitsFor::Window(here));
    }

    #[test]
    fn a_client_without_files_waits_for_its_window() {
        let [here, there] = [1_u64, 2].map(WindowId::from);
        let mut waits_for = WaitsFor::Window(here);
        assert!(waits_for.tabs_changed(here, &HashSet::new()));
        assert!(waits_for.window_closed(there));
        assert!(!waits_for.window_closed(here));
    }

    #[gpui_kit::test]
    fn a_window_from_a_missing_display_opens_in_the_usual_place(cx: &TestAppContext) {
        let geometry = WindowGeometry {
            x: -3000.0,
            y: 50.0,
            width: 700.0,
            height: 500.0,
            maximized: false,
        };

        cx.update(|cx| {
            let usual = default_window_bounds(None, cx);
            let place = |display| saved_placement(geometry.clone(), display, cx).bounds;
            assert_eq!(
                place(Some("no such display")),
                WindowBounds::Windowed(usual)
            );
            assert_eq!(
                place(None),
                WindowBounds::Windowed(geometry.clone().bounds())
            );
        });
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn screen(id: u64, x: f32) -> Screen {
        Screen {
            id: DisplayId::new(id),
            bounds: rect(x, 0.0, 1920.0, 1080.0),
            visible: rect(x, 30.0, 1920.0, 1000.0),
        }
    }

    #[test]
    fn a_window_for_a_released_tab_is_kept_on_the_display_under_the_pointer() {
        let screens = [screen(1, 0.0), screen(2, 1920.0)];
        let place = |x: f32, y: f32| {
            let pointer = point(px(x + 50.0), px(y + 10.0));
            placed_among_displays(rect(x, y, 800.0, 600.0), pointer, &screens)
                .map(|placement| (placement.bounds.get_bounds(), placement.display))
        };

        let on = |id: u64, x: f32, y: f32| Some((rect(x, y, 800.0, 600.0), Some(DisplayId::new(id))));
        assert_eq!(place(300.0, 200.0), on(1, 300.0, 200.0));
        assert_eq!(place(-20.0, 5.0), on(1, 0.0, 30.0));
        assert_eq!(place(1700.0, 900.0), on(1, 1120.0, 430.0));
        assert_eq!(place(2100.0, 200.0), on(2, 2100.0, 200.0));
        assert_eq!(
            place(1900.0, 200.0),
            on(2, 1920.0, 200.0),
            "the pointer decides, not the window's corner"
        );
        assert_eq!(place(-500.0, 200.0), None, "on no display");
    }

    #[test]
    fn a_window_for_a_released_tab_is_no_larger_than_the_display() {
        let placement = placed_among_displays(
            rect(100.0, 100.0, 3000.0, 2000.0),
            point(px(150.0), px(110.0)),
            &[screen(1, 0.0)],
        );

        assert_eq!(
            placement.map(|placement| placement.bounds.get_bounds()),
            Some(screen(1, 0.0).visible)
        );
    }

    #[test]
    fn a_tab_released_off_the_only_known_display_keeps_its_position() {
        let place = |x: f32, y: f32| {
            let pointer = point(px(x + 50.0), px(y + 10.0));
            let placement = placed_from_display(rect(x, y, 800.0, 600.0), pointer, screen(7, 0.0));
            assert_eq!(placement.display, Some(DisplayId::new(7)));
            placement.bounds.get_bounds()
        };

        assert_eq!(place(1700.0, 900.0), rect(1120.0, 430.0, 800.0, 600.0));
        assert_eq!(place(2100.0, -300.0), rect(2100.0, -300.0, 800.0, 600.0));
    }

    #[test]
    fn a_new_window_is_offset_and_stays_on_the_screen() {
        let visible = Bounds::new(point(px(0.0), px(30.0)), size(px(1920.0), px(1050.0)));
        let window = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(1200.0), px(800.0)));
        assert_eq!(
            cascaded(window(100.0, 100.0), Some(visible)),
            window(128.0, 128.0)
        );
        assert_eq!(
            cascaded(window(700.0, 100.0), Some(visible)),
            window(0.0, 30.0),
            "it would leave the screen"
        );
        assert_eq!(cascaded(window(700.0, 100.0), None), window(728.0, 128.0));
        let large = Bounds::new(point(px(0.0), px(30.0)), size(px(3000.0), px(2000.0)));
        assert_eq!(cascaded(large, Some(visible)), visible);
    }
}
