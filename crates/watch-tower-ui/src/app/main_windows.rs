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
//! The main windows of the process: opening them, knowing which one was used
//! last, and quitting once nothing is left open. The Settings window isn't a
//! main window, but the application stays open while it is.
//!
//! When this process is the server, files that clients send arrive through
//! [`open_for_client`]. GPUI opens a window in a later
//! turn of the main thread, so a request may join a window that is still being
//! opened; its tabs are added, and its client told, once that window exists.

use crate::app::application::{ResolvedFile, StartupFiles, WatchTower};
use crate::app::single_window;
use crate::commands::menus;
use crate::session::file_session_panel;
use crate::session_state::{SavedWindow, SessionStore, WindowGeometry, WindowKey};
use crate::settings;
use crate::style::{
    TAB_STRIP_IS_TITLE_BAR, TRAFFIC_LIGHT_POSITION, WINDOW_HAS_MENU_BAR, WINDOW_MIN_SIZE, default_window_bounds,
};
use gpui_kit::component::dock::DockAreaState;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, DisplayId, EntityId, Global, Pixels, PlatformDisplay,
    TitlebarOptions, WeakEntity, WindowBounds, WindowId, WindowOptions, point, px,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use tracing::{debug, error, info, trace};
use watch_tower_ipc::server::{ActiveRequest, Server, WaitGuard};
use watch_tower_localization::translate;
use watch_tower_platform as app_icon;

/// How far a new window is moved from the last one, so it doesn't hide it.
const CASCADE_OFFSET: Pixels = px(28.0);

/// How long after raising a window it is checked, and asks for attention if
/// the system kept it in the background.
const ATTENTION_DELAY: Duration = Duration::from_millis(500);

/// Files a client sent, waiting for a window being opened.
type Pending = (Vec<ResolvedFile>, ActiveRequest);

/// A client that waits until the tabs of its files are closed.
#[derive(Debug)]
struct FileWaiter {
    /// The tabs not closed yet. Empty for a client without files, which
    /// waits for the whole window.
    tabs: HashSet<EntityId>,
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
    /// The open windows, the most recently active first.
    by_activity: Vec<AnyWindowHandle>,
    /// What each window is saved as.
    keys: HashMap<WindowId, WindowKey>,
    /// The view of each window.
    views: HashMap<WindowId, WeakEntity<WatchTower>>,
    /// The windows that were asked for and don't exist yet, with the requests
    /// that wait for them: GPUI opens a window in a later turn of the main
    /// thread.
    opening: Vec<(u64, Joins)>,
    last_opening: u64,
    /// For each window, the clients that wait for some of its tabs, or for
    /// the window itself, to close.
    waiters: HashMap<WindowId, Vec<FileWaiter>>,
    /// Whether the windows the application starts with were opened.
    started: bool,
    /// Requests received and not yet carried out.
    in_flight: usize,
    /// The server, if this process is it.
    server: Option<Server>,
}

