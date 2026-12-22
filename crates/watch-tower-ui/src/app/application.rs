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

use crate::app::empty_state::EmptyStateView;
use crate::app::main_windows;
use crate::app::menu_bar::MenuBar;
use crate::app::status_bar::{render_status_bar, updated_label};
use crate::commands::actions::{
    About, ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ClearRecentFiles, CloseActiveTab, JumpToBottom, JumpToTop, NextTab, OpenFile,
    OpenRecentFile, PreviousTab, RemoveRecentFile, SearchAllFiles, ToggleTailFollow,
};
use crate::controls::{display_file_name, display_path};
use crate::search::all_files::{AllFilesSearch, Dismissed, HighlightEvent};
use crate::search::pane::{AllFilesToggled, SavedSearch};
use crate::search::results::{OpenResult, ResultFile};
use crate::session::file_session_panel::{FileSessionPanel, SearchPaneResized, search_pane_height};
use crate::session::log_output_view::SearchMatcher;
use crate::session::tab_bar::{WatchTowerSkin, tab_labels};
use crate::session_state::{RecentFile, SessionStore, WindowGeometry, WindowKey};
use crate::state::AppState;
use crate::style::{
    CONFIG_NOTIFICATION_WIDTH, SEARCH_PANE_HEIGHT, STATUS_BAR_HEIGHT, TAB_BAR_HEIGHT, WINDOW_HAS_MENU_BAR,
    default_window_bounds,
};
use crate::theme;
use crate::window_frame::{TitleBarSide, tab_strip_is_title_bar, window_buttons, window_drag_region};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    DockArea, DockAreaState, DockEvent, DockPlacement, DockSkin, InsertTarget, PaneRef, PaneTree, PanelId, PanelStyle,
    panel_handle,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme, Placement, Selectable as _, Sizable as _, ThemeMode, h_flex, v_flex, window_corner_radii,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Div, Entity, EntityId, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, Stateful,
    Styled as _, Subscription, Task, WeakEntity, Window, WindowBounds, div,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tracing::{debug, error, info, trace};
use watch_tower_config::OpenFilesIn;
use watch_tower_config::error_field;
use watch_tower_localization::{isolate, translate};

/// How long the window must stay still after a move or resize before its
/// geometry is saved, so a drag writes the session file once, not every frame.
const SAVE_BOUNDS_DEBOUNCE: Duration = Duration::from_millis(500);

/// How long the window waits at startup for its files' paths to resolve. Local
/// files take far less; a network file that takes longer opens unresolved.
pub const STARTUP_RESOLVE_TIMEOUT: Duration = Duration::from_millis(100);

/// Files on the command line, whose paths are resolving in the background
/// while the window opens.
#[derive(Debug)]
pub struct StartupFiles {
    paths: Vec<PathBuf>,
    resolving: Task<Vec<ResolvedFile>>,
}

impl StartupFiles {
    #[must_use]
    pub fn new(paths: Vec<PathBuf>, cx: &App) -> Self {
        Self {
            resolving: resolve_files(paths.clone(), false, cx),
            paths,
        }
    }

    /// Like [`Self::new`], but leaves out paths that aren't files, such as
    /// dropped folders.
    #[must_use]
    pub fn files_only(paths: Vec<PathBuf>, cx: &App) -> Self {
        Self {
            resolving: resolve_files(paths.clone(), true, cx),
            paths,
        }
    }

    /// The files with their keys. A path that takes too long is its own key,
    /// as it is when it can't be resolved.
    fn wait(self, cx: &App) -> Vec<ResolvedFile> {
        trace!(%self, "Waiting for startup files to resolve");
        let Self { paths, resolving } = self;
        cx.foreground_executor()
            .block_with_timeout(STARTUP_RESOLVE_TIMEOUT, resolving)
            .unwrap_or_else(|_| {
                info!(
                    files = paths.len(),
                    timeout = ?STARTUP_RESOLVE_TIMEOUT,
                    "Files are slow to resolve; opening them by the paths given"
                );
                ResolvedFile::unresolved(paths)
            })
    }
}

impl Display for StartupFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Startup Files: {}", self.paths.len())
    }
}

/// A file to open, and the key that finds its tab again: its canonical path,
/// or the path as given if that can't be found.
#[derive(Debug)]
pub struct ResolvedFile {
    pub path: PathBuf,
    pub key: PathBuf,
}

impl ResolvedFile {
    /// Files whose paths took too long to resolve, by the paths given.
    #[must_use]
    pub fn unresolved(paths: Vec<PathBuf>) -> Vec<Self> {
        paths
            .into_iter()
            .map(|path| Self {
                key: path.clone(),
                path,
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
struct PendingGeometry {
    geometry: WindowGeometry,
    fallback: WindowGeometry,
    display: Option<String>,
}

pub struct WatchTower {
    dock_area: Entity<DockArea>,
    menu_bar: Option<Entity<MenuBar>>,
    _dock_skin: Option<Rc<DockSkin>>,
    focus_handle: FocusHandle,
    open_sessions: Vec<Entity<FileSessionPanel>>,
    /// The tab searching all of them, if it is open. It isn't a file's tab.
    all_files: Option<Entity<AllFilesSearch>>,
    active_panel: Option<PanelId>,
    session: Entity<SessionStore>,
    key: WindowKey,
    /// Where this window was before it was maximized, and what is saved.
    geometry: Option<WindowGeometry>,
    recent_presence: HashMap<PathBuf, bool>,
    recent_checks: HashSet<PathBuf>,
    file_keys: HashMap<EntityId, PathBuf>,
    pending_geometry: Option<PendingGeometry>,
    save_bounds_task: Option<Task<()>>,
    status_age: Option<String>,
    /// Whether closing was confirmed, so the window closes without asking again.
    close_confirmed: bool,
    /// Whether the window is asking to be closed.
    confirming_close: bool,
    _status_ticker: Task<()>,
    _appearance_subscription: Subscription,
    _activation_subscription: Subscription,
    _session_subscription: Subscription,
    _bounds_subscription: Subscription,
    _release_subscription: Subscription,
    _quit_subscription: Subscription,
    _button_layout_subscription: Subscription,
}

impl std::fmt::Debug for WatchTower {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchTower")
            .field("open_sessions", &self.open_sessions.len())
            .field("active_panel", &self.active_panel)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TabGroup {
    panels: Vec<PanelId>,
    active_ix: usize,
}

fn displayed_panels(groups: &[TabGroup]) -> Vec<PanelId> {
    groups
        .iter()
        .filter_map(|group| group.panels.get(group.active_ix).copied())
        .collect()
}

fn choose_active_panel(groups: &[TabGroup], focused: Option<PanelId>, previous: Option<PanelId>) -> Option<PanelId> {
    let displayed = displayed_panels(groups);
    focused
        .filter(|panel| displayed.contains(panel))
        .or_else(|| previous.filter(|panel| displayed.contains(panel)))
        .or_else(|| displayed.first().copied())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabTarget {
    Next,
    Previous,
    Index(usize),
    Last,
}

#[must_use]
pub const fn target_tab(target: TabTarget, current: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match target {
        TabTarget::Next => Some((current + 1) % count),
        TabTarget::Previous => Some(if current == 0 { count - 1 } else { current - 1 }),
        TabTarget::Index(ix) if ix < count => Some(ix),
        TabTarget::Index(_) => None,
        TabTarget::Last => Some(count - 1),
    }
}

fn tab_groups(tree: &PaneTree) -> Vec<TabGroup> {
    let mut groups = Vec::new();
    tree.root().walk(&mut |node| {
        if let PaneRef::Tabs { panels, active_ix } = node.kind() {
            groups.push(TabGroup {
                panels: panels.to_vec(),
                active_ix,
            });
        }
    });
    groups
}

impl WatchTower {
    fn create_dock(window: &mut Window, cx: &mut Context<Self>) -> (Entity<DockArea>, Option<Rc<DockSkin>>) {
        let mut skin = None;
        let dock_area = cx.new(|cx| {
            let dock_skin = DockSkin::new(cx);
            skin = Some(Rc::clone(&dock_skin));
            DockArea::new("watch-tower-dock", Some(1), window, cx)
                .with_renderer(Rc::new(WatchTowerSkin::new(dock_skin)))
        });
        // The constructor runs before `cx.new` returns, so the skin is set.
        if let Some(dock_skin) = &skin {
            dock_skin.set_panel_style(PanelStyle::Auto, cx);
            dock_skin.set_close_button_visible(true, cx);
            dock_skin.set_toggle_button_visible(false, cx);
        }
        (dock_area, skin)
    }

    pub fn new(key: WindowKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        debug!(window = %key, "Creating a main window's view");
        theme::apply_for_appearance(ThemeMode::from(window.appearance()).is_dark(), cx);
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            theme::apply_for_appearance(ThemeMode::from(window.appearance()).is_dark(), cx);
        });
        let (dock_area, skin) = Self::create_dock(window, cx);

        cx.subscribe_in(
            &dock_area,
            window,
            |this, area, event: &DockEvent, window, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.layout_changed(area, window, cx);
                }
            },
        )
        .detach();

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self::notify_config_problem(window, cx);
        main_windows::add(window.window_handle(), key, cx.weak_entity(), cx);
        let view = cx.weak_entity();
        crate::window_frame::close_when_asked(window, cx, move |window, cx| {
            view.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        let activation_subscription = cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                main_windows::mark_active(window.window_handle(), cx);
            }
        });
        let session = SessionStore::global(cx);
        let session_subscription = cx.observe(&session, |this, _, cx| {
            if this.open_sessions.is_empty() {
                this.check_recent_files(cx);
            }
            cx.notify();
        });
        let geometry = session
            .read(cx)
            .window(key)
            .and_then(|window| window.geometry.clone());
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.schedule_bounds_save(window, cx);
        });
        let release_subscription = cx.on_release(Self::save_pending_geometry);
        let quit_subscription = cx.on_app_quit(|this, cx| {
            this.save_pending_geometry(cx);
            // Resizing the window resizes its splits without a layout change.
            this.save_layout(cx);
            std::future::ready(())
        });
        let button_layout_subscription = cx.observe_button_layout_changed(window, |_, window, _| window.refresh());

