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
use crate::app::status_bar::{render_status_bar, updated_label};
use crate::commands::actions::{
    About, ActivateLastTab, ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ClearRecentFiles, CloseActiveTab, NextTab, OpenFile, OpenRecentFile, PreviousTab,
    RemoveRecentFile,
};
use crate::controls::{display_file_name, display_path};
use crate::session::file_session_panel::FileSessionPanel;
use crate::session::tab_bar::{WatchTowerSkin, window_drag_region};
use crate::session_state::{RecentFile, SessionState, WindowGeometry};
use crate::state::AppState;
use crate::style::{CONFIG_NOTIFICATION_WIDTH, STATUS_BAR_HEIGHT, TAB_BAR_HEIGHT, default_window_bounds};
use crate::theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    DockArea, DockEvent, DockPlacement, DockSkin, PaneRef, PaneTree, PanelId, PanelStyle, panel_handle,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Selectable as _, Sizable as _, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Div, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, Stateful, Styled as _,
    Subscription, Task, WeakEntity, Window, div,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tracing::{debug, error, info, trace, warn};
use watch_tower_localization::{isolate, translate};

/// How long the window must stay still after a move or resize before its
/// geometry is saved, so a drag writes the session file once, not every frame.
const SAVE_BOUNDS_DEBOUNCE: Duration = Duration::from_millis(500);

/// Window geometry waiting to be saved: the window's frame, and the bounds
/// to keep if it is maximized and no un-maximized bounds were saved before.
#[derive(Debug, Clone, Copy)]
struct PendingGeometry {
    geometry: WindowGeometry,
    fallback: WindowGeometry,
}

/// The root view of the main window: the tabs (or the empty state) and the
/// status bar.
pub struct WatchTower {
    dock_area: Entity<DockArea>,
    _dock_skin: Option<Rc<DockSkin>>,
    focus_handle: FocusHandle,
    open_sessions: Vec<Entity<FileSessionPanel>>,
    /// The tab the user is looking at: the displayed tab of the focused tab
    /// group, as read from the dock's layout.
    active_panel: Option<PanelId>,
    /// Recent files and window geometry, kept between runs.
    session_state: SessionState,
    /// Geometry observed but not saved yet.
    pending_geometry: Option<PendingGeometry>,
    /// Saves the window geometry shortly after the window stops moving.
    save_bounds_task: Option<Task<()>>,
    /// The status bar's "updated … ago" text when it was last drawn.
    status_age: Option<String>,
    /// Redraws the status bar when its age text changes.
    _status_ticker: Task<()>,
    _appearance_subscription: Subscription,
    _bounds_subscription: Subscription,
    _release_subscription: Subscription,
    _quit_subscription: Subscription,
}

// The dock skin is a gpui-kit type without `Debug`.
impl std::fmt::Debug for WatchTower {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchTower")
            .field("open_sessions", &self.open_sessions.len())
            .field("active_panel", &self.active_panel)
            .finish_non_exhaustive()
    }
}

/// The tab each tab group displays, given every group's tabs and its active index.
fn displayed_panels(groups: &[(Vec<PanelId>, usize)]) -> Vec<PanelId> {
    groups
        .iter()
        .filter_map(|(panels, active_ix)| panels.get(*active_ix).copied())
        .collect()
}

/// Picks the active tab: the displayed tab that has focus, else the one that
/// was active before if it is still displayed, else the first displayed tab.
fn choose_active_panel(
    groups: &[(Vec<PanelId>, usize)],
    focused: Option<PanelId>,
    previous: Option<PanelId>,
) -> Option<PanelId> {
    let displayed = displayed_panels(groups);
    focused
        .filter(|panel| displayed.contains(panel))
        .or_else(|| previous.filter(|panel| displayed.contains(panel)))
        .or_else(|| displayed.first().copied())
}

/// Where a tab-switching shortcut goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabTarget {
    Next,
    Previous,
    /// A tab by its 0-based position.
    Index(usize),
    Last,
}

