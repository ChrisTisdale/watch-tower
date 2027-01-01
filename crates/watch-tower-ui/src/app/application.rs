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

use crate::app::drag_out::{DragOut, DraggedTab};
use crate::app::drop_target::{self, Targeting};
use crate::app::empty_state::EmptyStateView;
use crate::app::encoding_menu::open_encoding_menu;
use crate::app::go_to_line;
use crate::app::main_windows::{self, Released};
use crate::app::menu_bar::MenuBar;
use crate::app::pending_drop::{self, Proposal};
use crate::app::status_bar::{render_status_bar, updated_label};
use crate::commands::actions::{
    About, ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ChooseEncoding, ClearRecentFiles, CloseActiveTab, GoToLine, JumpToBottom, JumpToTop,
    MoveTabLeft, MoveTabRight, MoveTabToNewWindow, NextTab, OpenFile, OpenInTextEditor, OpenRecentFile, PreviousTab,
    RemoveRecentFile, SearchAllFiles, ToggleTailFollow,
};
use crate::controls::{display_file_name, display_path};
use crate::log_read::{Stalled, is_file, on_own_thread, read_in_slot};
use crate::notice::{Notice, NoticeTimeout};
use crate::pointer_exit::{self, RestingPointer};
use crate::search::all_files::{AllFilesSearch, Dismissed, HighlightEvent};
use crate::search::pane::{AllFilesToggled, SavedSearch};
use crate::search::results::{OpenResult, ResultFile};
use crate::session::file_session_panel::{FileSessionPanel, SearchPaneResized, search_pane_height};
use crate::session::log_output_view::SearchMatcher;
use crate::session::tab_bar::{TabStrips, WatchTowerSkin, tab_labels};
use crate::session::text_editor;
use crate::session_state::{RecentFile, SessionStore, WindowGeometry, WindowKey};
use crate::state::AppState;
use crate::style::{
    FILES_MIN_HEIGHT, SEARCH_PANE_HEIGHT, SEARCH_PANE_MAX_HEIGHT, SEARCH_PANE_MIN_HEIGHT, TAB_BAR_HEIGHT,
    WINDOW_HAS_MENU_BAR, default_window_bounds,
};
use crate::theme;
use crate::window_frame::{TitleBarSide, tab_strip_is_title_bar, window_buttons, window_drag_region};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dock::{
    DockArea, DockAreaState, DockEvent, DockPlacement, DockSkin, DragPanel, InsertTarget, NodeId, PaneRef, PaneTree,
    PanelId, PanelInfo, PanelState, PanelStyle, panel_handle,
};
use gpui_kit::component::resizable::{ResizablePanelEvent, ResizableState, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme, ThemeMode, h_flex, v_flex, window_corner_radii};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Axis, BackgroundExecutor, Bounds, DispatchPhase, Div, DragMoveEvent, Entity,
    EntityId, ExternalPaths, FocusHandle, Focusable, FutureExt as _, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, Stateful, Subscription, Task, WeakEntity, Window,
    WindowBounds, canvas, div, px,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tracing::{debug, error, info, trace};
use watch_tower_config::error_field;
use watch_tower_config::{ConfigLoadProblem, OpenFilesIn, Toggle};
use watch_tower_ipc::MAX_FOLDER_FILES;
use watch_tower_localization::{isolate, translate};
use watch_tower_paths::folders::{self, Expanded, FolderError, TooManyFiles};
use watch_tower_tail::{LogReads, ReadControl, ReadKind};
use watch_tower_text::escape_controls;

/// How long the window must stay still after a move or resize before its
/// geometry is saved, so a drag writes the session file once, not every frame.
const SAVE_BOUNDS_DEBOUNCE: Duration = Duration::from_millis(500);

const CONFIG_NOTICE_TIMEOUT: Duration = Duration::from_secs(30);

/// The most unreadable settings a notice names. Its details have them all.
const MAX_SETTINGS_NAMED: usize = 3;

/// How long the window waits at startup for its files' paths to resolve. Local
/// files take far less; a network file that takes longer opens unresolved.
pub const STARTUP_RESOLVE_TIMEOUT: Duration = Duration::from_millis(100);