        let menu_bar = WINDOW_HAS_MENU_BAR.then(|| MenuBar::new(window.window_handle(), cx));

        let mut this = Self {
            dock_area,
            menu_bar,
            _dock_skin: skin,
            focus_handle,
            open_sessions: Vec::new(),
            all_files: None,
            active_panel: None,
            session,
            key,
            geometry,
            recent_presence: HashMap::new(),
            recent_checks: HashSet::new(),
            file_keys: HashMap::new(),
            pending_geometry: None,
            save_bounds_task: None,
            status_age: None,
            close_confirmed: false,
            confirming_close: false,
            _status_ticker: Self::start_status_ticker(cx),
            _appearance_subscription: appearance_subscription,
            _activation_subscription: activation_subscription,
            _session_subscription: session_subscription,
            _bounds_subscription: bounds_subscription,
            _release_subscription: release_subscription,
            _quit_subscription: quit_subscription,
            _button_layout_subscription: button_layout_subscription,
        };
        this.check_recent_files(cx);
        this
    }

    fn layout_changed(&mut self, area: &Entity<DockArea>, window: &mut Window, cx: &mut Context<Self>) {
        trace!("Tab layout changed; dropping closed tabs");
        let area = area.read(cx);
        let before_len = self.open_sessions.len();
        self.open_sessions
            .retain(|session| area.panel(PanelId::from(session.entity_id())).is_some());
        self.prune_file_keys(window, cx);
        self.update_all_files(window, cx);
        if before_len > 0 && self.open_sessions.is_empty() {
            self.last_tab_closed(window, cx);
        }
        if self.open_sessions.len() != before_len {
            debug!(
                closed = before_len - self.open_sessions.len(),
                remaining = self.open_sessions.len(),
                "Tabs closed"
            );
        }
        self.refresh_active_panel(window, cx);
        self.save_layout(cx);
        cx.notify();
    }

    fn check_recent_files(&mut self, cx: &Context<Self>) {
        for path in &self.session.read(cx).state().recent_files {
            if !self.recent_checks.insert(path.clone()) {
                continue;
            }
            let path = path.clone();
            cx.spawn(async move |this, cx| {
                let probe = path.clone();
                let exists = cx
                    .background_executor()
                    .spawn(async move { probe.is_file() })
                    .await;
                let updated = this.update(cx, |this, cx| {
                    this.recent_checks.remove(&path);
                    if this.recent_presence.insert(path, exists) != Some(exists) {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    trace!("Window closed before a recent file was checked");
                }
            })
            .detach();
        }
    }

    fn start_status_ticker(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this, cx| {
                    let age = this
                        .active_session()
                        .and_then(|session| updated_label(session.read(cx).file_facts(cx).modified));
                    if age != this.status_age {
                        this.status_age = age;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn schedule_bounds_save(&mut self, window: &Window, cx: &Context<Self>) {
        let bounds = match window.window_bounds() {
            // Its own bounds fill the screen until it leaves full screen.
            WindowBounds::Fullscreen(bounds) => bounds,
            _ => window.bounds(),
        };
        let geometry = WindowGeometry {
            maximized: window.is_maximized(),
            ..WindowGeometry::from(bounds)
        };
        let display = window.display(cx);
        let fallback = default_window_bounds(display.as_ref().map(|display| display.id()), cx);
        self.pending_geometry = Some(PendingGeometry {
            geometry,
            fallback: WindowGeometry::from(fallback),
            display: display.and_then(|display| main_windows::display_uuid(&*display)),
        });
        self.save_bounds_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_BOUNDS_DEBOUNCE).await;
            if this
                .update(cx, |this, cx| this.save_pending_geometry(cx))
                .is_err()
            {
                debug!("Window closed before its bounds were saved");
            }
        }));
    }

    fn save_pending_geometry(&mut self, cx: &mut App) {
        let Some(PendingGeometry {
            geometry,
            fallback,
            display,
        }) = self.pending_geometry.take()
        else {
            return;
        };
        let geometry = geometry.remembered(self.geometry.take(), fallback);
        self.geometry = Some(geometry.clone());
        let key = self.key;
        self.session.update(cx, |session, _| {
            session.set_geometry(key, geometry, display);
        });
    }

    #[must_use]
    pub const fn tab_count(&self) -> usize {
        self.open_sessions.len()
    }

    #[cfg(test)]
    pub const fn all_files(&self) -> Option<&Entity<AllFilesSearch>> {
        self.all_files.as_ref()
    }

    #[cfg(test)]
    pub fn sessions(&self) -> &[Entity<FileSessionPanel>] {
        &self.open_sessions
    }

    /// Whether the window may close now. With several tabs, and the setting
    /// on, it asks first and closes itself once that is confirmed.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tabs = self.open_sessions.len();
        let config = AppState::config(cx);
        let asks = config.windows.confirm_close.on_close_window()
            || (main_windows::closing_quits(cx)
                && config
                    .windows
                    .confirm_close
                    .on_quit(config.startup.session_restore));
        if self.close_confirmed || tabs < 2 || !asks {
            return true;
        }
        if !self.confirming_close {
            self.confirming_close = true;
            info!(tabs, "Asking before closing a window with several tabs");
            let view = cx.weak_entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let confirmed = view.clone();
                let closed = view.clone();
                alert
                    .title(translate!("close-window-title", { "count" => tabs }))
                    .description(translate!("close-window-description"))
                    .ok_text(translate!("close-window-confirm"))
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        if confirmed
                            .update(cx, |this, _| this.close_confirmed = true)
                            .is_ok()
                        {
                            window.remove_window();
                        }
                        true
                    })
                    .on_close(move |_, _, cx| {
                        closed
                            .update(cx, |this, _| this.confirming_close = false)
                            .ok();
                    })
            });
        }
        false
    }

    fn save_layout(&self, cx: &mut App) {
        let layout = self.dock_area.read(cx).dump(cx);
        let key = self.key;
        self.session
            .update(cx, |session, _| session.set_layout(key, layout));
    }

    #[must_use]
    fn recent_files(&self, cx: &App) -> Vec<RecentFile> {
        self.session
            .read(cx)
            .state()
            .recent_entries(|path| self.recent_presence.get(path).copied().unwrap_or(true))
    }

    fn notify_config_problem(window: &Window, cx: &mut Context<Self>) {
        let Some(problem) = AppState::take_load_problem(cx) else {
            return;
        };
        let notifications = &mut gpui_kit::component::Theme::global_mut(cx).notification;
        notifications.width = CONFIG_NOTIFICATION_WIDTH;
        notifications.margins.bottom = STATUS_BAR_HEIGHT + gpui_kit::px(12.0);
        let message = problem.moved_to.as_ref().map_or_else(
            || translate!("config-load-error"),
            |moved_to| translate!("config-load-error-moved", { "file" => isolate(&display_file_name(moved_to)) }),
        );
        let details_open = Rc::new(std::cell::Cell::new(false));
        window.defer(cx, move |window, cx| {
            let moved_to = problem.moved_to.clone();
            let error = problem.error.clone();
            window.push_notification(
                Notification::warning(message)
                    .title(translate!("config-load-error-title"))
                    .placement(gpui_kit::Anchor::BottomRight)
                    .autohide(false)
                    .content(move |_, _, cx| {
                        let open = details_open.get();
                        let toggle = Rc::clone(&details_open);
                        v_flex()
                            .gap_2()
                            .pt_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .when_some(moved_to.clone(), |this, path| {
                                        this.child(
                                            Button::new("config-show-in-finder")
                                                .small()
                                                .outline()
                                                .label(if cfg!(target_os = "macos") {
                                                    translate!("config-load-error-reveal")
                                                } else {
                                                    translate!("config-load-error-reveal-folder")
                                                })
                                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                                        )
                                    })
                                    .child(
                                        Button::new("config-error-details")
                                            .small()
                                            .ghost()
                                            .label(translate!("config-load-error-details"))
                                            .selected(open)
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                toggle.set(!toggle.get());
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(open, |this| {
                                this.child(
                                    div()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(gpui_kit::px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(error.clone()),
                                )
                            })
                            .into_any_element()
                    }),
                cx,
            );
        });
    }

    /// Opens the command line's files before the window first appears, so it
    /// doesn't show the empty state until their tabs are added.
    pub fn open_startup_files(files: StartupFiles, window: &Window, cx: &mut Context<Self>) {
        // Opening a tab needs the window's root, which is set after its
        // content is built. Deferred calls run before the first frame is shown.
        cx.defer_in(window, move |this, window, cx| {
            for ResolvedFile { path, key } in files.wait(cx) {
                this.open_resolved(path, key, window, cx);
            }
        });
    }

    /// Opens files a launch handed on, in this window, in the same turn.
    /// Returns their tabs, whether opened now or already open.
    pub fn open_resolved_files(
        &mut self,
        files: Vec<ResolvedFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<EntityId> {
        files
            .into_iter()
            .map(|ResolvedFile { path, key }| self.open_resolved(path, key, window, cx))
            .collect()
    }

    /// Opens the tabs this window had in an earlier run. Like
    /// [`Self::open_startup_files`], it does so before the window first appears.
    pub fn restore_layout(layout: DockAreaState, window: &Window, cx: &mut Context<Self>) {
        cx.defer_in(window, move |this, window, cx| {
            let loaded = this
                .dock_area
                .update(cx, |area, cx| area.load(layout, window, cx));
            if let Err(err) = loaded {
                error!(
                    error = error_field(&*err),
                    "Couldn't restore the window's tabs"
                );
            }
            let area = this.dock_area.read(cx);
            let groups = area
                .layout(DockPlacement::Center)
                .map_or_else(Vec::new, tab_groups);
            let sessions: Vec<_> = groups
                .iter()
                .flat_map(|group| &group.panels)
                .filter_map(|panel| {
                    area.panel(*panel)?
                        .view()
                        .downcast::<FileSessionPanel>()
                        .ok()
                })
                .collect();
            let all_files = groups
                .iter()
                .flat_map(|group| &group.panels)
                .find_map(|panel| area.panel(*panel)?.view().downcast::<AllFilesSearch>().ok());
            info!(tabs = sessions.len(), "Restored the window's tabs");
            for session in sessions {
                let path = session.read(cx).path().to_path_buf();
                Self::resolve_key(&session, path.clone(), cx);
                this.add_session(session, path, window, cx);
            }
            if let Some(search) = all_files {
                this.add_all_files(search, window, cx);
                this.update_all_files(window, cx);
            }
            let first_file = displayed_panels(&groups)
                .into_iter()
                .find(|panel| this.session_of(*panel).is_some());
            if let Some(active) = first_file {
                this.focus_tab(active, window, cx);
            }
            cx.notify();
        });
    }

    fn resolve_key(session: &Entity<FileSessionPanel>, path: PathBuf, cx: &Context<Self>) {
        let id = session.entity_id();
        let resolving = resolve_files(vec![path], false, cx);
        cx.spawn(async move |this, cx| {
            let resolved = resolving.await;
            let updated = this.update(cx, |this, _| {
                for file in resolved {
                    if let Some(key) = this.file_keys.get_mut(&id) {
                        *key = file.key;
                    }
                }
            });
            if updated.is_err() {
                trace!("Window closed before its files were resolved");
            }
        })
        .detach();
    }

    fn add_session(
        &mut self,
        session: Entity<FileSessionPanel>,
        key: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            &session,
            window,
            |this, session, _: &AllFilesToggled, window, cx| {
                this.toggle_all_files(session, window, cx);
            },
        )
        .detach();
        cx.subscribe(&session, |this, _, event: &SearchPaneResized, cx| {
            this.session
                .update(cx, |session, _| session.set_search_pane_height(event.0));
        })
        .detach();
        self.file_keys.insert(session.entity_id(), key);
        self.open_sessions.push(session);
    }

    /// Opens dropped files here, or in a new window if the settings say so and
    /// this one already has tabs.
    fn open_dropped(&self, paths: Vec<PathBuf>, window: &Window, cx: &mut Context<Self>) {
        let in_new_window = match AppState::config(cx).windows.open_files_in {
            OpenFilesIn::NewTab => false,
            OpenFilesIn::NewWindow => !self.open_sessions.is_empty(),
        };
        if in_new_window {
            info!(count = paths.len(), "Opening dropped files in a new window");
            // This window is still handling the drop, and the new one is placed
            // next to it.
            cx.defer(move |cx| {
                let files = StartupFiles::files_only(paths, cx);
                main_windows::open(files, cx);
            });
        } else {
            Self::open_files(paths, true, window, cx);
        }
    }

    pub fn open_files(paths: Vec<PathBuf>, only_files: bool, window: &Window, cx: &Context<Self>) {
        let resolving = resolve_files(paths, only_files, cx);
        cx.spawn_in(window, async move |this, cx| {
            let resolved = resolving.await;
            let updated = this.update_in(cx, |this, window, cx| {
                for ResolvedFile { path, key } in resolved {
                    this.open_resolved(path, key, window, cx);
                }
            });
            if updated.is_err() {
                trace!("Window closed before files to open were resolved");
            }
        })
        .detach();
    }

    /// Opens a tab for the file, or selects the one it has, and returns it.
    fn open_resolved(&mut self, path: PathBuf, key: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> EntityId {
        if let Some(existing) = self
            .open_sessions
            .iter()
            .find(|s| self.file_keys.get(&s.entity_id()) == Some(&key) || s.read(cx).path() == path)
        {
            debug!(path = %path.display(), "The file is already open; showing its tab");
            let id = existing.entity_id();
            let panel_id = PanelId::from(id);
            self.dock_area.update(cx, |area, cx| {
                area.select_panel(panel_id, window, cx);
            });
            self.focus_tab(panel_id, window, cx);
            return id;
        }

        let logged_path = path.display().to_string();
        info!(path = %logged_path, "Opened a tab");
        let saved_height = self.session.update(cx, |session, cx| {
            session.add_recent(&path, cx);
            session.state().search_pane_height
        });
        let height = search_pane_height(saved_height);
        let session = cx.new(|cx| FileSessionPanel::new(path, height, window, cx));
        let id = session.entity_id();
        self.add_session(session.clone(), key, window, cx);

        trace!(path = %logged_path, total_open_tabs = self.open_sessions.len(), "Adding the tab to the window");
        let panel_id = PanelId::from(session.entity_id());
        let view = panel_handle(session);
        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(view, DockPlacement::Center, None, window, cx);
        });
        self.keep_beside_files(panel_id, window, cx);
        self.focus_tab(panel_id, window, cx);
        cx.notify();
        id
    }

    /// Forgets what belonged to closed tabs, and tells the launches that
    /// waited for them.
    fn prune_file_keys(&mut self, window: &Window, cx: &mut App) {
        let open: HashSet<EntityId> = self.open_sessions.iter().map(Entity::entity_id).collect();
        self.file_keys.retain(|id, _| open.contains(id));
        main_windows::tabs_changed(window.window_handle().window_id(), &open, cx);
    }

    /// Takes the focus back from the closed tab. Actions go to the focused
    /// element, so the empty state's buttons would do nothing without it.
    fn last_tab_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            self.focus_handle.focus(window, cx);
        }
        self.check_recent_files(cx);
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        self.refresh_active_panel(window, cx);
        if let Some(search) = self.focused_all_files(window, cx) {
            self.close_all_files(&search, window, cx);
            return;
        }
        let target = self.active_session().cloned();

        let Some(session) = target else {
            debug!("No tab to close");
            return;
        };

        info!(path = %session.read(cx).path().display(), "Closing a tab");
        self.dock_area.update(cx, |area, cx| {
            area.remove_panel(session.clone(), window, cx);
        });
        self.open_sessions
            .retain(|s| s.entity_id() != session.entity_id());
        self.prune_file_keys(window, cx);
        self.update_all_files(window, cx);
        if self.open_sessions.is_empty() {
            self.last_tab_closed(window, cx);
        }
        debug!(
            remaining_tabs = self.open_sessions.len(),
            "Tab session closed"
        );
        self.refresh_active_panel(window, cx);
        cx.notify();
    }

    fn tab_groups(&self, cx: &App) -> Vec<TabGroup> {
        self.dock_area
            .read(cx)
            .layout(DockPlacement::Center)
            .map_or_else(Vec::new, tab_groups)
    }

    fn refresh_active_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = self.tab_groups(cx);
        // The active tab is always a file's, also while another is shown.
        groups.retain(|group| {
            group
                .panels
                .get(group.active_ix)
                .is_some_and(|panel| self.session_of(*panel).is_some())
        });
        let focused = self
            .open_sessions
            .iter()
            .find(|session| {
                session
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            })
            .map(|session| PanelId::from(session.entity_id()));
        let active = choose_active_panel(&groups, focused, self.active_panel)
            .or_else(|| {
                self.active_panel
                    .filter(|panel| self.session_of(*panel).is_some())
            })
            .or_else(|| {
                self.open_sessions
                    .first()
                    .map(|session| PanelId::from(session.entity_id()))
            });
        if active != self.active_panel {
            trace!(?active, "Active tab changed");
            self.active_panel = active;
            cx.notify();
        }
        let title = self.active_session().map_or_else(
            || translate!("app-title"),
            |session| translate!("window-title-file", { "file" => isolate(&display_path(session.read(cx).path())) }),
        );
        window.set_window_title(&title);
        main_windows::set_title(window.window_handle(), &title, cx);
    }

    fn switch_tab(&mut self, target: TabTarget, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self.tab_groups(cx);
        // The search across files has a group of its own unless it was moved,
        // and there the command is about the files.
        let searching = self
            .focused_all_files(window, cx)
            .map(|search| PanelId::from(search.entity_id()));
        let group_of = |panel: PanelId| groups.iter().find(|group| group.panels.contains(&panel));
        let group = searching
            .and_then(group_of)
            .filter(|group| group.panels.len() > 1)
            .or_else(|| self.active_panel.and_then(group_of))
            .or_else(|| groups.first());
        let Some(group) = group else {
            return;
        };
        let Some(ix) = target_tab(target, group.active_ix, group.panels.len()) else {
            return;
        };
        let panel = group.panels[ix];
        self.dock_area
            .update(cx, |area, cx| area.select_panel(panel, window, cx));
        self.focus_tab(panel, window, cx);
        cx.notify();
    }

    /// Moves the focus to a tab that was just shown, as clicking it does, and
    /// makes it the active one. An open dialog keeps the focus.
    fn focus_tab(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let focus_handle = self
            .session_of(panel)
            .map(|session| session.focus_handle(cx))
            .or_else(|| {
                self.all_files
                    .as_ref()
                    .filter(|search| PanelId::from(search.entity_id()) == panel)
                    .map(|search| search.focus_handle(cx))
            });
        if let Some(focus_handle) = focus_handle
            && !window.has_active_dialog(cx)
        {
            focus_handle.focus(window, cx);
        }
        self.refresh_active_panel(window, cx);
    }

    fn session_of(&self, panel: PanelId) -> Option<&Entity<FileSessionPanel>> {
        self.open_sessions
            .iter()
            .find(|session| PanelId::from(session.entity_id()) == panel)
    }

    fn active_session(&self) -> Option<&Entity<FileSessionPanel>> {
        self.active_panel.and_then(|panel| self.session_of(panel))
    }
}