impl Global for MainWindows {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    bounds: WindowBounds,
    display: Option<DisplayId>,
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
        windows.views.remove(&id);
        // Tells the clients that waited for this window or its tabs.
        drop(windows.waiters.remove(&id));
        // Quitting doesn't come here, so the windows open then stay saved.
        let key = windows.keys.remove(&id);
        let before = windows.open.len();
        windows
            .open
            .retain(|window| window.handle.window_id() != id);
        if windows.open.len() != before {
            update_menu(cx);
        }
        if let Some(key) = key {
            SessionStore::global(cx).update(cx, |session, _| session.remove_window(key));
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
}

pub fn mark_active(window: AnyWindowHandle, cx: &mut App) {
    let windows = cx.default_global::<MainWindows>();
    windows.by_activity.retain(|other| *other != window);
    windows.by_activity.insert(0, window);
    if let Some(&key) = windows.keys.get(&window.window_id()) {
        SessionStore::global(cx).update(cx, |session, _| session.raise_window(key));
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

/// Lists the windows in the Window menu again. macOS keeps its list itself.
fn update_menu(cx: &mut App) {
    if WINDOW_HAS_MENU_BAR {
        cx.defer(menus::rebuild);
    }
}

#[must_use]
pub fn most_recent(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindows>()?.by_activity.first().copied()
}

fn is_unused(cx: &App) -> bool {
    let windows = cx.global::<MainWindows>();
    cx.windows().is_empty()
        && windows.opening.is_empty()
        && windows.in_flight == 0
        && !windows.server.as_ref().is_some_and(Server::has_pending)
        && !settings::is_opening(cx)
}

/// Quits if nothing is open any more. GPUI can do this itself, but it doesn't
/// know about windows that are still being opened, or files handed on.
pub fn quit_if_unused(cx: &App) {
    if is_unused(cx) {
        info!("No window is open or being opened; quitting");
        quit(cx);
    }
}

/// Ends the application. The server is marked as shutting down in the same
/// turn, as GPUI quits only in a later one: a request answered in between
/// would have its files disappear with the process.
pub fn quit(cx: &App) {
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
/// that a server whose client went away leaves nothing behind.
pub fn quit_if_idle_later(cx: &App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(watch_tower_ipc::limits::IDLE)
            .await;
        cx.update(|cx| quit_if_unused(cx));
    })
    .detach();
}

#[derive(Debug)]
enum Content {
    Files(StartupFiles),
    Layout(Option<Box<DockAreaState>>),
}

/// Opens the windows the application starts with: those that were open when it
/// last quit, or one for `files` if there are any, which replaces them.
pub fn open_first(files: StartupFiles, cx: &mut App) {
    cx.default_global::<MainWindows>().started = true;
    let saved = SessionStore::global(cx).update(cx, |session, _| session.take_windows());
    if saved.is_empty() || !files.is_empty() {
        open(files, cx);
        return;
    }
    restore(saved, Vec::new(), cx);
}

fn restore(saved: Vec<SavedWindow>, mut pending: Vec<Pending>, cx: &mut App) {
    info!(
        windows = saved.len(),
        "Restoring the windows of the last run"
    );
    let last = saved.len().saturating_sub(1);
    for (ix, window) in saved.into_iter().enumerate() {
        let placement = match window.geometry {
            Some(geometry) => saved_placement(geometry, window.display.as_deref(), cx),
            None => placement(cx),
        };
        // The last one was in front; a request that started this joins it.
        let joins = if ix == last {
            std::mem::take(&mut pending)
        } else {
            Vec::new()
        };
        open_at(
            placement,
            Content::Layout(window.layout.map(Box::new)),
            joins,
            cx,
        );
    }
}

/// Opens files that a client sent: in the current window, in a window being
/// opened, or in a new one if the request asks for it or has no files. The
/// first request without files restores the windows of the last run, as a start
/// without files does; one with files replaces them.
///
/// Call this in the turn that started the request, so that the window can't
/// change in between.
pub fn open_for_client(files: Vec<ResolvedFile>, request: ActiveRequest, cx: &mut App) {
    let windows = cx.default_global::<MainWindows>();
    let first = !std::mem::replace(&mut windows.started, true) && windows.open.is_empty();
    if first {
        let saved = SessionStore::global(cx).update(cx, |session, _| session.take_windows());
        if files.is_empty() && !request.wait_until_closed && !saved.is_empty() {
            restore(saved, vec![(files, request)], cx);
            return;
        }
    }
    if !request.new_window && !files.is_empty() {
        let target = most_recent(cx).and_then(|handle| {
            let view = cx
                .global::<MainWindows>()
                .views
                .get(&handle.window_id())?
                .clone();
            Some((handle, view))
        });
        if let Some((handle, view)) = target {
            let opened = handle.update(cx, |_, window, cx| {
                view.update(cx, |this, cx| this.open_resolved_files(files, window, cx))
            });
            if let Ok(Ok(tabs)) = opened {
                add_waiter(handle.window_id(), tabs, request.opened(), cx);
                raise(handle, cx);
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
        if let Some(joins) = joins
            && let Some(waiting) = joins.borrow_mut().as_mut()
        {
            debug!("Joining a window being opened");
            waiting.push((files, request));
            return;
        }
    }
    let placement = placement(cx);
    open_at(placement, Content::Layout(None), vec![(files, request)], cx);
}

/// Keeps the guard of a client that waits until `tabs` are closed, or, if
/// there are none, until the window is.
fn add_waiter(window: WindowId, tabs: Vec<EntityId>, guard: WaitGuard, cx: &mut App) {
    if !guard.is_waited_on() {
        return;
    }
    let tabs: HashSet<EntityId> = tabs.into_iter().collect();
    debug!(tabs = tabs.len(), "A client waits for its tabs to close");
    cx.global_mut::<MainWindows>()
        .waiters
        .entry(window)
        .or_default()
        .push(FileWaiter {
            tabs,
            _guard: guard,
        });
}

/// Notes which tabs `window` still has. A client whose tabs are all closed is
/// told so.
pub fn tabs_changed(window: WindowId, open: &HashSet<EntityId>, cx: &mut App) {
    if !cx.has_global::<MainWindows>() {
        return;
    }
    let Some(waiters) = cx.global_mut::<MainWindows>().waiters.get_mut(&window) else {
        return;
    };
    waiters.retain_mut(|waiter| {
        if waiter.tabs.is_empty() {
            return true;
        }
        waiter.tabs.retain(|tab| open.contains(tab));
        let done = waiter.tabs.is_empty();
        if done {
            debug!("The tabs a client waited for are closed");
        }
        !done
    });
}

/// Brings a window to the front for files a client sent. The system may
/// keep it in the background; it then asks for attention instead.
fn raise(handle: AnyWindowHandle, cx: &mut App) {
    cx.activate(true);
    single_window::bring_to_front(Some(handle), cx);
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
fn finish_requests(pending: Vec<Pending>, window: &gpui_kit::Window, cx: &mut gpui_kit::Context<WatchTower>) {
    if pending.is_empty() {
        return;
    }
    cx.defer_in(window, move |this, window, cx| {
        let handle = window.window_handle();
        for (files, request) in pending {
            let tabs = this.open_resolved_files(files, window, cx);
            add_waiter(handle.window_id(), tabs, request.opened(), cx);
        }
        cx.defer(move |cx| raise(handle, cx));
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
        layout: match &content {
            Content::Files(_) => None,
            Content::Layout(layout) => layout.as_deref().cloned(),
        },
        ..SavedWindow::default()
    };
    let key = SessionStore::global(cx).update(cx, |session, _| session.add_window(saved));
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
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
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
                Content::Layout(Some(layout)) => WatchTower::restore_layout(*layout, window, cx),
                Content::Layout(None) => {}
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
            if let Err(err) = result {
                error!(error = %err, "Failed to open a main window");
                for (_, request) in joins.borrow_mut().take().unwrap_or_default() {
                    request.window_failed("the window couldn't be opened");
                }
                SessionStore::global(cx).update(cx, |session, _| session.remove_window(key));
                if is_unused(cx) && cx.global::<MainWindows>().server.is_none() {
                    // Without a window there is nothing to show the error in, and on
                    // macOS quitting doesn't return to `main`, so report it and exit.
                    eprintln!("Watch Tower couldn't open its window: {err:#}");
                    std::process::exit(1);
                }
            }
            quit_if_unused(cx);
        });
    })
    .detach();
}

/// The first window goes where the last one was when the application was used
/// before, and any other goes next to the most recently active one.
fn placement(cx: &mut App) -> Placement {
    let saved = SessionStore::global(cx).read(cx).state().window.clone();
    let beside = most_recent(cx).and_then(|handle| {
        handle
            .update(cx, |_, window, cx| {
                // A maximized window's own bounds fill the screen. The saved
                // ones are those it had before.
                let bounds = match &saved {
                    Some(saved) if window.is_maximized() => saved.clone().bounds(),
                    _ => window.window_bounds().get_bounds(),
                };
                (bounds, window.display(cx))
            })
            .ok()
    });
    if let Some((bounds, display)) = beside {
        let visible = display.as_ref().map(|display| display.visible_bounds());
        return Placement {
            bounds: WindowBounds::Windowed(cascaded(bounds, visible)),
            display: display.map(|display| display.id()),
        };
    }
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
    use crate::state::AppState;
    use gpui_kit::{TestAppContext, size};
    use std::path::{Path, PathBuf};
    use watch_tower_config::AppConfig;

    fn start(state_dir: &Path, cx: &TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AppState::new(AppConfig::default()));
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
        cx.executor().allow_parking();
        start(state_dir, cx);
        cx.update(|cx| {
            let files = StartupFiles::new(files, cx);
            open_first(files, cx);
        });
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
    fn files_on_the_command_line_replace_the_saved_windows(first: &TestAppContext, second: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let [a, b, c] = logs(tmp.path(), ["a.log", "b.log", "c.log"]);
        first.executor().allow_parking();
        let state_dir = tmp.path().join("state");
        start(&state_dir, first);
        open_with(vec![a], first);
        open_with(vec![b], first);
        restart(&state_dir, vec![c], second);
        let titles = titles(second);
        assert_eq!(titles.len(), 1);
        assert!(titles[0].contains("c.log"), "{titles:?}");
        let saved = crate::session_state::SessionState::load_from(&state_dir);
        assert_eq!(saved.windows.len(), 1, "the others are forgotten");
    }

    mod handed_on {
        use super::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::mpsc;
        use watch_tower_ipc::client::{self, Opened};
        use watch_tower_ipc::scope::Scope;
        use watch_tower_ipc::server::{self, Requests, Start};

        fn serve() -> (Server, Requests) {
            serve_scope().1
        }

        fn serve_scope() -> (Scope, (Server, Requests)) {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            // Repeats from run to run, so that endpoint files don't pile up on macOS.
            let dir = format!(
                "/watch-tower-ui-test/{}",
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let scope = watch_tower_ipc::scope::current(Path::new(&dir));
            let server::Bind::Bound(endpoint) = server::bind(&scope).expect("bind") else {
                panic!("already running");
            };
            (scope, endpoint.start().expect("start"))
        }

        fn send(files: Vec<PathBuf>, new_window: bool, (server, requests): &(Server, Requests), cx: &TestAppContext) {
            server.open_own_files(files.clone(), new_window);
            let Ok(request) = requests.try_recv() else {
                panic!("no request");
            };
            let Start::Started(active) = request.start() else {
                panic!("not started");
            };
            cx.update(|cx| open_for_client(ResolvedFile::unresolved(files), active, cx));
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
        fn a_waiting_client_returns_when_its_tab_closes(cx: &mut TestAppContext) {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let [a, b] = logs(tmp.path(), ["a.log", "b.log"]);
            cx.executor().allow_parking();
            start(&tmp.path().join("state"), cx);
            let (scope, (server, requests)) = serve_scope();
            server.mark_ready();
            let window = open_with(vec![b], cx);

            let (done, finished) = mpsc::channel();
            let files = client::OpenFiles {
                paths: vec![a.clone()],
                new_window: false,
                wait_until_closed: true,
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
            let request = requests.recv_blocking().expect("a request");
            let Start::Started(active) = request.start() else {
                panic!("not started");
            };
            cx.update(|cx| open_for_client(ResolvedFile::unresolved(vec![a]), active, cx));
            cx.run_until_parked();
            assert_eq!(titles(cx).len(), 1, "the file went to the open window");
            assert!(
                finished.recv_timeout(Duration::from_millis(100)).is_err(),
                "the tab is still open"
            );

            let view = cx.update(|cx| cx.global::<MainWindows>().views[&window.window_id()].clone());
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| this.close_active_tab(window, cx))
                })
                .expect("the window is open")
                .expect("the view is open");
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