/// The index `target` selects in a group of `count` tabs showing `current`.
/// Next and previous wrap around; an index past the end selects nothing.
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

/// Every tab group in a layout tree, as its tabs and its active index.
fn tab_groups(tree: &PaneTree) -> Vec<(Vec<PanelId>, usize)> {
    let mut groups = Vec::new();
    tree.root().walk(&mut |node| {
        if let PaneRef::Tabs { panels, active_ix } = node.kind() {
            groups.push((panels.to_vec(), active_ix));
        }
    });
    groups
}

impl WatchTower {
    /// # Panics
    /// Never: the dock area's constructor runs before `cx.new` returns.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        info!("Initializing WatchTower root application view");
        theme::apply_for_appearance(ThemeMode::from(window.appearance()).is_dark(), cx);
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            theme::apply_for_appearance(ThemeMode::from(window.appearance()).is_dark(), cx);
        });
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

        cx.subscribe_in(
            &dock_area,
            window,
            |this, area, event: &DockEvent, window, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    trace!("DockArea layout changed; pruning closed panel entities");
                    let area_ref = area.read(cx);
                    let before_len = this.open_sessions.len();
                    this.open_sessions
                        .retain(|session| area_ref.panel(PanelId::from(session.entity_id())).is_some());
                    if this.open_sessions.len() != before_len {
                        debug!(
                            closed = before_len - this.open_sessions.len(),
                            remaining = this.open_sessions.len(),
                            "DockArea synchronized open session entities"
                        );
                    }
                    this.refresh_active_panel(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self::notify_config_problem(window, cx);
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.schedule_bounds_save(window, cx);
        });
        let release_subscription = cx.on_release(|this, _| this.save_pending_geometry());
        let quit_subscription = cx.on_app_quit(|this, _| {
            this.save_pending_geometry();
            std::future::ready(())
        });

        Self {
            dock_area,
            _dock_skin: skin,
            focus_handle,
            open_sessions: Vec::new(),
            active_panel: None,
            session_state: SessionState::load(),
            pending_geometry: None,
            save_bounds_task: None,
            status_age: None,
            _status_ticker: Self::start_status_ticker(cx),
            _appearance_subscription: appearance_subscription,
            _bounds_subscription: bounds_subscription,
            _release_subscription: release_subscription,
            _quit_subscription: quit_subscription,
        }
    }

    /// Checks once a second whether the status bar's age text changed.
    fn start_status_ticker(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this, cx| {
                    let age = this
                        .active_session()
                        .and_then(|session| updated_label(session.read(cx).file_facts(cx).1));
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

    /// Saves the window's size and position half a second after it last changed.
    /// While maximized it keeps the un-maximized bounds and records only that it
    /// is maximized, so the next launch can maximize from them and un-maximize
    /// back to them.
    fn schedule_bounds_save(&mut self, window: &Window, cx: &Context<Self>) {
        let geometry = WindowGeometry {
            maximized: window.is_maximized(),
            ..WindowGeometry::from(window.bounds())
        };
        let display = window.display(cx).map(|display| display.id());
        let fallback = WindowGeometry::from(default_window_bounds(display, cx));
        self.pending_geometry = Some(PendingGeometry { geometry, fallback });
        self.save_bounds_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_BOUNDS_DEBOUNCE).await;
            if this
                .update(cx, |this, _| this.save_pending_geometry())
                .is_err()
            {
                debug!("Window closed before its bounds were saved");
            }
        }));
    }

    fn save_pending_geometry(&mut self) {
        let Some(PendingGeometry { geometry, fallback }) = self.pending_geometry.take() else {
            return;
        };
        self.session_state.window = Some(geometry.remembered(self.session_state.window, fallback));
        self.session_state.save();
    }

    /// The recently opened files, newest first, marked with whether each
    /// still exists.
    #[must_use]
    pub fn recent_files(&self) -> Vec<RecentFile> {
        self.session_state.recent_entries()
    }

    /// Tells the user that the settings file couldn't be read, at the bottom
    /// right above the status bar.
    fn notify_config_problem(window: &Window, cx: &mut Context<Self>) {
        let Some(problem) = AppState::load_problem(cx) else {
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
                                                .label(translate!("config-load-error-reveal"))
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

    pub fn clear_recent_files(&mut self) {
        self.session_state.clear_recent_files();
        self.session_state.save();
    }

    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(existing) = self
            .open_sessions
            .iter()
            .find(|s| is_same_file(s.read(cx).path(), &path))
        {
            info!(path = %path.display(), "Activating existing tab for file");
            let panel_id = PanelId::from(existing.entity_id());
            self.dock_area.update(cx, |area, cx| {
                area.select_panel(panel_id, window, cx);
            });
            return;
        }

        let logged_path = path.display().to_string();
        info!(path = %logged_path, "Opening new file session tab");
        self.session_state.add_recent(&path);
        self.session_state.save();
        let session = cx.new(|cx| FileSessionPanel::new(path, cx));
        self.open_sessions.push(session.clone());

        debug!(path = %logged_path, total_open_tabs = self.open_sessions.len(), "Adding session panel to dock area");
        let view = panel_handle(session);
        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(view, DockPlacement::Center, None, window, cx);
        });
        self.refresh_active_panel(window, cx);
        cx.notify();
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Cmd+W closes a dialog (About) first, like a window on top.
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        self.refresh_active_panel(window, cx);
        let target = self.active_session().cloned();

        let Some(session) = target else {
            warn!("CloseActiveTab triggered but no open file sessions exist");
            return;
        };

        info!(path = %session.read(cx).path().display(), "Closing tab session");
        self.dock_area.update(cx, |area, cx| {
            area.remove_panel(session.clone(), window, cx);
        });
        self.open_sessions
            .retain(|s| s.entity_id() != session.entity_id());
        debug!(
            remaining_tabs = self.open_sessions.len(),
            "Tab session closed"
        );
        self.refresh_active_panel(window, cx);
        cx.notify();
    }

    /// Re-reads which tab is displayed from the dock's layout, and updates the
    /// window title when it changes.
    fn refresh_active_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self
            .dock_area
            .read(cx)
            .layout(DockPlacement::Center)
            .map_or_else(Vec::new, tab_groups);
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
    }

    fn switch_tab(&mut self, target: TabTarget, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self
            .dock_area
            .read(cx)
            .layout(DockPlacement::Center)
            .map_or_else(Vec::new, tab_groups);
        let group = groups
            .iter()
            .find(|(panels, _)| {
                self.active_panel
                    .is_some_and(|active| panels.contains(&active))
            })
            .or_else(|| groups.first());
        let Some((panels, active_ix)) = group else {
            return;
        };
        let Some(ix) = target_tab(target, *active_ix, panels.len()) else {
            return;
        };
        let panel = panels[ix];
        self.dock_area
            .update(cx, |area, cx| area.select_panel(panel, window, cx));
        self.refresh_active_panel(window, cx);
        cx.notify();
    }

    fn active_session(&self) -> Option<&Entity<FileSessionPanel>> {
        let active = self.active_panel?;
        self.open_sessions
            .iter()
            .find(|session| PanelId::from(session.entity_id()) == active)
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

    /// The open tabs, or the empty state when no file is open.
    fn render_content(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if !self.open_sessions.is_empty() {
            return self.dock_area.clone().into_any_element();
        }
        let theme = cx.theme();
        v_flex()
            .size_full()
            .child(window_drag_region(
                div()
                    .id("empty-title-bar")
                    .w_full()
                    .h(TAB_BAR_HEIGHT)
                    .flex_shrink_0()
                    .bg(theme.title_bar)
                    .border_b_1()
                    .border_color(theme.title_bar_border),
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(EmptyStateView::render(&self.recent_files(), window, cx)),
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
                for path in &paths {
                    if path.is_file() {
                        this.open_file(path.clone(), window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|_this, _: &OpenFile, window, cx| {
                open_file_dialog(cx.weak_entity(), window.window_handle(), cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.close_active_tab(window, cx);
            }))
            .on_action(|_: &About, window, cx| crate::app::about_dialog::open(window, cx))
            .on_action(cx.listener(|this, action: &OpenRecentFile, window, cx| {
                this.open_file(action.path.clone(), window, cx);
            }))
            .on_action(cx.listener(|this, action: &RemoveRecentFile, _, cx| {
                this.session_state.remove_recent(&action.path);
                this.session_state.save();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ClearRecentFiles, _, cx| {
                this.clear_recent_files();
                cx.notify();
            }));
        Self::on_tab_actions(root, cx)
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

/// Whether `a` and `b` name the same file, even through a symbolic link, a
/// `..` segment or different case on a case-insensitive file system. Paths
/// that can't be resolved, such as a file that no longer exists, are compared
/// as written.
fn is_same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Asks for files to open, then opens them in natural order in `watch_tower`.
fn open_file_dialog(watch_tower: WeakEntity<WatchTower>, window_handle: AnyWindowHandle, cx: &App) {
    info!("Asking for files to open");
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
        info!(count = paths.len(), "Files chosen in the file dialog");
        if let Err(err) = cx.update_window(window_handle, |_, window, cx| {
            if let Err(err) = watch_tower.update(cx, |app, cx| {
                for path in paths {
                    app.open_file(path, window, cx);
                }
            }) {
                error!(?err, "Couldn't open the chosen files");
            }
        }) {
            error!(?err, "Couldn't reach the window to open the chosen files");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{TabTarget, choose_active_panel, displayed_panels, is_same_file, target_tab};
    use rstest::rstest;
    use std::path::Path;

    #[test]
    fn same_file_is_found_through_other_spellings_of_its_path() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let root = tmp.path().to_path_buf();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let file = root.join("app.log");
        std::fs::write(&file, "line").unwrap();
        std::fs::write(root.join("other.log"), "line").unwrap();
        assert!(is_same_file(&file, &root.join("sub/../app.log")));
        assert!(!is_same_file(&file, &root.join("other.log")));
        assert!(is_same_file(
            Path::new("/missing/a.log"),
            Path::new("/missing/a.log")
        ));
        assert!(!is_same_file(
            Path::new("/missing/a.log"),
            Path::new("/missing/b.log")
        ));
        #[cfg(unix)]
        {
            let link = root.join("latest.log");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(is_same_file(&file, &link));
        }
    }
    use gpui_kit::component::dock::PanelId;

    fn ids(raw: &[u64]) -> Vec<PanelId> {
        raw.iter().copied().map(PanelId::from_u64).collect()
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
        // Three files opened into one group; the last one opened is displayed.
        let groups = vec![(ids(&[1, 2, 3]), 2)];
        assert_eq!(
            choose_active_panel(&groups, None, None),
            Some(PanelId::from_u64(3))
        );
        // The user clicks the second tab.
        let groups = vec![(ids(&[1, 2, 3]), 1)];
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(3))),
            Some(PanelId::from_u64(2))
        );
    }

    #[test]
    fn a_focused_group_wins_over_the_previous_active_tab() {
        let groups = vec![(ids(&[1, 2]), 0), (ids(&[3, 4]), 1)];
        assert_eq!(displayed_panels(&groups), ids(&[1, 4]));
        assert_eq!(
            choose_active_panel(
                &groups,
                Some(PanelId::from_u64(4)),
                Some(PanelId::from_u64(1))
            ),
            Some(PanelId::from_u64(4))
        );
        // Without focus in a session, the previous active tab stays active.
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(4))),
            Some(PanelId::from_u64(4))
        );
        // A focused tab that isn't displayed doesn't count.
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
        // A closed tab is no longer active.
        let groups = vec![(ids(&[1, 3]), 1)];
        assert_eq!(
            choose_active_panel(&groups, None, Some(PanelId::from_u64(2))),
            Some(PanelId::from_u64(3))
        );
    }
}