/// The tab that searches all files.
impl WatchTower {
    /// Shows the tab, opening it below the files if it isn't open, and puts
    /// the focus in its query field. It takes over the search of `source`,
    /// unless that has none. `source` hides its own search pane, and the other
    /// files theirs if it has no query, to leave the room to the logs.
    fn show_all_files(
        &mut self,
        source: Option<&Entity<FileSessionPanel>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_sessions.is_empty() {
            debug!("No files are open to search");
            return;
        }
        if window.has_active_dialog(cx) {
            return;
        }
        let search = match &self.all_files {
            Some(search) => {
                let panel = PanelId::from(search.entity_id());
                self.dock_area
                    .update(cx, |area, cx| area.select_panel(panel, window, cx));
                search.clone()
            }
            None => self.open_all_files(window, cx),
        };
        let taken_over = source.and_then(|session| session.read(cx).search_query(cx));
        search.update(cx, |search, cx| {
            if let Some((query, options)) = taken_over {
                search.search_for(query, options, window, cx);
            }
            search.focus_input(window, cx);
        });
        if let Some(source) = source {
            for session in &self.open_sessions {
                if session == source || session.read(cx).search_query(cx).is_none() {
                    session.update(cx, FileSessionPanel::set_search_aside);
                }
            }
        }
        cx.notify();
    }