/// How long files chosen in the app may take to resolve before they open
/// unresolved, so one on a dead network share doesn't hold up the others.
const OPEN_RESOLVE_TIMEOUT: Duration = Duration::from_secs(1);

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
            resolving: resolve_files(paths.clone(), cx),
            paths,
        }
    }

    #[must_use]
    pub fn resolved(files: Vec<ResolvedFile>) -> Self {
        Self {
            paths: files.iter().map(|file| file.path.clone()).collect(),
            resolving: Task::ready(files),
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
    fn new(path: PathBuf) -> Self {
        Self {
            key: file_key(&path),
            path,
        }
    }

    /// Files whose paths took too long to resolve, by the paths given.
    #[must_use]
    pub fn unresolved(paths: Vec<PathBuf>) -> Vec<Self> {
        paths.into_iter().map(Self::unresolved_path).collect()
    }

    fn unresolved_path(path: PathBuf) -> Self {
        Self {
            key: path.clone(),
            path,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MoveSource {
    window: AnyWindowHandle,
    view: WeakEntity<WatchTower>,
    panel: PanelId,
}

impl MoveSource {
    #[must_use]
    pub const fn window(&self) -> AnyWindowHandle {
        self.window
    }

    fn remove(&self, cx: &mut App) {
        self.update(cx, |app, panel, window, cx| {
            app.tab_taken(panel, window, cx);
        });
    }

    fn tab(&self, cx: &App) -> Option<MovedTab> {
        let is_open = main_windows::open_windows(cx)
            .iter()
            .any(|open| open.handle == self.window);

        let app = self.view.upgrade().filter(|_| is_open)?;
        app.read(cx).moved_tab(self.clone(), cx)
    }

    pub fn move_to_new_window(&self, released: Released, cx: &mut App) {
        self.update(cx, |app, panel, window, cx| {
            app.move_tab(panel, Some(released), window, cx);
        });
    }

    fn close_if_empty(&self, cx: &mut App) {
        self.update(cx, |app, _, window, _| {
            if app.open_sessions.is_empty() {
                info!("Closing the window whose last tab joined another");
                window.remove_window();
            }
        });
    }

    pub fn move_failed(&self, cx: &mut App) {
        self.update(cx, |app, panel, window, cx| {
            app.moving.remove(&panel);
            cx.notify();
            Notice::error(translate!("move-tab-failed")).show(window, cx);
        });
    }

    fn update(&self, cx: &mut App, f: impl FnOnce(&mut WatchTower, PanelId, &mut Window, &mut Context<WatchTower>)) {
        let updated = self.window.update(cx, |_, window, cx| {
            self.view
                .update(cx, |app, cx| f(app, self.panel, window, cx))
        });

        if !matches!(updated, Ok(Ok(()))) {
            debug!("The window a tab was moved from has closed");
        }
    }
}

#[derive(Debug)]
pub struct MovedTab {
    source: MoveSource,
    session: Entity<FileSessionPanel>,
    key: PathBuf,
}

impl MovedTab {
    #[must_use]
    pub const fn source(&self) -> &MoveSource {
        &self.source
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
    tab_strips: TabStrips,
    menu_bar: Option<Entity<MenuBar>>,
    _dock_skin: Option<Rc<DockSkin>>,
    focus_handle: FocusHandle,
    encoding_focus: FocusHandle,
    open_sessions: Vec<Entity<FileSessionPanel>>,
    all_files: Option<Entity<AllFilesSearch>>,
    all_files_split: Entity<ResizableState>,
    all_files_height: Pixels,
    active_panel: Option<PanelId>,
    session: Entity<SessionStore>,
    key: WindowKey,
    /// Where this window was before it was maximized, and what is saved.
    geometry: Option<WindowGeometry>,
    recent_presence: HashMap<PathBuf, bool>,
    recent_checks: HashSet<PathBuf>,
    file_keys: HashMap<EntityId, PathBuf>,
    moving: HashSet<PanelId>,
    drag_out: DragOut,
    resting_pointer: RestingPointer,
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
    _drag_key_interceptor: Subscription,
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

fn in_one_strip(mut layout: DockAreaState) -> DockAreaState {
    let mut strips = Vec::new();
    collect_strips(&layout.center, &mut strips);
    if strips.len() < 2 {
        return layout;
    }

    info!(strips = strips.len(), "Joining the tabs of a split window");
    let mut strips = strips.into_iter();
    if let Some(mut strip) = strips.next() {
        strip
            .children
            .extend(strips.flat_map(|strip| strip.children));

        layout.center.info = PanelInfo::stack(Vec::new(), Axis::Horizontal);
        layout.center.children = vec![strip];
    }

    layout
}

fn collect_strips(panel: &PanelState, strips: &mut Vec<PanelState>) {
    if matches!(panel.info, PanelInfo::Tabs { .. }) {
        strips.push(panel.clone());
    } else {
        for child in &panel.children {
            collect_strips(child, strips);
        }
    }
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

const fn shifted_tab(ix: usize, count: usize, left: bool) -> Option<usize> {
    if left {
        ix.checked_sub(1)
    } else if ix + 1 < count {
        Some(ix + 1)
    } else {
        None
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
    fn create_dock(
        strips: &TabStrips,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<DockArea>, Option<Rc<DockSkin>>) {
        let mut skin = None;
        let owner = cx.weak_entity();
        let dock_area = cx.new(|cx| {
            let dock_skin = DockSkin::new(cx);
            skin = Some(Rc::clone(&dock_skin));
            DockArea::new("watch-tower-dock", Some(1), window, cx)
                .with_renderer(Rc::new(WatchTowerSkin::new(dock_skin, owner, strips)))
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

        let tab_strips = TabStrips::default();
        let (dock_area, skin) = Self::create_dock(&tab_strips, window, cx);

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

        let activation_subscription = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                main_windows::mark_active(window.window_handle(), cx);
            } else {
                this.cancel_drag(window, cx);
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
            tab_strips,
            menu_bar,
            _dock_skin: skin,
            focus_handle,
            encoding_focus: cx.focus_handle().tab_stop(true),
            open_sessions: Vec::new(),
            all_files: None,
            all_files_split: Self::create_all_files_split(cx),
            all_files_height: SEARCH_PANE_HEIGHT,
            active_panel: None,
            session,
            key,
            geometry,
            recent_presence: HashMap::new(),
            recent_checks: HashSet::new(),
            file_keys: HashMap::new(),
            moving: HashSet::new(),
            drag_out: DragOut::default(),
            resting_pointer: RestingPointer::default(),
            pending_geometry: None,
            save_bounds_task: None,
            status_age: None,
            close_confirmed: false,
            confirming_close: false,
            _status_ticker: Self::start_status_ticker(cx),
            _appearance_subscription: appearance_subscription,
            _activation_subscription: activation_subscription,
            _drag_key_interceptor: Self::cancel_drags_with_escape(window, cx),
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
                let exists = is_file(&path, cx.background_executor()).await;
                let updated = this.update(cx, |this, cx| {
                    this.recent_checks.remove(&path);
                    if let Ok(exists) = exists
                        && this.recent_presence.insert(path, exists) != Some(exists)
                    {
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
        self.session.update(cx, |session, cx| {
            session.set_geometry(key, geometry, display, cx);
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
        let all_files = self
            .all_files
            .as_ref()
            .map(|search| search.read(cx).saved(cx));

        let key = self.key;
        self.session.update(cx, |session, cx| {
            session.set_layout(key, layout, all_files, cx);
        });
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

        let (title, message) = config_problem_text(&problem);
        let notice = Notice::warning(message)
            .with_title(title)
            .with_details(problem.error)
            .with_timeout(NoticeTimeout::After(CONFIG_NOTICE_TIMEOUT))
            .when_some(problem.backup, |notice, path| {
                let label = if cfg!(target_os = "macos") {
                    translate!("config-load-error-reveal")
                } else {
                    translate!("config-load-error-reveal-folder")
                };

                notice.with_action("config-show-in-finder", label, move |_, cx| {
                    cx.reveal_path(&path);
                })
            });

        window.defer(cx, move |window, cx| notice.show(window, cx));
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
    pub fn restore_layout(
        layout: DockAreaState,
        all_files: Option<SavedSearch>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let layout = in_one_strip(layout);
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

            info!(tabs = sessions.len(), "Restored the window's tabs");
            for session in sessions {
                let path = session.read(cx).path().to_path_buf();
                Self::resolve_key(&session, path.clone(), cx);
                this.add_session(session, path, window, cx);
            }

            if let Some(saved) = all_files {
                let search = this.open_all_files(window, cx);
                if AppState::config(cx).startup.restore_search.is_on() {
                    search.update(cx, |search, cx| search.restore(saved, window, cx));
                } else {
                    // The tabs didn't get back that their panes made room.
                    for session in &this.open_sessions {
                        session.update(cx, FileSessionPanel::set_search_aside);
                    }
                }
            }

            if let Some(active) = displayed_panels(&groups).first().copied() {
                this.focus_tab(active, window, cx);
            }

            cx.notify();
        });
    }

    fn resolve_key(session: &Entity<FileSessionPanel>, path: PathBuf, cx: &Context<Self>) {
        let id = session.entity_id();
        let resolving = resolve_files(vec![path], cx);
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
            this.session.update(cx, |session, cx| {
                session.set_search_pane_height(event.0, cx);
            });
        })
        .detach();

        self.file_keys.insert(session.entity_id(), key);
        self.open_sessions.push(session);
    }

    /// Opens dropped files, and the files of dropped folders, here, or in a new
    /// window if the settings say so and this one already has tabs.
    fn open_dropped(paths: Vec<PathBuf>, window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let dropped = resolve_dropped(&paths, cx.background_executor()).await;
            let updated = this.update_in(cx, |this, window, cx| match dropped {
                Err(Stalled) => show_drop_not_responding(&paths, window, cx),
                Ok(Ok(Dropped { files, problems })) => {
                    if !problems.is_empty() {
                        show_folder_problems(&problems, window, cx);
                    }

                    let in_new_window = match AppState::config(cx).windows.open_files_in {
                        OpenFilesIn::NewTab => false,
                        OpenFilesIn::NewWindow => !this.open_sessions.is_empty(),
                    };

                    if files.is_empty() {
                        debug!("Nothing that was dropped can be opened");
                    } else if in_new_window {
                        info!(count = files.len(), "Opening dropped files in a new window");
                        // The new window is placed next to this one.
                        cx.defer(move |cx| main_windows::open(StartupFiles::resolved(files), cx));
                    } else {
                        this.open_resolved_files(files, window, cx);
                    }
                }
                Ok(Err(TooManyFiles { count, .. })) => main_windows::show_too_many_files(count, window, cx),
            });

            if updated.is_err() {
                trace!("Window closed before dropped files were resolved");
            }
        })
        .detach();
    }

    pub fn open_files(paths: Vec<PathBuf>, window: &Window, cx: &Context<Self>) {
        let resolving = resolve_files_within(paths, OPEN_RESOLVE_TIMEOUT, cx);
        cx.spawn_in(window, async move |this, cx| {
            let resolved = resolving.await;
            let updated = this.update_in(cx, |this, window, cx| {
                this.open_resolved_files(resolved, window, cx);
            });

            if updated.is_err() {
                trace!("Window closed before files to open were resolved");
            }
        })
        .detach();
    }

    fn show_if_open(
        &mut self,
        path: &Path,
        key: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<EntityId> {
        let id = self
            .open_sessions
            .iter()
            .find(|session| {
                self.file_keys
                    .get(&session.entity_id())
                    .is_some_and(|open| open == key)
                    || session.read(cx).path() == path
            })?
            .entity_id();

        debug!(path = %path.display(), "The file is already open; showing its tab");
        let panel = PanelId::from(id);
        self.dock_area
            .update(cx, |area, cx| area.select_panel(panel, window, cx));

        self.focus_tab(panel, window, cx);
        Some(id)
    }

    fn open_resolved(&mut self, path: PathBuf, key: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> EntityId {
        if let Some(id) = self.show_if_open(&path, &key, window, cx) {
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
        let search_all = self.open_sessions.is_empty() && AppState::search(cx).all_files.is_on();
        self.add_session(session.clone(), key, window, cx);

        trace!(path = %logged_path, total_open_tabs = self.open_sessions.len(), "Adding the tab to the window");
        let panel_id = PanelId::from(session.entity_id());
        let view = panel_handle(session.clone());
        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(view, DockPlacement::Center, None, window, cx);
        });

        if search_all && self.all_files.is_none() {
            self.open_all_files(window, cx);
        }

        if self.all_files.is_some() {
            session.update(cx, FileSessionPanel::set_search_aside);
        }

        self.focus_tab(panel_id, window, cx);
        cx.notify();
        id
    }

    /// Forgets what belonged to closed tabs, and tells the launches that
    /// waited for them.
    fn prune_file_keys(&mut self, window: &Window, cx: &mut App) {
        let open: HashSet<EntityId> = self.open_sessions.iter().map(Entity::entity_id).collect();
        self.file_keys.retain(|id, _| open.contains(id));
        self.moving
            .retain(|panel| open.iter().any(|id| PanelId::from(*id) == *panel));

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
        let target = self.active_session().cloned();

        let Some(session) = target else {
            debug!("No tab to close");
            return;
        };

        self.close_session(&session, window, cx);
    }

    pub fn close_tab(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session_of(panel).cloned() {
            self.close_session(&session, window, cx);
        }
    }

    fn close_session(&mut self, session: &Entity<FileSessionPanel>, window: &mut Window, cx: &mut Context<Self>) {
        info!(path = %session.read(cx).path().display(), "Closing a tab");
        self.remove_session(session, window, cx);
    }

    fn remove_session(&mut self, session: &Entity<FileSessionPanel>, window: &mut Window, cx: &mut Context<Self>) {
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

    #[must_use]
    pub fn can_move_tab(&self) -> bool {
        self.open_sessions.len() > self.moving.len() + 1
    }

    pub fn move_tab_to_new_window(&mut self, panel: PanelId, window: &Window, cx: &mut Context<Self>) {
        self.move_tab(panel, None, window, cx);
    }

    fn move_tab(&mut self, panel: PanelId, released: Option<Released>, window: &Window, cx: &mut Context<Self>) {
        let source = MoveSource {
            window: window.window_handle(),
            view: cx.weak_entity(),
            panel,
        };

        let Some(tab) = self.moved_tab(source, cx).filter(|_| self.can_move_tab()) else {
            debug!("The tab was closed, can't be moved, or is being moved already");
            return;
        };

        self.moving.insert(panel);
        info!(path = %tab.session.read(cx).path().display(), "Moving a tab to a new window");
        cx.defer(move |cx| main_windows::open_moved(tab, released, cx));
    }

    fn moved_tab(&self, source: MoveSource, cx: &App) -> Option<MovedTab> {
        let session = self.session_of(source.panel)?.clone();
        if self.moving.contains(&source.panel) {
            return None;
        }

        let key = self
            .file_keys
            .get(&session.entity_id())
            .cloned()
            .unwrap_or_else(|| session.read(cx).path().to_path_buf());

        Some(MovedTab {
            source,
            session,
            key,
        })
    }

    fn move_active_tab_to_new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }

        self.refresh_active_panel(window, cx);
        if let Some(panel) = self.active_panel {
            self.move_tab_to_new_window(panel, window, cx);
        }
    }

    pub fn take_tab(tab: MovedTab, window: &Window, cx: &mut Context<Self>) {
        cx.defer_in(window, move |this, window, cx| {
            this.adopt(&tab, None, window, cx);
        });
    }

    fn join(&mut self, source: &MoveSource, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = source.tab(cx) else {
            debug!("The released tab was closed, or is being moved already");
            return;
        };

        let path = tab.session.read(cx).path().to_path_buf();
        info!(path = %path.display(), "Moving a tab to another window");
        if let Some(id) = self.show_if_open(&path, &tab.key, window, cx) {
            Self::replace_tab(&tab, id, window, cx);
        } else {
            let landing = self.landing(position, cx);
            self.adopt(&tab, landing, window, cx);
        }

        source.close_if_empty(cx);
        window.activate_window();
    }

    fn landing(&self, position: Point<Pixels>, cx: &App) -> Option<InsertTarget> {
        let node = self.node_of(self.active_panel?, cx)?;
        Some(InsertTarget::Tabs {
            node,
            ix: self.tab_strips.slot_at(node, position),
            activate: true,
        })
    }

    #[cfg(test)]
    pub fn split_off(
        &self,
        ix: usize,
        placement: gpui_kit::component::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = PanelId::from(self.open_sessions[ix].entity_id());
        let node = self.node_of(panel, cx).expect("the tab is in a strip");
        let target = InsertTarget::Split {
            node,
            placement,
            size: None,
        };

        self.dock_area.update(cx, |area, cx| {
            area.move_panel(panel, target, window, cx);
        });
    }

    #[cfg(test)]
    pub fn file_names_by_group(&self, cx: &App) -> Vec<Vec<String>> {
        self.tab_groups(cx)
            .iter()
            .map(|group| self.file_names(&group.panels, cx))
            .collect()
    }

    #[cfg(test)]
    fn file_names(&self, panels: &[PanelId], cx: &App) -> Vec<String> {
        panels
            .iter()
            .filter_map(|panel| self.session_of(*panel))
            .map(|session| display_file_name(session.read(cx).path()))
            .collect()
    }

    fn node_of(&self, panel: PanelId, cx: &App) -> Option<NodeId> {
        self.dock_area
            .read(cx)
            .layout(DockPlacement::Center)?
            .find_panel_node(panel)
    }

    fn adopt(&mut self, tab: &MovedTab, landing: Option<InsertTarget>, window: &mut Window, cx: &mut Context<Self>) {
        let old = &tab.session;
        let height = search_pane_height(self.session.read(cx).state().search_pane_height);
        let session = cx.new(|cx| FileSessionPanel::moved_from(old, height, window, cx));
        let path = session.read(cx).path().to_path_buf();
        let is_resolved = tab.key != path;
        self.add_session(session.clone(), tab.key.clone(), window, cx);
        if !is_resolved {
            Self::resolve_key(&session, path, cx);
        }

        if self.all_files.is_some() && session.read(cx).search_query(cx).is_none() {
            session.update(cx, FileSessionPanel::set_search_aside);
        }

        let id = session.entity_id();
        self.insert_tab(session, landing, window, cx);
        self.focus_tab(PanelId::from(id), window, cx);
        // Before the other window saves its tabs without this one: a crash
        // in between may restore the file twice, but doesn't lose it.
        self.save_layout(cx);
        Self::replace_tab(tab, id, window, cx);
        cx.notify();
    }

    fn insert_tab(
        &self,
        session: Entity<FileSessionPanel>,
        landing: Option<InsertTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = PanelId::from(session.entity_id());
        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(
                panel_handle(session),
                DockPlacement::Center,
                None,
                window,
                cx,
            );

            if let Some(target) = landing {
                area.move_panel(panel, target, window, cx);
            }
        });
    }

    fn replace_tab(tab: &MovedTab, id: EntityId, window: &Window, cx: &mut Context<Self>) {
        main_windows::tab_moved(
            (tab.source.window.window_id(), tab.session.entity_id()),
            (window.window_handle().window_id(), id),
            cx,
        );

        tab.source.remove(cx);
    }

    fn tab_taken(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session_of(panel).cloned() else {
            debug!("The tab was closed while it was moved");
            return;
        };

        let had_focus = session.focus_handle(cx).contains_focused(window, cx);
        self.remove_session(&session, window, cx);
        if had_focus && let Some(active) = self.active_panel {
            self.focus_tab(active, window, cx);
        }
    }

    pub fn open_in_text_editor(&self, panel: PanelId, window: &Window, cx: &App) {
        if let Some(session) = self.session_of(panel) {
            text_editor::open(session.read(cx).path().to_path_buf(), window, cx);
        }
    }

    fn open_active_in_text_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }

        self.refresh_active_panel(window, cx);
        if let Some(panel) = self.active_panel {
            self.open_in_text_editor(panel, window, cx);
        }
    }

    fn tab_groups(&self, cx: &App) -> Vec<TabGroup> {
        self.dock_area
            .read(cx)
            .layout(DockPlacement::Center)
            .map_or_else(Vec::new, tab_groups)
    }

    fn refresh_active_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self.tab_groups(cx);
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

        let active = choose_active_panel(&groups, focused, self.active_panel);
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
        let group = groups
            .iter()
            .find(|group| {
                self.active_panel
                    .is_some_and(|active| group.panels.contains(&active))
            })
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

    fn shift_tab(&self, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.active_panel else {
            return;
        };

        let groups = self.tab_groups(cx);
        let Some(group) = groups.iter().find(|group| group.panels.contains(&panel)) else {
            return;
        };

        let node = self
            .dock_area
            .read(cx)
            .layout(DockPlacement::Center)
            .and_then(|tree| tree.find_panel_node(panel));

        let (Some(node), Some(ix)) = (node, shifted_tab(group.active_ix, group.panels.len(), left)) else {
            return;
        };

        let target = InsertTarget::Tabs {
            node,
            ix: Some(ix),
            activate: true,
        };

        self.dock_area
            .update(cx, |area, cx| area.move_panel(panel, target, window, cx));

        cx.notify();
    }

    /// Moves the focus to a tab that was just shown, as clicking it does, and
    /// makes it the active one. An open dialog keeps the focus.
    fn focus_tab(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session_of(panel)
            && !window.has_active_dialog(cx)
        {
            session.focus_handle(cx).focus(window, cx);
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

impl WatchTower {
    /// Shows the search below the files if it isn't on, and puts the focus in
    /// its query field. It takes over the search of `source`,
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
            Some(search) => search.clone(),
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
        info!("Turning on the search across files");
        let search = cx.new(|cx| AllFilesSearch::new(window, cx));
        self.add_all_files(search.clone(), window, cx);
        self.update_all_files(window, cx);
        self.save_layout(cx);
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

        self.all_files_height = search_pane_height(self.session.read(cx).state().search_pane_height);
        self.all_files_split = Self::create_all_files_split(cx);
        self.all_files = Some(search);
    }

    fn create_all_files_split(cx: &mut Context<Self>) -> Entity<ResizableState> {
        let split = cx.new(|_| ResizableState::default());
        cx.subscribe(&split, |this, split, _: &ResizablePanelEvent, cx| {
            if let Some(&height) = split.read(cx).sizes().get(1) {
                this.session
                    .update(cx, |session, cx| session.set_search_pane_height(height, cx));
            }
        })
        .detach();

        split
    }

    fn toggle_all_files(&mut self, session: &Entity<FileSessionPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.all_files.clone() else {
            self.show_all_files(Some(session), window, cx);
            return;
        };

        if window.has_active_dialog(cx) {
            return;
        }

        let SavedSearch { query, options, .. } = search.read(cx).saved(cx);
        self.close_all_files(window, cx);
        session.update(cx, |session, cx| {
            session.return_to_search(query, options, window, cx);
        });
    }

    fn set_all_files_toggle(&self, on: Toggle, cx: &mut Context<Self>) {
        for session in &self.open_sessions {
            session.update(cx, |session, cx| session.set_all_files_toggle(on, cx));
        }
    }

    fn highlight_in_files(&self, matcher: Option<&SearchMatcher>, cx: &mut Context<Self>) {
        for session in &self.open_sessions {
            session.update(cx, |session, cx| {
                session.set_all_files_matcher(matcher.cloned(), cx);
            });
        }
    }

    /// Tells the search which files are open, in the order of their tabs.
    /// Without files there is nothing to search, so it is turned off.
    fn update_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.all_files.clone() else {
            return;
        };

        if self.open_sessions.is_empty() {
            self.close_all_files(window, cx);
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
            .map(|(session, label)| ResultFile {
                id: session.entity_id(),
                source: session.read(cx).buffer().read(cx).source().clone(),
                label: match label.parent {
                    Some(parent) => format!("{parent}/{}", label.name).into(),
                    None => label.name.into(),
                },
                buffer: session.read(cx).buffer().downgrade(),
            })
            .collect();

        search.update(cx, |search, cx| search.set_files(files, cx));
        self.set_all_files_toggle(Toggle::On, cx);
        // A file opened since highlights the search too.
        let matcher = search.read(cx).shared_matcher().cloned();
        self.highlight_in_files(matcher.as_ref(), cx);
    }

    fn close_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        info!("Turning off the search across files");
        self.all_files = None;
        self.highlight_in_files(None, cx);
        self.set_all_files_toggle(Toggle::Off, cx);
        if let Some(active) = self.active_panel {
            self.focus_tab(active, window, cx);
        }

        self.save_layout(cx);
        cx.notify();
    }

    fn focused_all_files(&self, window: &Window, cx: &App) -> Option<Entity<AllFilesSearch>> {
        self.all_files
            .as_ref()
            .filter(|search| search.focus_handle(cx).contains_focused(window, cx))
            .cloned()
    }

    /// Shows a result in its file's tab. The focus stays in the results, to go
    /// on to the next.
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

        cx.notify();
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

impl WatchTower {
    fn on_tab_dragged(&mut self, event: &DragMoveEvent<DragPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let drag = event.drag(cx);
        let tab = DraggedTab {
            panel: drag.panel(),
            offset: drag.drag_offset(),
            window: event.bounds,
        };

        if self.session_of(tab.panel).is_none() {
            self.end_drag(cx);
            return;
        }

        self.drag_out.note(tab);
        if event.event.pressed_button.is_none() {
            debug!("The button was released unnoticed");
            self.cancel_drag(window, cx);
            return;
        }

        let position = event.event.position;
        let target = if tab.window.contains(&position) {
            None
        } else {
            drop_target::open_to_drop_at(position, window, cx)
        };

        if let Some(left) = self.drag_out.move_over(target.map(|target| target.window)) {
            drop_target::hide_drop(left, cx);
        }

        if let Some(target) = target {
            drop_target::show_drop(target, cx);
        }
    }

    #[must_use]
    pub const fn drag_target(&self) -> Option<AnyWindowHandle> {
        self.drag_out.target()
    }

    fn end_drag(&mut self, cx: &mut App) {
        if let Some(target) = self.drag_out.clear() {
            drop_target::hide_last_drop(target, cx);
        }
    }

    fn on_released_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let highlighted = self.drag_out.target();
        let tab = self.drag_out.release(event.position);
        self.end_drag(cx);
        let Some(tab) = tab else {
            return;
        };

        if !cx.has_active_drag() || window.has_active_dialog(cx) {
            return;
        }

        let released = Released {
            pointer: window.bounds().origin + event.position,
            offset: tab.offset,
        };

        let far = tab.is_far_outside(event.position);
        let source = MoveSource {
            window: window.window_handle(),
            view: cx.weak_entity(),
            panel: tab.panel,
        };

        let targeting = drop_target::targeting(cx).filter(|_| drop_target::can_join(cx));
        if targeting == Some(Targeting::AfterRelease) {
            pending_drop::wait(source, released, far, None, cx);
            return;
        }

        let target = drop_target::at_release(event.position, highlighted, window, cx);
        if targeting == Some(Targeting::Confirmed) {
            let proposal = Proposal {
                pointer: drop_target::on_screen(event.position, window),
                target,
            };

            pending_drop::wait(source, released, far, Some(proposal), cx);
        } else if let Some(target) = target {
            cx.defer(move |cx| main_windows::drop_on(target, &source, cx));
        } else if far {
            self.move_tab(tab.panel, Some(released), window, cx);
        }
    }

    fn watch_pointer(cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || event.pressed_button.is_some()
                        || !pending_drop::is_awaited(cx)
                    {
                        return;
                    }

                    let position = event.position;
                    let updated = view.update(cx, |this, cx| {
                        this.on_pointer_arrived(position, bounds, window, cx);
                    });

                    if updated.is_err() {
                        trace!("The window closed before it got the pointer");
                    }
                });

                window.on_mouse_event(|event: &MouseExitEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }

                    if pending_drop::is_awaited(cx) {
                        pending_drop::pointer_left(window.window_handle(), cx);
                    } else {
                        // Not while waiting: this makes a move, which would
                        // look like the pointer coming back.
                        pointer_exit::hide_tooltips(event, window, cx);
                    }
                });

                window.on_mouse_event(|_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && pending_drop::is_awaited(cx) {
                        pending_drop::discard(cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn on_pointer_arrived(
        &mut self,
        position: Point<Pixels>,
        visible: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = window.window_handle();
        let Some(drop) = pending_drop::pointer_arrived(here, cx) else {
            return;
        };

        let is_confirmed = drop.is_confirmed_at(drop_target::on_screen(position, window));
        if drop.source().window() == here || !visible.contains(&position) || !is_confirmed {
            drop.over_no_window(cx);
            return;
        }

        let position = drop
            .proposed_in(here)
            .map_or(position, |target| target.position);

        self.accept_tab(drop.source(), position, window, cx);
    }

    pub fn accept_tab(
        &mut self,
        source: &MoveSource,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            debug!("A dialog is open; the released tab stays in its window");
        } else {
            self.join(source, position, window, cx);
        }
    }

    fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_own = self.drag_out.is_dragging();
        // Before stopping it, as the dock forgets a highlight only during a drag.
        self.end_drag(cx);
        let cancelled = is_own && cx.stop_active_drag(window);
        if cancelled {
            debug!("Cancelled dragging a tab");
        }

        cancelled
    }

    fn cancel_drags_with_escape(window: &Window, cx: &mut Context<Self>) -> Subscription {
        let handle = window.window_handle();
        let view = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" || window.window_handle() != handle {
                return;
            }

            let cancelled = view.update(cx, |this, cx| this.cancel_drag(window, cx));
            if matches!(cancelled, Ok(true)) {
                cx.stop_propagation();
            }
        })
    }

    fn on_tab_drags(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let root = root
            .on_drag_move(cx.listener(Self::on_tab_dragged))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_released_outside))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| {
                this.end_drag(cx);
            }))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.end_drag(cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.end_drag(cx);
            }));

        // On macOS, a release with Control held counts as the right button's.
        [MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .fold(root, |root, button| {
                root.on_mouse_up_out(
                    button,
                    cx.listener(|this, _, _, cx| {
                        this.end_drag(cx);
                    }),
                )
            })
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
            .on_action(cx.listener(|this, _: &MoveTabLeft, window, cx| this.shift_tab(true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, window, cx| this.shift_tab(false, window, cx)))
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
            let Some(search) = &self.all_files else {
                return self.dock_area.clone().into_any_element();
            };

            return v_resizable("all-files-split")
                .with_state(&self.all_files_split)
                .child(
                    resizable_panel()
                        .size_range(FILES_MIN_HEIGHT..px(10000.0))
                        .child(self.dock_area.clone()),
                )
                .child(
                    resizable_panel()
                        .size(self.all_files_height)
                        .size_range(SEARCH_PANE_MIN_HEIGHT..SEARCH_PANE_MAX_HEIGHT)
                        .child(search.clone()),
                )
                .into_any_element();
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
            .on_drop(cx.listener(|_this, paths: &ExternalPaths, window, cx| {
                Self::open_dropped(paths.paths().to_vec(), window, cx);
            }))
            .on_action(cx.listener(|_this, _: &OpenFile, window, cx| {
                open_file_dialog(cx.weak_entity(), window.window_handle(), cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.close_active_tab(window, cx);
            }))
            .on_action(|_: &About, window, cx| crate::app::about_dialog::open(window, cx))
            .on_action(cx.listener(|_this, action: &OpenRecentFile, window, cx| {
                Self::open_files(vec![action.path.clone()], window, cx);
            }))
            .on_action(cx.listener(|this, action: &RemoveRecentFile, _, cx| {
                this.session
                    .update(cx, |session, cx| session.remove_recent(&action.path, cx));
            }))
            .on_action(cx.listener(|this, _: &ClearRecentFiles, _, cx| {
                this.session.update(cx, SessionStore::clear_recent_files);
            }));

        let root = root.on_action(cx.listener(|this, _: &SearchAllFiles, window, cx| {
            // From the search itself, the command only goes to the query field.
            let source = match this.focused_all_files(window, cx) {
                Some(_) => None,
                None => this.active_session().cloned(),
            };

            this.show_all_files(source.as_ref(), window, cx);
        }));

        let root = root.when(self.can_move_tab(), |root| {
            root.on_action(cx.listener(|this, _: &MoveTabToNewWindow, window, cx| {
                this.move_active_tab_to_new_window(window, cx);
            }))
        });

        let root = root.when(!self.open_sessions.is_empty(), |root| {
            root.on_action(cx.listener(|this, _: &OpenInTextEditor, window, cx| {
                this.open_active_in_text_editor(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ChooseEncoding, window, cx| {
                open_encoding_menu(&this.encoding_focus, window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| {
                if let Some(session) = this.active_session() {
                    go_to_line::open(session, &this.resting_pointer, window, cx);
                }
            }))
        });

        let root = Self::on_tab_drags(root, cx);
        Self::on_tab_actions(Self::on_log_actions(root, cx), cx)
            .child(Self::watch_pointer(cx))
            .child(self.resting_pointer.watch())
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
                &self.encoding_focus,
                window,
                cx,
            ))
    }
}

fn file_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The title and the message of the notice for `problem`.
fn config_problem_text(problem: &ConfigLoadProblem) -> (String, String) {
    let backup = problem
        .backup
        .as_ref()
        .map(|path| isolate(&display_path(path)));

    if problem.unreadable.is_empty() {
        let message = backup.map_or_else(
            || translate!("config-load-error"),
            |file| translate!("config-load-error-moved", { "file" => file }),
        );

        return (translate!("config-load-error-title"), message);
    }

    let count = problem.unreadable.len();
    let settings = problem
        .unreadable
        .iter()
        .take(MAX_SETTINGS_NAMED)
        .map(|setting| isolate(&escape_controls(&setting.name)))
        .collect::<Vec<_>>()
        .join(", ");

    let settings = if count > MAX_SETTINGS_NAMED {
        format!("{settings}, …")
    } else {
        settings
    };

    let message = backup.map_or_else(
        || translate!("config-settings-unreadable", { "count" => count, "settings" => settings.clone() }),
        |file| {
            translate!("config-settings-unreadable-backup", {
                "count" => count,
                "settings" => settings.clone(),
                "file" => file,
            })
        },
    );

    (
        translate!("config-settings-unreadable-title", { "count" => count }),
        message,
    )
}

/// Finds the files' keys in the background, as a file on an unreachable
/// network share can block for a long time.
pub fn resolve_files(paths: Vec<PathBuf>, cx: &App) -> Task<Vec<ResolvedFile>> {
    let Some(first) = paths.first().cloned() else {
        return Task::ready(Vec::new());
    };

    let given = paths.clone();
    let slots: Vec<_> = paths
        .iter()
        .map(|path| LogReads::of(path).try_slot(ReadKind::Check))
        .collect();

    let resolving = on_own_thread(&first, cx, move || {
        paths
            .into_iter()
            .zip(slots)
            .map(|(path, slot)| match slot {
                Some(_slot) => ResolvedFile::new(path),
                None => ResolvedFile::unresolved_path(path),
            })
            .collect()
    });

    cx.background_executor().spawn(async move {
        resolving
            .await
            .unwrap_or_else(|| ResolvedFile::unresolved(given))
    })
}

/// As [`resolve_files`], with the paths as given if that takes too long.
pub fn resolve_files_within(paths: Vec<PathBuf>, timeout: Duration, cx: &App) -> Task<Vec<ResolvedFile>> {
    let resolving = resolve_files(paths.clone(), cx);
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        resolving
            .with_timeout(timeout, &executor)
            .await
            .unwrap_or_else(|_| {
                info!(
                    files = paths.len(),
                    ?timeout,
                    "Files are slow to resolve; opening them by the paths given"
                );

                ResolvedFile::unresolved(paths)
            })
    })
}

/// What was dropped on a window.
#[derive(Debug)]
struct Dropped {
    files: Vec<ResolvedFile>,
    problems: Vec<FolderError>,
}

async fn resolve_dropped(
    paths: &[PathBuf],
    executor: &BackgroundExecutor,
) -> Result<Result<Dropped, TooManyFiles>, Stalled> {
    let dropped = paths.to_vec();
    let expand = move |_: &ReadControl| {
        let Expanded {
            mut files,
            problems,
        } = folders::expand(dropped, MAX_FOLDER_FILES, None)?;

        files.retain(|path| path.is_file());
        files.sort_by(|a, b| crate::natural_sort::natural_path_cmp(a, b));
        Ok(Dropped {
            files: files.into_iter().map(ResolvedFile::new).collect(),
            problems,
        })
    };

    read_in_slot(paths, ReadKind::Check, executor, || {}, expand).await
}

fn show_drop_not_responding(paths: &[PathBuf], window: &mut Window, cx: &mut App) {
    info!(
        paths = paths.len(),
        "What was dropped is on something that isn't responding"
    );

    let names = paths
        .iter()
        .map(|path| isolate(&display_file_name(path)))
        .collect::<Vec<_>>()
        .join(", ");

    Notice::warning(translate!("drop-not-responding", { "files" => names })).show(window, cx);
}

fn show_folder_problems(problems: &[FolderError], window: &mut Window, cx: &mut App) {
    let names = problems
        .iter()
        .map(|problem| isolate(&display_file_name(problem.folder())))
        .collect::<Vec<_>>()
        .join(", ");

    let unreadable = problems
        .iter()
        .filter(|problem| matches!(problem, FolderError::Read { .. }))
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    info!(
        folders = problems.len(),
        "Dropped folders without files to open"
    );

    Notice::warning(translate!("folder-no-files", { "folders" => names }))
        .when(!unreadable.is_empty(), |notice| {
            notice.with_details(unreadable)
        })
        .show(window, cx);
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
                WatchTower::open_files(paths, window, cx);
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
        TabGroup, TabTarget, WatchTower, choose_active_panel, displayed_panels, file_key, shifted_tab, target_tab,
    };
    use crate::commands::actions::{ChooseEncoding, CloseActiveTab, OpenInTextEditor, SearchAllFiles};
    use crate::controls::display_file_name;
    use crate::log_read::held;
    use crate::search::all_files::AllFilesSearch;
    use crate::search::pane::{SavedResults, SavedSearch, SearchPane};
    use crate::session::file_session_panel::{FileSessionPanel, SavedTab};
    use crate::session::text_editor::stand_in;
    use crate::session_state::{SavedWindow, SessionStore};
    use crate::style::SEARCH_PANE_HEIGHT;
    use crate::test_support::{assert_controls_are_named, choose_item, menu_items, outlast_stall, settle};
    use gpui_kit::component::dock::{DockPlacement, panel_handle};
    use gpui_kit::component::{Root, WindowExt as _};
    use gpui_kit::prelude::*;
    use gpui_kit::{Focusable as _, TestAppContext};
    use rstest::rstest;
    use std::path::Path;
    use watch_tower_tail::TextEncoding;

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
            let key = SessionStore::global(cx).update(cx, |session, cx| {
                session.add_window(SavedWindow::default(), cx)
            });
            let view = cx.new(|cx| WatchTower::new(key, window, cx));
            app = Some(view.clone());
            Root::new(view, window, cx)
        });

        cx.simulate_accessibility_activation();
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
            let key = SessionStore::global(cx).update(cx, |session, cx| {
                session.add_window(SavedWindow::default(), cx)
            });
            let view = cx.new(|cx| WatchTower::new(key, window, cx));
            app = Some(view.clone());
            Root::new(view, window, cx)
        });

        cx.simulate_accessibility_activation();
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

    fn in_tab_finder(row: &gpui_kit::test::ElementSnapshot) -> bool {
        row.path().contains(&"tab-finder-list".into())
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
                .filter(|row| in_tab_finder(row))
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
        cx.update(|window, cx| window.input("db.log", cx));
        cx.run_until_parked();
        let rows = cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(gpui_kit::Role::ListBoxOption)
                .iter()
                .filter(|row| in_tab_finder(row))
                .count()
        });

        assert_eq!(rows, 1);
        cx.update(|window, cx| window.press("enter", cx));
        cx.run_until_parked();
        assert_eq!(selected_tab(cx), Some(1));
    }

    #[gpui_kit::test]
    fn arrow_keys_choose_a_tab_in_the_tab_list(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        let named = (watch_tower_localization::translate!("tab-list-label"), 3);
        assert!(cx.update(crate::test_support::list_sizes).contains(&named));
        click(cx, "tab-list");
        let sizes = cx.update(crate::test_support::list_sizes);
        assert_eq!(
            sizes.iter().filter(|size| **size == named).count(),
            2,
            "{sizes:?}"
        );

        for key in ["up", "up", "up", "down", "enter"] {
            cx.update(|window, cx| window.press(key, cx));
            cx.run_until_parked();
        }

        assert_eq!(selected_tab(cx), Some(1));
    }

    #[gpui_kit::test]
    fn the_active_tab_moves_along_the_strip_by_command(cx: &mut TestAppContext) {
        use crate::commands::actions::{MoveTabLeft, MoveTabRight};
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        cx.dispatch_action(MoveTabLeft);
        assert_eq!(tab_order(cx), ["a.log", "c.log", "b.log"]);
        assert_eq!(selected_tab(cx), Some(1), "it stays shown");
        cx.dispatch_action(MoveTabRight);
        cx.dispatch_action(MoveTabRight);
        assert_eq!(tab_order(cx), ["a.log", "b.log", "c.log"]);
    }

    #[gpui_kit::test]
    fn every_window_control_has_an_accessible_name(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        let checked = cx.update(assert_controls_are_named);
        assert!(checked >= 15, "checked {checked} controls");
        click(cx, "tab-list");
        cx.update(assert_controls_are_named);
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

    fn drop_paths(cx: &mut gpui_kit::VisualTestContext, paths: Vec<std::path::PathBuf>) {
        let position = cx.update(|window, _| {
            let size = window.viewport_size();
            gpui_kit::point(size.width / 2.0, size.height / 2.0)
        });

        cx.simulate_event(gpui_kit::FileDropEvent::Entered {
            position,
            paths: gpui_kit::ExternalPaths(paths.into()),
        });

        cx.simulate_event(gpui_kit::FileDropEvent::Submit { position });
        cx.run_until_parked();
    }

    fn notice_count(cx: &mut gpui_kit::VisualTestContext) -> usize {
        use gpui_kit::component::WindowExt as _;
        cx.update(|window, cx| window.notifications(cx).len())
    }

    #[test]
    fn the_notice_names_a_few_of_the_unreadable_settings() {
        let problem = |names: &[&str]| watch_tower_config::ConfigLoadProblem {
            error: String::new(),
            unreadable: names
                .iter()
                .map(|name| watch_tower_config::UnreadableSetting {
                    name: (*name).to_owned(),
                    error: String::new(),
                })
                .collect(),
            backup: Some("config.toml.bak".into()),
        };

        let (one_title, one) = super::config_problem_text(&problem(&["search.live"]));
        assert!(
            one.contains("search.live") && one.contains("config.toml.bak"),
            "{one}"
        );
        let (many_title, many) = super::config_problem_text(&problem(&["a", "b", "c", "hidden"]));
        assert!(many.contains('…') && !many.contains("hidden"), "{many}");
        assert_ne!(one_title, many_title);
        let (title, _) = super::config_problem_text(&problem(&[]));
        assert_ne!(title, one_title);
    }

    #[gpui_kit::test]
    fn a_dropped_folder_opens_its_files(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let folder = tmp.path().join("logs");
        std::fs::create_dir(&folder).expect("create the folder");
        for name in ["c10.log", "c9.log"] {
            std::fs::write(folder.join(name), "line\n").expect("write the log");
        }

        drop_paths(cx, vec![folder]);
        assert_eq!(open_names(&app, cx), ["a.log", "c9.log", "c10.log"]);
        assert_eq!(notice_count(cx), 0);
    }

    #[gpui_kit::test]
    fn a_dropped_folder_that_opens_nothing_shows_a_notice(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let (empty, full) = (tmp.path().join("empty"), tmp.path().join("full"));
        for folder in [&empty, &full] {
            std::fs::create_dir(folder).expect("create the folder");
        }

        for ix in 0..=watch_tower_ipc::MAX_FOLDER_FILES {
            std::fs::write(full.join(format!("{ix}.log")), "").expect("write the log");
        }

        drop_paths(cx, vec![empty]);
        assert_eq!(notice_count(cx), 1);
        drop_paths(cx, vec![full]);
        assert_eq!(notice_count(cx), 2);
        assert_eq!(open_names(&app, cx), ["a.log"]);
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
        use gpui_kit::{point, px};
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        assert_eq!(tab_order(cx), ["a.log", "b.log", "c.log"]);
        let mut drag = |from: usize, to: usize, right_half: bool| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let from = window.find(("session-tab", from)).bounds().center();
                let to = window.find(("session-tab", to)).bounds();
                let quarter = to.size.width / 4.0;
                let offset = if right_half { quarter } else { -quarter };
                window.drag(from, to.center() + point(offset, px(0.0)), cx);
            });

            cx.run_until_parked();
            tab_order(cx)
        };

        assert_eq!(drag(2, 0, true), ["a.log", "c.log", "b.log"]);
        assert_eq!(drag(1, 0, false), ["c.log", "a.log", "b.log"]);
        assert_eq!(
            drag(0, 1, false),
            ["c.log", "a.log", "b.log"],
            "next to where it is"
        );
        assert_eq!(
            drag(2, 1, true),
            ["c.log", "a.log", "b.log"],
            "next to where it is"
        );
        assert_eq!(drag(0, 2, false), ["a.log", "c.log", "b.log"]);
        assert_eq!(drag(0, 2, true), ["c.log", "b.log", "a.log"]);
        assert_eq!(drag(2, 0, false), ["a.log", "c.log", "b.log"]);
        assert_eq!(open_names(&app, cx).len(), 3, "no tab opened or closed");
        assert_eq!(selected_tab(cx), Some(0), "the dragged tab is shown");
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

    #[rstest]
    #[case(1, 3, true, Some(0))]
    #[case(1, 3, false, Some(2))]
    #[case(0, 3, true, None)]
    #[case(2, 3, false, None)]
    fn a_tab_moves_one_place_and_stops_at_the_ends(
        #[case] ix: usize,
        #[case] count: usize,
        #[case] left: bool,
        #[case] expected: Option<usize>,
    ) {
        assert_eq!(shifted_tab(ix, count, left), expected);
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
    fn the_search_across_files_has_no_tab(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        click(cx, ("session-tab", 1_usize));
        let search = search_all(&app, "one", cx);

        let groups = panels(&app, cx);
        assert_eq!(groups.len(), 1, "it has no tab");
        assert_eq!(groups[0].panels.len(), 3);
        assert_eq!(groups[0].active_ix, 1, "the same file is shown");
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
        cx.update(assert_controls_are_named);

        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert!(
            app.read_with(cx, |app, _| app.all_files.is_some()),
            "only the toggle turns it off"
        );
        assert_eq!(app.read_with(cx, |app, _| app.tab_count()), 2);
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

        // The command from the search itself leaves its query alone.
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
        cx.update(assert_controls_are_named);
        click(cx, "search-all-files");
        settle(cx);
        assert!(!is_on(cx));
        assert_eq!(shown(cx), [true, false, true]);
        assert_eq!(queries(cx)[0], own);

        // The one takes the place of the other, so the toggle stays put.
        let place = |id: &'static str, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.find(id).bounds()
            })
        };

        let off = place("search-all-files", cx);
        click(cx, "search-all-files");
        settle(cx);
        let on = place("all-files-search-all-files", cx);
        assert!(
            (on.origin.y - off.origin.y).abs() < gpui_kit::px(1.0),
            "{on:?} {off:?}"
        );
        assert!(on.contains(&off.center()), "a second click turns it off");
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

        click(cx, "all-files-search-all-files");
        settle(cx);
        assert_eq!(
            highlighted(cx),
            ["one", "two"],
            "each file's own search, which the shown file took over"
        );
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

    fn open_tab_menu(cx: &mut gpui_kit::VisualTestContext, ix: usize) {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|window, cx| window.right_click(("session-tab", ix), cx));
        cx.run_until_parked();
    }

    fn opened_in_editor(cx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            stand_in::opened(cx)
                .iter()
                .map(|(path, _)| display_file_name(path))
                .collect()
        })
    }

    #[gpui_kit::test]
    fn a_tabs_menu_acts_on_the_tab_it_was_opened_on(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        cx.update(|_, cx| {
            stand_in::install(None, cx);
            crate::commands::shortcuts::apply(cx);
        });

        open_tab_menu(cx, 0);
        assert_eq!(
            menu_items(cx),
            ["Move Tab to New Window", "Open in Text Editor", "Close Tab"].map(|name| (name.to_owned(), true))
        );

        let keys = if cfg!(target_os = "macos") {
            ["kbd:cmd-shift-n", "kbd:cmd-shift-e", "kbd:cmd-w"]
        } else {
            ["kbd:ctrl-shift-n", "kbd:ctrl-e", "kbd:ctrl-w"]
        };

        for key in keys {
            assert!(cx.debug_bounds(key).is_some(), "the menu shows {key}");
        }

        assert_eq!(selected_tab(cx), Some(2), "a right click selects nothing");
        cx.update(assert_controls_are_named);
        choose_item(cx, "Open in Text Editor");
        assert_eq!(opened_in_editor(cx), ["a.log"]);
        assert_eq!(selected_tab(cx), Some(2));

        open_tab_menu(cx, 1);
        choose_item(cx, "Close Tab");
        assert_eq!(open_names(&app, cx), ["a.log", "c.log"]);
        assert_eq!(selected_tab(cx), Some(1), "the shown tab stays shown");

        open_tab_menu(cx, 1);
        choose_item(cx, "Close Tab");
        open_tab_menu(cx, 0);
        assert_eq!(
            menu_items(cx)[0],
            ("Move Tab to New Window".to_owned(), false),
            "the only tab stays"
        );

        choose_item(cx, "Close Tab");
        assert!(open_names(&app, cx).is_empty(), "the last tab closes too");
    }

    #[gpui_kit::test]
    fn a_tabs_menu_follows_its_tab_when_the_tabs_change(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log", "c.log"]);
        cx.update(|_, cx| stand_in::install(None, cx));
        let close = |ix: usize, cx: &mut gpui_kit::VisualTestContext| {
            app.update_in(cx, |app, window, cx| {
                let panel = app.tab_groups(cx)[0].panels[ix];
                app.close_tab(panel, window, cx);
            });

            cx.run_until_parked();
        };

        open_tab_menu(cx, 1);
        close(0, cx);
        assert_eq!(tab_order(cx), ["b.log", "c.log"]);
        choose_item(cx, "Open in Text Editor");
        assert_eq!(opened_in_editor(cx), ["b.log"], "its place changed");

        open_tab_menu(cx, 0);
        close(0, cx);
        choose_item(cx, "Close Tab");
        assert_eq!(open_names(&app, cx), ["c.log"], "its tab was already gone");
    }

    #[gpui_kit::test]
    fn the_text_editor_command_opens_the_active_tabs_file(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        cx.update(|_, cx| {
            stand_in::install(None, cx);
            crate::commands::shortcuts::apply(cx);
            crate::state::AppState::update(cx, crate::state::Changed::empty(), |config| {
                config.editor.program = "Zed".to_owned();
            });
        });

        let key = if cfg!(target_os = "macos") {
            "cmd-shift-e"
        } else {
            "ctrl-e"
        };

        click(cx, ("session-tab", 0_usize));
        press(cx, key);
        assert_eq!(
            cx.update(|_, cx| stand_in::opened(cx)),
            [(tmp.path().join("a.log"), "Zed".to_owned())]
        );
        assert_eq!(notifications(cx), 0);

        let available = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| window.is_action_available(&OpenInTextEditor, cx))
        };

        assert!(available(cx));
        cx.dispatch_action(CloseActiveTab);
        cx.dispatch_action(CloseActiveTab);
        settle(cx);
        assert_eq!(app.read_with(cx, |app, _| app.tab_count()), 0);
        assert!(!available(cx), "there is no file to open");
    }

    #[gpui_kit::test]
    fn the_encoding_is_chosen_with_the_keyboard_and_the_search_follows(cx: &mut TestAppContext) {
        use gpui_kit::px;
        use gpui_kit::test::TestWindowExt as _;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let raw: Vec<u8> = "first\nsecond café\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();

        std::fs::write(tmp.path().join("a.log"), raw).expect("write the log");
        settle(cx);
        let session = app.read_with(cx, |app, _| app.open_sessions[0].clone());
        let results = |cx: &gpui_kit::VisualTestContext| {
            session.read_with(cx, |session, cx| {
                session.search_pane().read(cx).results_view().read(cx).len()
            })
        };

        let searched = SavedTab {
            search_visible: true,
            search: SavedSearch {
                query: "café".to_owned(),
                results: SavedResults::Paused,
                ..SavedSearch::default()
            },
            ..SavedTab::default()
        };

        session.update_in(cx, |session, window, cx| {
            session.restore(searched, window, cx);
        });

        settle(cx);
        assert_eq!(results(cx), 0, "it is read as UTF-8");

        cx.dispatch_action(ChooseEncoding);
        settle(cx);
        let items = menu_items(cx);
        assert_eq!(items[0], ("Detect Automatically".to_owned(), true));
        assert_eq!(items.len(), 1 + TextEncoding::all().count());
        let (menu, window) = cx.update(|window, _| {
            (
                window.find_all("popup-menu")[0].bounds(),
                window.viewport_size(),
            )
        });

        assert!(menu.top() >= px(0.0), "{menu:?}");
        assert!(menu.bottom() <= window.height, "{menu:?}");
        cx.simulate_keystrokes("down down down enter");
        settle(cx);

        let (encoding, lines) = session.read_with(cx, |session, cx| {
            (session.buffer().read(cx).encoding(), session.line_count(cx))
        });

        assert_eq!((encoding, lines), (TextEncoding::Utf16Le, 2));
        assert_eq!(results(cx), 1, "searched again with live search off");
        cx.update(assert_controls_are_named);
    }

    #[gpui_kit::test]
    fn go_to_line_asks_about_the_active_tab_once(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log", "b.log"]);
        std::fs::write(tmp.path().join("b.log"), "line\n".repeat(50)).expect("write the log");
        settle(cx);
        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        let open = |cx: &mut gpui_kit::VisualTestContext| cx.update(gpui_kit::component::WindowExt::has_active_dialog);
        cx.simulate_keystrokes("secondary-l");
        settle(cx);
        assert!(open(cx));

        cx.simulate_keystrokes("secondary-l");
        settle(cx);
        cx.simulate_keystrokes("2 0 enter");
        settle(cx);
        assert!(!open(cx), "the second press opened no other prompt");
        let selected = app.read_with(cx, |app, cx| {
            app.open_sessions
                .iter()
                .map(|session| session.read(cx).log_view().read(cx).position().1)
                .collect::<Vec<_>>()
        });

        assert_eq!(selected, [vec![], vec![19]]);
    }

    fn row_under_pointer(cx: &mut gpui_kit::VisualTestContext) -> Option<usize> {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|window, cx| {
            window.render_frame(cx);
            let pointer = window.mouse_position();
            (0..50_usize).find(|&row| {
                window
                    .try_find(("log-row", row))
                    .is_some_and(|row| row.bounds().contains(&pointer))
            })
        })
    }

    #[gpui_kit::test]
    fn closing_go_to_line_with_the_mouse_leaves_no_row_under_the_pointer(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Modifiers, point, px};
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        std::fs::write(tmp.path().join("a.log"), "line\n".repeat(50)).expect("write the log");
        settle(cx);
        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        let outside = cx.update(|window, cx| {
            window.render_frame(cx);
            (0..50_usize)
                .find_map(|row| window.try_find(("log-row", row)))
                .expect("a line is shown")
                .bounds()
                .origin
                + point(px(20.0), px(50.0))
        });

        for button in [Some("go-to-line-confirm"), Some("close"), None] {
            cx.simulate_keystrokes("secondary-l");
            settle(cx);
            cx.simulate_keystrokes("2 0");
            settle(cx);
            let target = cx.update(|window, cx| {
                window.render_frame(cx);
                button.map_or(outside, |id| {
                    window.within("surface").find(id).bounds().center()
                })
            });

            cx.simulate_click(target, Modifiers::default());
            settle(cx);
            assert!(!cx.update(WindowExt::has_active_dialog));
            assert_eq!(row_under_pointer(cx), None, "{button:?}");

            cx.simulate_mouse_move(outside, None, Modifiers::default());
            assert!(row_under_pointer(cx).is_some(), "{button:?}");
        }
    }

    #[gpui_kit::test]
    fn going_to_a_line_with_the_keyboard_outlines_nothing_until_an_arrow_key(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt;
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        std::fs::write(tmp.path().join("a.log"), "line\n".repeat(50)).expect("write the log");
        settle(cx);
        cx.update(|window, cx| {
            crate::commands::shortcuts::apply(cx);
            crate::controls::watch_keyboard_navigation(cx);
            window.activate_window();
        });

        focus_active(&app, cx);
        let session = app
            .read_with(cx, |app, _| app.active_session().cloned())
            .expect("a tab is open");

        let outlined = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| crate::controls::focus_outline(true, window, cx).is_some())
        };

        for keys in ["escape", "2 0 enter"] {
            cx.simulate_keystrokes("secondary-g");
            assert!(!outlined(cx));

            cx.simulate_keystrokes("secondary-l");
            settle(cx);
            assert!(cx.update(WindowExt::has_active_dialog));
            assert!(
                !cx.update(|window, cx| session.focus_handle(cx).contains_focused(window, cx)),
                "neither the log nor its search box has the focus"
            );

            cx.simulate_keystrokes(keys);
            settle(cx);
            assert!(!cx.update(WindowExt::has_active_dialog));
            assert!(cx.update(|window, cx| session.focus_handle(cx).contains_focused(window, cx)));
            assert!(!outlined(cx), "{keys}");

            cx.simulate_keystrokes("down");
            assert!(outlined(cx));
        }
    }

    fn notifications(cx: &mut gpui_kit::VisualTestContext) -> usize {
        use gpui_kit::component::WindowExt as _;
        cx.update(|window, cx| window.notifications(cx).len())
    }

    #[gpui_kit::test]
    fn a_text_editor_that_does_not_start_is_reported(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_app, cx) = open_tabs(cx, tmp.path(), &["a.log"]);
        let error = watch_tower_platform::editor::OpenError::Missing;
        cx.update(|_, cx| stand_in::install(Some(error), cx));
        cx.dispatch_action(OpenInTextEditor);
        cx.run_until_parked();
        assert_eq!(notifications(cx), 1);
    }

    #[gpui_kit::test]
    fn a_file_that_does_not_respond_keeps_no_others_from_opening(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["open.log"]);
        let paths = ["dead.log", "fine.log"].map(|name| tmp.path().join(name));
        for path in &paths {
            std::fs::write(path, "one\n").expect("write the log");
        }

        held::stop_responding(&paths[0]);
        app.update_in(cx, |_, window, cx| {
            WatchTower::open_files(paths.to_vec(), window, cx);
        });

        settle(cx);
        settle(cx);
        app.read_with(cx, |app, cx| {
            let open: Vec<_> = app
                .open_sessions
                .iter()
                .map(|session| session.read(cx).line_count(cx))
                .collect();

            assert_eq!(open, [1, 0, 1]);
        });
    }

    #[gpui_kit::test]
    fn dropping_what_does_not_respond_says_so(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (app, cx) = open_tabs(cx, tmp.path(), &["open.log"]);
        let folder = tmp.path().join("share");
        held::stop_responding(&folder);
        app.update_in(cx, |_, window, cx| {
            WatchTower::open_dropped(vec![folder.clone()], window, cx);
        });

        settle(cx);
        let notices = |cx: &mut gpui_kit::VisualTestContext| cx.update(|window, cx| window.notifications(cx).len());
        assert_eq!(notices(cx), 0);
        outlast_stall(cx);
        assert_eq!(notices(cx), 1);
    }
}