    fn open_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<AllFilesSearch> {
        info!("Opening the search across files");
        let search = cx.new(|cx| AllFilesSearch::new(window, cx));
        let panel = PanelId::from(search.entity_id());
        self.add_all_files(search.clone(), window, cx);
        // The dock adds a tab to its first group and shows it there. Moving it
        // out leaves another of the group's tabs shown than before.
        let shown = displayed_panels(&self.tab_groups(cx)).first().copied();
        let view = panel_handle(search.clone());
        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(view, DockPlacement::Center, None, window, cx);
            let Some(root) = area
                .layout(DockPlacement::Center)
                .map(|layout| layout.root().id())
            else {
                return;
            };
            let below = InsertTarget::Split {
                node: root,
                placement: Placement::Bottom,
                size: Some(SEARCH_PANE_HEIGHT + TAB_BAR_HEIGHT),
            };
            area.move_panel(panel, below, window, cx);
            if let Some(shown) = shown {
                area.select_panel(shown, window, cx);
            }
        });
        self.update_all_files(window, cx);
        search
    }

    fn add_all_files(&mut self, search: Entity<AllFilesSearch>, window: &Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &search,
            window,
            |this, _, result: &OpenResult, window, cx| this.show_result(*result, window, cx),
        )
        .detach();
        cx.subscribe_in(&search, window, |this, _, _: &Dismissed, window, cx| {
            if let Some(active) = this.active_panel {
                this.dock_area
                    .update(cx, |area, cx| area.select_panel(active, window, cx));
                this.focus_tab(active, window, cx);
            }
        })
        .detach();
        cx.subscribe(
            &search,
            |this, search, event: &HighlightEvent, cx| match event {
                HighlightEvent::Changed => {
                    let matcher = search.read(cx).shared_matcher().cloned();
                    this.highlight_in_files(matcher.as_ref(), cx);
                }
                HighlightEvent::Used => {
                    for session in &this.open_sessions {
                        session.update(cx, |session, cx| session.highlight_all_files_search(cx));
                    }
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &search,
            window,
            |this, _, _: &AllFilesToggled, window, cx| {
                if let Some(active) = this.active_session().cloned() {
                    this.toggle_all_files(&active, window, cx);
                }
            },
        )
        .detach();
        self.all_files = Some(search);
    }

    /// Goes from the search of `session` to that across files, or back.
    fn toggle_all_files(&mut self, session: &Entity<FileSessionPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.all_files.clone() else {
            self.show_all_files(Some(session), window, cx);
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let SavedSearch { query, options, .. } = search.read(cx).saved(cx);
        self.close_all_files(&search, window, cx);
        session.update(cx, |session, cx| {
            session.return_to_search(query, options, window, cx);
        });
    }

    fn set_all_files_on(&self, on: bool, cx: &mut Context<Self>) {
        for session in &self.open_sessions {
            session.update(cx, |session, cx| session.set_all_files_on(on, cx));
        }
    }

    /// Sets what the search across files highlights in every log.
    fn highlight_in_files(&self, matcher: Option<&SearchMatcher>, cx: &mut Context<Self>) {
        for session in &self.open_sessions {
            session.update(cx, |session, cx| {
                session.set_all_files_matcher(matcher.cloned(), cx);
            });
        }
    }

    /// Tells the search which files are open, in the order of their tabs.
    /// Without files there is nothing to search, so its tab closes.
    fn update_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.all_files.clone() else {
            return;
        };
        let panel = PanelId::from(search.entity_id());
        if self.dock_area.read(cx).panel(panel).is_none() {
            debug!("The search across files was closed");
            self.all_files = None;
            self.highlight_in_files(None, cx);
            self.set_all_files_on(false, cx);
            return;
        }
        if self.open_sessions.is_empty() {
            self.close_all_files(&search, window, cx);
            return;
        }
        let sessions: Vec<&Entity<FileSessionPanel>> = self
            .tab_groups(cx)
            .iter()
            .flat_map(|group| &group.panels)
            .filter_map(|panel| self.session_of(*panel))
            .collect();
        let paths: Vec<PathBuf> = sessions
            .iter()
            .map(|session| session.read(cx).path().to_path_buf())
            .collect();
        let files = sessions
            .iter()
            .zip(tab_labels(&paths))
            .zip(&paths)
            .map(|((session, label), path)| ResultFile {
                id: session.entity_id(),
                path: path.clone(),
                label: match label.parent {
                    Some(parent) => format!("{parent}/{}", label.name).into(),
                    None => label.name.into(),
                },
                buffer: session.read(cx).buffer().downgrade(),
            })
            .collect();
        search.update(cx, |search, cx| search.set_files(files, cx));
        self.set_all_files_on(true, cx);
        // A file opened since highlights the search too.
        let matcher = search.read(cx).shared_matcher().cloned();
        self.highlight_in_files(matcher.as_ref(), cx);
    }

    fn close_all_files(&mut self, search: &Entity<AllFilesSearch>, window: &mut Window, cx: &mut Context<Self>) {
        info!("Closing the search across files");
        self.all_files = None;
        self.highlight_in_files(None, cx);
        self.set_all_files_on(false, cx);
        self.dock_area.update(cx, |area, cx| {
            area.remove_panel(search.clone(), window, cx);
        });
        if let Some(active) = self.active_panel {
            self.focus_tab(active, window, cx);
        }
        cx.notify();
    }

    fn focused_all_files(&self, window: &Window, cx: &App) -> Option<Entity<AllFilesSearch>> {
        self.all_files
            .as_ref()
            .filter(|search| search.focus_handle(cx).contains_focused(window, cx))
            .cloned()
    }

    /// Shows a result in its file's tab. The focus stays in the results, to go
    /// on to the next, unless the file's tab now covers them.
    fn show_result(&mut self, result: OpenResult, window: &mut Window, cx: &mut Context<Self>) {
        let panel = PanelId::from(result.file);
        let Some(session) = self.session_of(panel).cloned() else {
            debug!("The result's file was closed");
            return;
        };
        self.dock_area
            .update(cx, |area, cx| area.select_panel(panel, window, cx));
        self.active_panel = Some(panel);
        session.update(cx, |session, cx| {
            session.jump_to_line(result.line_index, cx);
        });
        let displayed = displayed_panels(&self.tab_groups(cx));
        let covered = self
            .all_files
            .as_ref()
            .is_some_and(|search| !displayed.contains(&PanelId::from(search.entity_id())));
        if covered {
            self.focus_tab(panel, window, cx);
        }
        cx.notify();
    }

    /// Moves a file's new tab to the other files if the dock put it in a group
    /// that only has the search across files.
    fn keep_beside_files(&self, new_tab: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let is_other_file = |panel: &PanelId| *panel != new_tab && self.session_of(*panel).is_some();
        let groups = self.tab_groups(cx);
        let among_files = groups
            .iter()
            .any(|group| group.panels.contains(&new_tab) && group.panels.iter().any(is_other_file));
        let Some(file) = groups
            .iter()
            .flat_map(|group| &group.panels)
            .copied()
            .find(is_other_file)
            .filter(|_| !among_files)
        else {
            return;
        };
        self.dock_area.update(cx, |area, cx| {
            let node = area
                .layout(DockPlacement::Center)
                .and_then(|layout| layout.find_panel_node(file));
            if let Some(node) = node {
                let target = InsertTarget::Tabs {
                    node,
                    ix: None,
                    activate: true,
                };
                area.move_panel(new_tab, target, window, cx);
            }
        });
    }

    /// Commands about a log, given while the focus isn't in a file's tab, are
    /// for the active one.
    fn on_log_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &ToggleTailFollow, _, cx| {
            if let Some(session) = this.active_session() {
                session.update(cx, |session, cx| session.toggle_follow(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &JumpToTop, _, cx| {
            if let Some(session) = this.active_session() {
                session.update(cx, |session, cx| session.jump_to_top(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &JumpToBottom, _, cx| {
            if let Some(session) = this.active_session() {
                session.update(cx, |session, cx| session.jump_to_bottom(cx));
            }
        }))
    }
}

impl Focusable for WatchTower {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WatchTower {
    fn on_tab_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &NextTab, window, cx| this.switch_tab(TabTarget::Next, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.switch_tab(TabTarget::Previous, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ActivateTab1, window, cx| this.switch_tab(TabTarget::Index(0), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab2, window, cx| this.switch_tab(TabTarget::Index(1), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab3, window, cx| this.switch_tab(TabTarget::Index(2), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab4, window, cx| this.switch_tab(TabTarget::Index(3), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab5, window, cx| this.switch_tab(TabTarget::Index(4), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab6, window, cx| this.switch_tab(TabTarget::Index(5), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab7, window, cx| this.switch_tab(TabTarget::Index(6), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateTab8, window, cx| this.switch_tab(TabTarget::Index(7), window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ActivateLastTab, window, cx| this.switch_tab(TabTarget::Last, window, cx)),
            )
    }

    fn render_content(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if !self.open_sessions.is_empty() {
            return self.dock_area.clone().into_any_element();
        }
        let theme = cx.theme();
        v_flex()
            .size_full()
            .when(tab_strip_is_title_bar(window), |content| {
                let radii = window_corner_radii(window, cx);
                content.child(
                    h_flex()
                        .w_full()
                        .h(TAB_BAR_HEIGHT)
                        .flex_shrink_0()
                        .bg(theme.title_bar)
                        .border_b_1()
                        .border_color(theme.title_bar_border)
                        .rounded_tl(radii.top_left)
                        .rounded_tr(radii.top_right)
                        .children(window_buttons(TitleBarSide::Left, window, cx))
                        .child(window_drag_region(
                            div().id("empty-title-bar").h_full().flex_1(),
                        ))
                        .children(window_buttons(TitleBarSide::Right, window, cx)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(EmptyStateView::render(&self.recent_files(cx), window, cx)),
            )
            .into_any_element()
    }
}

impl Render for WatchTower {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Focus can move between tab groups without a layout change.
        self.refresh_active_panel(window, cx);
        let theme = cx.theme();

        let root = v_flex()
            .id("watch-tower-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let mut paths = paths.paths().to_vec();
                paths.sort_by(|a, b| crate::natural_sort::natural_path_cmp(a, b));
                this.open_dropped(paths, window, cx);
            }))
            .on_action(cx.listener(|_this, _: &OpenFile, window, cx| {
                open_file_dialog(cx.weak_entity(), window.window_handle(), cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.close_active_tab(window, cx);
            }))
            .on_action(|_: &About, window, cx| crate::app::about_dialog::open(window, cx))
            .on_action(cx.listener(|_this, action: &OpenRecentFile, window, cx| {
                Self::open_files(vec![action.path.clone()], false, window, cx);
            }))
            .on_action(cx.listener(|this, action: &RemoveRecentFile, _, cx| {
                this.session
                    .update(cx, |session, cx| session.remove_recent(&action.path, cx));
            }))
            .on_action(cx.listener(|this, _: &ClearRecentFiles, _, cx| {
                this.session.update(cx, SessionStore::clear_recent_files);
            }));
        let root = root.on_action(cx.listener(|this, _: &SearchAllFiles, window, cx| {
            // From the tab itself, the command only goes to the query field.
            let source = match this.focused_all_files(window, cx) {
                Some(_) => None,
                None => this.active_session().cloned(),
            };
            this.show_all_files(source.as_ref(), window, cx);
        }));
        Self::on_tab_actions(Self::on_log_actions(root, cx), cx)
            .children(self.menu_bar.clone())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_content(window, cx)),
            )
            .child(render_status_bar(
                self.active_session().map(|session| session.read(cx)),
                window,
                cx,
            ))
    }
}

fn file_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Finds the files' keys in the background, as a file on an unreachable
/// network share can block for a long time.
pub fn resolve_files(paths: Vec<PathBuf>, only_files: bool, cx: &App) -> Task<Vec<ResolvedFile>> {
    cx.background_executor().spawn(async move {
        paths
            .into_iter()
            .filter(|path| !only_files || path.is_file())
            .map(|path| ResolvedFile {
                key: file_key(&path),
                path,
            })
            .collect()
    })
}

fn open_file_dialog(watch_tower: WeakEntity<WatchTower>, window_handle: AnyWindowHandle, cx: &App) {
    debug!("Asking for files to open");
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(translate!("file-dialog-prompt").into()),
    });

    cx.spawn(async move |cx| {
        let Ok(Ok(Some(mut paths))) = receiver.await else {
            debug!("The file dialog was cancelled or returned no paths");
            return;
        };
        paths.sort_by(|a, b| crate::natural_sort::natural_path_cmp(a, b));
        debug!(count = paths.len(), "Files chosen in the file dialog");
        if let Err(err) = cx.update_window(window_handle, |_, window, cx| {
            if let Err(err) = watch_tower.update(cx, |_, cx| {
                WatchTower::open_files(paths, false, window, cx);
            }) {
                debug!(error = error_field(&*err), "Couldn't open the chosen files");
            }
        }) {
            debug!(
                error = error_field(&*err),
                "Couldn't reach the window to open the chosen files"
            );
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{
        TabGroup, TabTarget, WatchTower, choose_active_panel, displayed_panels, file_key, tab_groups, target_tab,
    };
    use crate::commands::actions::{CloseActiveTab, SearchAllFiles};
    use crate::controls::display_file_name;
    use crate::search::all_files::AllFilesSearch;
    use crate::search::pane::SearchPane;
    use crate::session::file_session_panel::FileSessionPanel;
    use crate::session_state::{SavedWindow, SessionStore};
    use crate::style::SEARCH_PANE_HEIGHT;
    use gpui_kit::component::Placement;
    use gpui_kit::component::Root;
    use gpui_kit::component::dock::{DockPlacement, InsertTarget, panel_handle};
    use gpui_kit::{AppContext as _, Focusable as _, TestAppContext};
    use rstest::rstest;
    use std::path::Path;

    #[gpui_kit::test]
    fn closing_the_last_tab_focuses_the_window(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "one\n").expect("write the log");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
            SessionStore::init_in(tmp.path().join("state"), cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let key = SessionStore::global(cx).update(cx, |session, _| session.add_window(SavedWindow::default()));
            let view = cx.new(|cx| WatchTower::new(key, window, cx));
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = app.expect("the window was built");
        cx.update(|window, _| window.activate_window());
        app.update_in(cx, |app, window, cx| {
            let session = cx.new(|cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));
            let panel = PanelId::from(session.entity_id());
            app.open_sessions.push(session.clone());
            app.dock_area.update(cx, |area, cx| {
                area.add_panel_view(
                    panel_handle(session),
                    DockPlacement::Center,
                    None,
                    window,
                    cx,
                );
            });
            app.focus_tab(panel, window, cx);
        });
        cx.run_until_parked();
        let root = app.read_with(cx, |app, _| app.focus_handle.clone());
        assert!(cx.update(|window, cx| root.contains_focused(window, cx) && !root.is_focused(window)));

        cx.dispatch_action(CloseActiveTab);
        cx.run_until_parked();

        assert!(app.read_with(cx, |app, _| app.open_sessions.is_empty()));
        assert!(cx.update(|window, _| root.is_focused(window)));
    }

    /// Opens a window showing a tab for each of `names`, created in `dir`,
    /// with the last one active.
    fn open_tabs<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        names: &[&str],
    ) -> (
        gpui_kit::Entity<WatchTower>,
        &'a mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(dir));
            SessionStore::init_in(dir.join("state"), cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let key = SessionStore::global(cx).update(cx, |session, _| session.add_window(SavedWindow::default()));
            let view = cx.new(|cx| WatchTower::new(key, window, cx));
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        let app = app.expect("the window was built");
        cx.update(|window, _| window.activate_window());
        for name in names {
            let path = dir.join(name);
            std::fs::write(&path, "one\n").expect("write the log");
            app.update_in(cx, |app, window, cx| {
                let session = cx.new(|cx| FileSessionPanel::new(path, SEARCH_PANE_HEIGHT, window, cx));
                let panel = PanelId::from(session.entity_id());
                app.add_session(session.clone(), dir.join(name), window, cx);
                app.dock_area.update(cx, |area, cx| {
                    area.add_panel_view(
                        panel_handle(session),
                        DockPlacement::Center,
                        None,
                        window,
                        cx,
                    );
                });
                app.focus_tab(panel, window, cx);
            });
        }
        cx.run_until_parked();
        (app, cx)
    }

    fn open_names(app: &gpui_kit::Entity<WatchTower>, cx: &gpui_kit::VisualTestContext) -> Vec<String> {
        app.read_with(cx, |app, cx| {
            app.open_sessions
                .iter()
                .filter_map(|session| session.read(cx).path().file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect()
        })
    }

    fn selected_tab(cx: &mut gpui_kit::VisualTestContext) -> Option<usize> {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|window, cx| {
            window.render_frame(cx);
            (0..3_usize).find(|&ix| {
                window
                    .try_find(("session-tab", ix))
                    .is_some_and(|tab| tab.selected() == Some(true))
            })
        })
    }

    fn click(cx: &mut gpui_kit::VisualTestContext, id: impl Into<gpui_kit::ElementId>) {
        use gpui_kit::test::TestWindowExt as _;
        let id = id.into();
        cx.update(|window, cx| window.click(id, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn clicking_a_tab_shows_its_file(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        assert_eq!(selected_tab(cx), Some(2), "the last opened");
        click(cx, ("session-tab", 0_usize));
        assert_eq!(selected_tab(cx), Some(0));
        click(cx, ("session-tab", 1_usize));
        assert_eq!(selected_tab(cx), Some(1));
    }

    #[gpui_kit::test]
    fn a_tabs_close_button_closes_that_tab_only(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        click(cx, ("close-tab", 0_usize));
        assert_eq!(open_names(&app, cx), ["b.log", "c.log"], "a background tab");
        assert_eq!(selected_tab(cx), Some(1), "the shown tab stays shown");

        click(cx, ("close-tab", 1_usize));
        assert_eq!(open_names(&app, cx), ["b.log"], "the shown tab");
        click(cx, ("close-tab", 0_usize));
        assert!(open_names(&app, cx).is_empty(), "the last tab closes too");
    }

    #[gpui_kit::test]
    fn the_tab_list_shows_every_tab_and_opens_the_one_chosen(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        click(cx, "tab-list");
        let rows = cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(gpui_kit::Role::ListBoxOption)
                .iter()
                .map(|row| (row.label().map(str::to_owned), row.selected()))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            rows,
            [
                (Some("a.log".to_owned()), Some(false)),
                (Some("b.log".to_owned()), Some(false)),
                (Some("c.log".to_owned()), Some(true)),
            ]
        );

        click(cx, ("tab-finder-row", 0_usize));
        assert_eq!(selected_tab(cx), Some(0));
        let still_open = cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(("tab-finder-row", 0_usize)).is_some()
        });
        assert!(!still_open, "choosing closes the list");
    }

    #[gpui_kit::test]
    fn typing_in_the_tab_list_filters_it_and_enter_opens_the_first(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["api.log", "db.log", "web.log"]);
        click(cx, "tab-list");
        cx.update(|window, cx| window.input("db", cx));
        cx.run_until_parked();
        let rows = cx.update(|window, cx| {
            window.render_frame(cx);
            window.find_all_by_role(gpui_kit::Role::ListBoxOption).len()
        });
        assert_eq!(rows, 1);
        cx.update(|window, cx| window.press("enter", cx));
        cx.run_until_parked();
        assert_eq!(selected_tab(cx), Some(1));
    }

    #[gpui_kit::test]
    fn every_window_control_has_an_accessible_name(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let checked = cx.update(crate::test_support::assert_controls_are_named);
        assert!(checked >= 15, "checked {checked} controls");
        click(cx, "tab-list");
        cx.update(crate::test_support::assert_controls_are_named);
    }

    fn tab_order(cx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|window, cx| {
            window.render_frame(cx);
            (0..10_usize)
                .map_while(|ix| window.try_find(("session-tab", ix)))
                .filter_map(|tab| tab.label().map(str::to_owned))
                .filter_map(|path| {
                    Path::new(&path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .collect()
        })
    }

    fn press(cx: &mut gpui_kit::VisualTestContext, key: &str) {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|window, cx| window.press(key, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn dropped_files_open_in_name_order_without_opening_one_twice(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let dropped: Vec<_> = ["c10.log", "c9.log", "a.log"]
            .iter()
            .map(|name| {
                let path = tmp.path().join(name);
                std::fs::write(&path, "line\n").expect("write the log");
                path
            })
            .collect();
        let position = cx.update(|window, _| {
            let size = window.viewport_size();
            gpui_kit::point(size.width / 2.0, size.height / 2.0)
        });
        cx.simulate_event(gpui_kit::FileDropEvent::Entered {
            position,
            paths: gpui_kit::ExternalPaths(dropped.into()),
        });
        cx.simulate_event(gpui_kit::FileDropEvent::Submit { position });
        cx.run_until_parked();
        assert_eq!(open_names(&app, cx), ["a.log", "c9.log", "c10.log"]);
        assert_eq!(tab_order(cx), ["a.log", "c9.log", "c10.log"]);
        assert_eq!(selected_tab(cx), Some(2), "the last one opened is shown");
    }

    #[gpui_kit::test]
    fn the_open_command_opens_the_files_chosen_in_the_dialog(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        let chosen: Vec<_> = ["c.log", "b.log"]
            .iter()
            .map(|name| {
                let path = tmp.path().join(name);
                std::fs::write(&path, "line\n").expect("write the log");
                path
            })
            .collect();
        press(cx, "secondary-o");
        assert!(cx.did_prompt_for_paths(), "the Open dialog is shown");
        cx.simulate_path_prompt_response(move |options| {
            assert!(options.files && options.multiple && !options.directories);
            Some(chosen)
        });
        cx.run_until_parked();
        assert_eq!(open_names(&app, cx), ["a.log", "b.log", "c.log"]);
        assert_eq!(selected_tab(cx), Some(2));

        press(cx, "secondary-o");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert_eq!(open_names(&app, cx).len(), 3, "cancelling opens nothing");
    }

    #[gpui_kit::test]
    fn tab_shortcuts_switch_and_close_tabs(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        assert_eq!(selected_tab(cx), Some(2));
        press(cx, "secondary-1");
        assert_eq!(selected_tab(cx), Some(0));
        press(cx, "ctrl-tab");
        assert_eq!(selected_tab(cx), Some(1));
        press(cx, "ctrl-shift-tab");
        press(cx, "ctrl-shift-tab");
        assert_eq!(selected_tab(cx), Some(2), "wraps around");
        press(cx, "secondary-2");
        assert_eq!(selected_tab(cx), Some(1));
        press(cx, "secondary-9");
        assert_eq!(selected_tab(cx), Some(2), "the last tab");

        press(cx, "secondary-1");
        press(cx, "secondary-w");
        assert_eq!(open_names(&app, cx), ["b.log", "c.log"]);
        assert_eq!(tab_order(cx), ["b.log", "c.log"]);
    }

    #[gpui_kit::test]
    fn dragging_a_tab_moves_it(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        assert_eq!(tab_order(cx), ["a.log", "b.log", "c.log"]);
        cx.update(|window, cx| window.drag_to(("session-tab", 2_usize), ("session-tab", 0_usize), cx));
        cx.run_until_parked();
        assert_eq!(tab_order(cx), ["c.log", "a.log", "b.log"]);
        assert_eq!(open_names(&app, cx).len(), 3, "no tab opened or closed");
        assert_eq!(selected_tab(cx), Some(0), "the dragged tab stays shown");
    }

    #[test]
    fn file_keys_match_for_other_spellings_of_a_path() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().to_path_buf();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let file = root.join("app.log");
        std::fs::write(&file, "line").unwrap();
        std::fs::write(root.join("other.log"), "line").unwrap();
        assert_eq!(file_key(&file), file_key(&root.join("sub/../app.log")));
        assert_ne!(file_key(&file), file_key(&root.join("other.log")));
        assert_eq!(
            file_key(Path::new("/missing/a.log")),
            Path::new("/missing/a.log")
        );
        assert_ne!(
            file_key(Path::new("/missing/a.log")),
            file_key(Path::new("/missing/b.log"))
        );
        #[cfg(unix)]
        {
            let link = root.join("latest.log");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert_eq!(file_key(&file), file_key(&link));
        }
    }
    use gpui_kit::component::dock::PanelId;

    fn ids(raw: &[u64]) -> Vec<PanelId> {
        raw.iter().copied().map(PanelId::from_u64).collect()
    }

    fn group(panels: Vec<PanelId>, active_ix: usize) -> TabGroup {
        TabGroup { panels, active_ix }
    }

    #[rstest]
    #[case(TabTarget::Next, 2, 3, Some(0))]
    #[case(TabTarget::Previous, 0, 3, Some(2))]
    #[case(TabTarget::Index(1), 0, 3, Some(1))]
    #[case(TabTarget::Index(5), 0, 3, None)]
    #[case(TabTarget::Last, 0, 3, Some(2))]
    #[case(TabTarget::Next, 0, 0, None)]
    fn tab_shortcuts_wrap_and_ignore_missing_tabs(
        #[case] target: TabTarget,
        #[case] current: usize,
        #[case] count: usize,
        #[case] expected: Option<usize>,
    ) {
        assert_eq!(target_tab(target, current, count), expected);
    }

    #[test]
    fn the_displayed_tab_is_active_not_the_first_opened() {
        let groups = vec![group(ids(&[1, 2, 3]), 2)];
        assert_eq!(
            choose_active_panel(&groups, None, None),
            Some(PanelId::from_u64(3))
        );
        let groups = vec![group(ids(&[1, 2, 3]), 1)];
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(3))),
            Some(PanelId::from_u64(2))
        );
    }

    #[test]
    fn a_focused_group_wins_over_the_previous_active_tab() {
        let groups = vec![group(ids(&[1, 2]), 0), group(ids(&[3, 4]), 1)];
        assert_eq!(displayed_panels(&groups), ids(&[1, 4]));
        assert_eq!(
            choose_active_panel(
                &groups,
                Some(PanelId::from_u64(4)),
                Some(PanelId::from_u64(1))
            ),
            Some(PanelId::from_u64(4))
        );
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(4))),
            Some(PanelId::from_u64(4))
        );
        assert_eq!(
            choose_active_panel(&groups, Some(PanelId::from_u64(2)), None),
            Some(PanelId::from_u64(1))
        );
    }

    #[test]
    fn no_tabs_means_no_active_tab() {
        assert_eq!(
            choose_active_panel(&[], None, Some(PanelId::from_u64(1))),
            None
        );
        let groups = vec![group(ids(&[1, 3]), 1)];
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(2))),
            Some(PanelId::from_u64(3))
        );
    }

    fn settle(cx: &gpui_kit::VisualTestContext) {
        for _ in 0..3 {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        }
    }

    /// Opens the search across files with the command, and types `query`.
    fn search_all(
        app: &gpui_kit::Entity<WatchTower>,
        query: &str,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> gpui_kit::Entity<AllFilesSearch> {
        use gpui_kit::test::TestWindowExt as _;
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        cx.update(|window, cx| window.input(query, cx));
        settle(cx);
        app.read_with(cx, |app, _| app.all_files.clone())
            .expect("the search is open")
    }

    fn focused(view: &gpui_kit::Entity<impl gpui_kit::Focusable>, cx: &mut gpui_kit::VisualTestContext) -> bool {
        cx.update(|window, cx| view.focus_handle(cx).contains_focused(window, cx))
    }

    fn focus_active(app: &gpui_kit::Entity<WatchTower>, cx: &mut gpui_kit::VisualTestContext) {
        let active = app
            .read_with(cx, |app, _| app.active_session().cloned())
            .expect("a file is active");
        cx.update(|window, cx| active.focus_handle(cx).focus(window, cx));
        cx.run_until_parked();
    }

    fn active_name(app: &gpui_kit::Entity<WatchTower>, cx: &gpui_kit::VisualTestContext) -> Option<String> {
        app.read_with(cx, |app, cx| {
            let session = app.active_session()?;
            Some(display_file_name(session.read(cx).path()))
        })
    }

    fn panels(app: &gpui_kit::Entity<WatchTower>, cx: &gpui_kit::VisualTestContext) -> Vec<TabGroup> {
        app.read_with(cx, WatchTower::tab_groups)
    }

    #[gpui_kit::test]
    fn the_search_across_files_opens_below_them_and_is_no_file(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        click(cx, ("session-tab", 1_usize));
        let search = search_all(&app, "one", cx);

        let groups = panels(&app, cx);
        assert_eq!(groups.len(), 2, "a group of its own");
        assert_eq!(groups[0].panels.len(), 3);
        assert_eq!(groups[0].active_ix, 1, "the same file is shown");
        assert_eq!(groups[1].panels, [PanelId::from(search.entity_id())]);
        assert!(focused(&search, cx));
        assert_eq!(active_name(&app, cx).as_deref(), Some("b.log"));
        assert_eq!(app.read_with(cx, |app, _| app.tab_count()), 3);
        let shown = search.read_with(cx, |search, cx| search.results_view().read(cx).shown());
        assert_eq!(
            shown,
            ["a.log", "b.log", "c.log"].map(|name| (name.to_owned(), 0))
        );

        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        assert_eq!(panels(&app, cx), groups, "it opens once");
        cx.update(crate::test_support::assert_controls_are_named);

        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.all_files.is_none()));
        assert_eq!(app.read_with(cx, |app, _| app.tab_count()), 3);
        assert_eq!(panels(&app, cx).len(), 1);
        let active = app.read_with(cx, |app, _| app.active_session().cloned());
        assert!(focused(&active.expect("a file is active"), cx));
    }

    #[gpui_kit::test]
    fn a_files_search_can_be_taken_to_all_files(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let pane = app.read_with(cx, |app, cx| {
            let session = app.active_session().expect("a file is active");
            session.read(cx).search_pane().clone()
        });
        pane.update_in(cx, |pane, window, cx| {
            pane.toggle_regex(window, cx);
            pane.focus_input(window, cx);
        });
        cx.update(|window, cx| window.input("o.e", cx));
        settle(cx);
        click(cx, "search-all-files");
        settle(cx);

        let search = app
            .read_with(cx, |app, _| app.all_files.clone())
            .expect("the search is open");
        assert!(focused(&search, cx));
        let found = |cx: &mut gpui_kit::VisualTestContext| {
            search.read_with(cx, |search, cx| search.results_view().read(cx).len())
        };
        assert_eq!(found(cx), 2, "both files match the regular expression");
        assert_eq!(pane.read_with(cx, SearchPane::query), "o.e");
        let shows_search = |cx: &gpui_kit::VisualTestContext| {
            app.read_with(cx, |app, cx| {
                app.open_sessions
                    .iter()
                    .map(|session| session.read(cx).shows_search())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            shows_search(cx),
            [false, false],
            "the file's own pane makes room, and so do empty ones"
        );

        // The command from the tab itself leaves its query alone.
        cx.update(|window, cx| window.input("x", cx));
        settle(cx);
        assert_eq!(found(cx), 0);
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        assert_eq!(found(cx), 0);
        focus_active(&app, cx);
        cx.dispatch_action(crate::commands::actions::ToggleSearchPane);
        settle(cx);
        assert_eq!(shows_search(cx), [false, true], "it can be shown again");

        // From a file it takes over that file's, unless there is none.
        focus_active(&app, cx);
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        assert_eq!(found(cx), 2);
        pane.update_in(cx, SearchPane::dismiss);
        focus_active(&app, cx);
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        assert_eq!(found(cx), 2);
        assert!(focused(&search, cx));
    }

    #[gpui_kit::test]
    fn all_files_is_turned_on_and_off_with_its_toggle(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        let shown = |cx: &gpui_kit::VisualTestContext| -> Vec<bool> {
            app.read_with(cx, |app, cx| {
                app.open_sessions
                    .iter()
                    .map(|session| session.read(cx).shows_search())
                    .collect()
            })
        };
        let queries = |cx: &gpui_kit::VisualTestContext| -> Vec<Option<String>> {
            app.read_with(cx, |app, cx| {
                app.open_sessions
                    .iter()
                    .map(|session| {
                        let (query, _) = session.read(cx).search_query(cx)?;
                        Some(query.to_string())
                    })
                    .collect()
            })
        };
        let is_on = |cx: &gpui_kit::VisualTestContext| app.read_with(cx, |app, _| app.all_files.is_some());

        // A pane that was hidden before stays hidden after.
        click(cx, ("session-tab", 1_usize));
        focus_active(&app, cx);
        cx.dispatch_action(crate::commands::actions::ToggleSearchPane);
        click(cx, ("session-tab", 0_usize));
        settle(cx);
        assert_eq!(shown(cx), [true, false, true]);

        click(cx, "search-all-files");
        settle(cx);
        assert!(is_on(cx));
        assert_eq!(shown(cx), [false, false, false]);
        cx.update(|window, cx| window.input("one", cx));
        settle(cx);

        click(cx, "all-files-search-all-files");
        settle(cx);
        assert!(!is_on(cx));
        assert_eq!(shown(cx), [true, false, true]);
        assert_eq!(
            queries(cx),
            [Some("one".to_owned()), None, None],
            "the query comes back with it"
        );
        // The focus is in the file's own query field.
        cx.update(|window, cx| window.input("x", cx));
        settle(cx);
        let own = queries(cx)[0].clone();
        assert_eq!(own.as_deref().map(str::len), Some(4));

        // A file's own toggle turns it off too, and its query is kept.
        click(cx, "search-all-files");
        settle(cx);
        focus_active(&app, cx);
        cx.dispatch_action(crate::commands::actions::ToggleSearchPane);
        settle(cx);
        cx.update(crate::test_support::assert_controls_are_named);
        click(cx, "search-all-files");
        settle(cx);
        assert!(!is_on(cx));
        assert_eq!(shown(cx), [true, false, true]);
        assert_eq!(queries(cx)[0], own);

        // Closing the tab is the same as turning it off.
        click(cx, "search-all-files");
        settle(cx);
        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert_eq!(shown(cx), [true, false, true]);
    }

    #[gpui_kit::test]
    fn another_files_search_stays_shown_while_it_has_a_query(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        click(cx, ("session-tab", 1_usize));
        focus_active(&app, cx);
        cx.dispatch_action(crate::commands::actions::FocusSearch);
        settle(cx);
        cx.update(|window, cx| window.input("one", cx));
        settle(cx);
        click(cx, ("session-tab", 0_usize));
        focus_active(&app, cx);
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        let shown: Vec<bool> = app.read_with(cx, |app, cx| {
            app.open_sessions
                .iter()
                .map(|session| session.read(cx).shows_search())
                .collect()
        });
        assert_eq!(shown, [false, true, false]);
    }

    #[gpui_kit::test]
    fn logs_highlight_the_search_used_last(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let highlighted = |cx: &gpui_kit::VisualTestContext| {
            app.read_with(cx, |app, cx| {
                app.open_sessions
                    .iter()
                    .map(|session| {
                        session
                            .read(cx)
                            .log_view()
                            .read(cx)
                            .highlighted("one two")
                            .concat()
                    })
                    .collect::<Vec<_>>()
            })
        };
        let pane = app.read_with(cx, |app, cx| {
            let session = app.active_session().expect("a file is active");
            session.read(cx).search_pane().clone()
        });
        pane.update_in(cx, |pane, window, cx| pane.focus_input(window, cx));
        cx.update(|window, cx| window.input("two", cx));
        settle(cx);
        assert_eq!(highlighted(cx), ["", "two"]);

        let search = search_all(&app, "", cx);
        search.update_in(cx, |search, window, cx| {
            search.search_for(
                "one".into(),
                watch_tower_config::MatchOptions::default(),
                window,
                cx,
            );
        });
        settle(cx);
        assert_eq!(highlighted(cx), ["one", "one"]);

        pane.update(cx, SearchPane::toggle_case_sensitive);
        settle(cx);
        assert_eq!(
            highlighted(cx),
            ["one", "two"],
            "only the file whose search was used"
        );
        search.update_in(cx, |search, window, cx| search.focus_input(window, cx));
        press(cx, "enter");
        assert_eq!(highlighted(cx), ["one", "one"]);

        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert_eq!(highlighted(cx), ["", "two"], "each file's own search");
    }

    #[gpui_kit::test]
    fn choosing_a_result_shows_its_file_and_keeps_the_focus(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        let search = search_all(&app, "one", cx);
        for name in ["a.log", "b.log", "c.log", "a.log"] {
            press(cx, "enter");
            assert_eq!(active_name(&app, cx).as_deref(), Some(name));
            assert!(focused(&search, cx));
        }
        cx.dispatch_action(crate::commands::actions::PreviousMatch);
        settle(cx);
        assert_eq!(active_name(&app, cx).as_deref(), Some("c.log"));
        click(cx, ("search-file-row", 1_usize));
        assert_eq!(active_name(&app, cx).as_deref(), Some("b.log"));
        assert!(focused(&search, cx));

        cx.dispatch_action(crate::commands::actions::DismissSearch);
        settle(cx);
        assert!(!focused(&search, cx), "the log has the focus");
        assert!(app.read_with(cx, |app, _| app.all_files.is_some()));
    }

    #[gpui_kit::test]
    fn moved_among_the_files_the_search_is_covered_by_the_result(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let search = search_all(&app, "one", cx);
        let panel = PanelId::from(search.entity_id());
        app.update_in(cx, |app, window, cx| {
            app.dock_area.update(cx, |area, cx| {
                let layout = area.layout(DockPlacement::Center).expect("a layout");
                let file = tab_groups(layout)[0].panels[0];
                let node = layout.find_panel_node(file).expect("the files' group");
                let target = InsertTarget::Tabs {
                    node,
                    ix: None,
                    activate: true,
                };
                area.move_panel(panel, target, window, cx);
            });
            app.focus_tab(panel, window, cx);
        });
        settle(cx);
        assert_eq!(panels(&app, cx).len(), 1);
        assert!(
            active_name(&app, cx).is_some(),
            "a file is active while the search is shown"
        );
        search.update_in(cx, |search, window, cx| search.focus_input(window, cx));
        press(cx, "enter");
        settle(cx);
        assert_eq!(active_name(&app, cx).as_deref(), Some("a.log"));
        assert!(!focused(&search, cx));
        let results = search.read_with(cx, |search, cx| search.results_view().read(cx).len());
        assert_eq!(results, 2, "the results are kept");
    }

    #[gpui_kit::test]
    fn the_search_across_files_closes_with_the_last_file(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let search = search_all(&app, "one", cx);
        focus_active(&app, cx);
        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        let shown = search.read_with(cx, |search, cx| search.results_view().read(cx).shown());
        assert_eq!(shown.len(), 1, "a closed file's matches go");

        focus_active(&app, cx);
        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert!(app.read_with(cx, |app, _| app.all_files.is_none()
            && app.open_sessions.is_empty()));
        let root = app.read_with(cx, |app, _| app.focus_handle.clone());
        assert!(cx.update(|window, _| root.is_focused(window)));
        cx.dispatch_action(SearchAllFiles);
        settle(cx);
        assert!(
            app.read_with(cx, |app, _| app.all_files.is_none()),
            "nothing to search"
        );
    }

    #[gpui_kit::test]
    fn a_new_file_opens_beside_the_others_not_the_search(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let search = search_all(&app, "one", cx);
        let panel = PanelId::from(search.entity_id());
        // Puts the search above the files, in the dock's first group.
        app.update_in(cx, |app, window, cx| {
            app.dock_area.update(cx, |area, cx| {
                let root = area
                    .layout(DockPlacement::Center)
                    .expect("a layout")
                    .root()
                    .id();
                let target = InsertTarget::Split {
                    node: root,
                    placement: Placement::Top,
                    size: None,
                };
                area.move_panel(panel, target, window, cx);
            });
        });
        settle(cx);
        assert_eq!(panels(&app, cx)[0].panels, [panel]);

        let path = tmp.path().join("b.log");
        std::fs::write(&path, "one\none\n").expect("write the log");
        app.update_in(cx, |app, window, cx| {
            app.open_resolved(path.clone(), path, window, cx);
        });
        settle(cx);
        let groups = panels(&app, cx);
        assert_eq!(groups[0].panels, [panel]);
        assert_eq!(groups[1].panels.len(), 2);
        assert_eq!(active_name(&app, cx).as_deref(), Some("b.log"));
        let shown = search.read_with(cx, |search, cx| search.results_view().read(cx).len());
        assert_eq!(shown, 3, "it is searched too");
    }
}
