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

use crate::app::application::WatchTower;
use crate::app::drop_target;
use crate::app::main_windows;
use crate::commands::actions::{CloseActiveTab, MoveTabToNewWindow, OpenInTextEditor};
use crate::controls::middle_ellipsis;
use crate::controls::{display_file_name, display_path};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::press_focus::focus_on_press;
use crate::session::file_session_panel::FileSessionPanel;
use crate::style::{TAB_BAR_HEIGHT, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TAB_STRIP_IS_TITLE_BAR, TRAFFIC_LIGHT_INSET};
use crate::window_frame::{CornerButtons, window_drag_region};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    AnyDrag, BasePanelView, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DragPanel, DropIndicator, NodeId,
    PanelId, PanelState, TabGroupContext, TabGroupRenderer,
};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex, window_corner_radii};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, AnyWindowHandle, App, Axis, Bounds, Div, Entity, Hsla, Pixels, Point, ScrollHandle,
    SharedString, Stateful, WeakEntity, Window, canvas, div, linear_color_stop, linear_gradient, px,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tracing::trace;
use watch_tower_localization::isolate;
use watch_tower_localization::translate;
use watch_tower_text::escape_controls;

const CLOSE_BUTTON_SIZE: Pixels = px(24.0);
const TAB_LABEL_CHARS: usize = 22;
const TAB_FADE_WIDTH: Pixels = px(16.0);
const TOP_EDGE_TOLERANCE: Pixels = px(1.0);
const SCROLL_TOLERANCE: Pixels = px(0.5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabLabel {
    pub name: String,
    /// The folder it is in, shown only when another tab has the same name.
    pub parent: Option<String>,
}

#[must_use]
pub fn tab_labels(paths: &[PathBuf]) -> Vec<TabLabel> {
    let names: Vec<String> = paths.iter().map(|p| display_file_name(p)).collect();
    paths
        .iter()
        .zip(&names)
        .map(|(path, own)| {
            let shared = names.iter().filter(|other| *other == own).count() > 1;
            let parent = shared
                .then(|| path.parent().and_then(Path::file_name))
                .flatten()
                .map(|p| escape_controls(&p.to_string_lossy()).into_owned());

            TabLabel {
                name: own.clone(),
                parent,
            }
        })
        .collect()
}

pub struct WatchTowerSkin {
    skin: Rc<DockSkin>,
    tabs: Rc<SessionTabs>,
}

impl std::fmt::Debug for WatchTowerSkin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchTowerSkin").finish_non_exhaustive()
    }
}

impl WatchTowerSkin {
    #[must_use]
    pub fn new(skin: Rc<DockSkin>, owner: WeakEntity<WatchTower>, strips: &TabStrips) -> Self {
        let inner = skin.tab_group_renderer();
        Self {
            skin,
            tabs: Rc::new(SessionTabs {
                inner,
                owner,
                strips: strips.clone(),
            }),
        }
    }
}

impl DockAreaRenderer for WatchTowerSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.skin.frame(window, cx)
    }

    fn split_frame(&self, node: NodeId, axis: Axis, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.skin.split_frame(node, axis, window, cx)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.skin.center_frame(window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &gpui_kit::base::ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.skin.render_split_handle(handle, window, cx)
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.skin.closed_dock_extent(placement)
    }

    fn render_dock(&self, dock: &DockContext, content: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
        self.skin.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.skin.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        let tabs: Rc<SessionTabs> = Rc::clone(&self.tabs);
        tabs
    }
}

#[derive(Debug, Default)]
struct GroupState {
    bounds: Cell<Option<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    shown_ix: Cell<Option<usize>>,
}

impl GroupState {
    fn tab_bounds(&self, ix: usize) -> Option<Bounds<Pixels>> {
        let bounds = self.scroll.bounds_for_item(ix)?;
        Some(Bounds::new(
            bounds.origin + self.scroll.offset(),
            bounds.size,
        ))
    }

    fn slot_at(&self, x: Pixels) -> Option<usize> {
        if x >= self.scroll.bounds().right() {
            return None;
        }

        (0..self.scroll.children_count()).find(|&ix| {
            self.tab_bounds(ix)
                .is_some_and(|tab| !is_right_half(tab, x))
        })
    }
}

fn is_right_half(tab: Bounds<Pixels>, x: Pixels) -> bool {
    x >= tab.center().x
}

/// The slot to give the dock for a drop at `slot`. It takes a tab that is
/// already in the group, at `own_ix`, out before it counts.
const fn slot_without_dragged(slot: usize, own_ix: Option<usize>) -> usize {
    match own_ix {
        Some(own_ix) if own_ix < slot => slot - 1,
        _ => slot,
    }
}

#[derive(Debug, Clone, Default)]
pub struct TabStrips(Rc<RefCell<HashMap<NodeId, Rc<GroupState>>>>);

impl TabStrips {
    fn state(&self, node: NodeId) -> Rc<GroupState> {
        Rc::clone(self.0.borrow_mut().entry(node).or_default())
    }

    #[must_use]
    pub fn slot_at(&self, node: NodeId, position: Point<Pixels>) -> Option<usize> {
        let state = self.state(node);
        state
            .bounds
            .get()
            .filter(|strip| strip.contains(&position))?;

        state.slot_at(position.x)
    }
}

struct SessionTabs {
    inner: Rc<dyn TabGroupRenderer>,
    owner: WeakEntity<WatchTower>,
    strips: TabStrips,
}

struct TabView {
    ix: usize,
    label: String,
    parent: Option<String>,
    path: SharedString,
    active: bool,
    unseen: bool,
    panel: Option<PanelId>,
    closes: Closes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closes {
    ByGroup,
    /// The dock keeps a group's last tab, but the app can close it and show
    /// the empty state, so the last file's tab closes through the app.
    ByApp,
    Never,
}

impl TabView {
    fn spoken_label(&self) -> SharedString {
        if self.unseen {
            translate!("tab-new-lines-label", { "path" => isolate(&self.path) }).into()
        } else {
            self.path.clone()
        }
    }

    fn full_label(&self) -> String {
        self.parent.as_ref().map_or_else(
            || self.label.clone(),
            |parent| format!("{} — {parent}", self.label),
        )
    }
}

impl Closes {
    fn of(group: &TabGroupContext, ix: usize, cx: &App) -> Self {
        let Some(panel) = group.panels().get(ix) else {
            return Self::Never;
        };

        if group.is_panel_closable(panel.panel_id(cx), cx) {
            Self::ByGroup
        } else if !group.is_locked() && group.panels().len() == 1 && panel.closable(cx) {
            Self::ByApp
        } else {
            Self::Never
        }
    }
}

fn new_lines_mark(color: Hsla) -> Div {
    div().size(px(6.0)).flex_shrink_0().rounded_full().bg(color)
}

fn parent_folder(parent: &str, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_xs()
        .text_color(color)
        .child(format!("— {}", middle_ellipsis(parent, 16)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TabEntry {
    ix: usize,
    label: String,
    path: String,
    active: bool,
}

fn filter_tabs<'a>(entries: &'a [TabEntry], query: &str) -> Vec<&'a TabEntry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    entries
        .iter()
        .filter(|entry| {
            let haystack = format!("{} {}", entry.label, entry.path).to_lowercase();
            words.iter().all(|word| haystack.contains(word.as_str()))
        })
        .collect()
}

struct TabFinder {
    query: Entity<InputState>,
    open: bool,
    entries: Vec<TabEntry>,
    current: usize,
    group: Option<TabGroupContext>,
    scroll: ScrollHandle,
    _subscription: gpui_kit::Subscription,
}

impl TabFinder {
    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(group) = &self.group {
            group.select_tab(ix, window, cx);
        }

        self.open = false;
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        let last = filter_tabs(&self.entries, &query).len().saturating_sub(1);
        self.current = if down {
            (self.current + 1).min(last)
        } else {
            self.current.saturating_sub(1)
        };

        self.scroll.scroll_to_item(self.current);
        cx.notify();
    }

    fn open_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        if let Some(ix) = filter_tabs(&self.entries, &query)
            .get(self.current)
            .map(|entry| entry.ix)
        {
            self.select(ix, window, cx);
        }
    }
}

impl Render for TabFinder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let query = self.query.read(cx).value().to_string();
        let matches = filter_tabs(&self.entries, &query);
        let count = matches.len();
        let rows: Vec<AnyElement> = matches
            .into_iter()
            .enumerate()
            .map(|(place, entry)| {
                let ix = entry.ix;
                let current = place == self.current;
                h_flex()
                    .id(("tab-finder-row", ix))
                    .role(gpui_kit::Role::ListBoxOption)
                    .aria_label(entry.label.clone())
                    .aria_selected(current)
                    .aria_position_in_set(place + 1)
                    .when(current, |row| {
                        row.bg(theme.list_active).aria_active_descendant()
                    })
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .rounded_sm()
                    .text_sm()
                    .cursor_pointer()
                    .hover(|row| row.bg(theme.list_hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(entry.active, |label| {
                                label.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            })
                            .child(entry.label.clone()),
                    )
                    .when(entry.active, |row| {
                        row.child(gpui_kit::component::Icon::new(IconName::Check).xsmall())
                    })
                    .on_click(cx.listener(move |finder, _, window, cx| finder.select(ix, window, cx)))
                    .test_support()
                    .into_any_element()
            })
            .collect();

        let empty = rows.is_empty();
        v_flex()
            .id("tab-finder")
            .role(gpui_kit::Role::ListBox)
            .aria_label(translate!("tab-list-label"))
            .aria_size_of_set(count)
            .w(px(320.0))
            .gap_1()
            .capture_action(cx.listener(|finder, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                finder.step(false, cx);
            }))
            .capture_action(cx.listener(|finder, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                finder.step(true, cx);
            }))
            .child(
                Input::new(&self.query)
                    .small()
                    .prefix(gpui_kit::component::Icon::new(IconName::Search).xsmall()),
            )
            .child(
                v_flex()
                    .id("tab-finder-list")
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .px_2()
                                .py_1()
                                .text_sm()
                                .text_color(ensure_contrast(
                                    theme.muted_foreground,
                                    theme.popover,
                                    MIN_TEXT_CONTRAST,
                                ))
                                .child(LiveRegion::new(
                                    "tab-finder-empty",
                                    translate!("tab-list-no-match"),
                                )),
                        )
                    }),
            )
    }
}

struct TabDragPreview {
    label: SharedString,
    source: AnyWindowHandle,
    owner: WeakEntity<WatchTower>,
}

impl Render for TabDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI has every window that repaints draw this, at the position it last
        // saw the pointer at.
        let target = self
            .owner
            .upgrade()
            .and_then(|app| app.read(cx).drag_target());

        if window.window_handle() != target.unwrap_or(self.source) {
            return gpui_kit::Empty.into_any_element();
        }

        let theme = cx.theme();
        div()
            .id("tab-drag-preview")
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.tab_active)
            .text_sm()
            .text_color(theme.foreground)
            .shadow_md()
            .child(self.label.clone())
            .test_support()
            .into_any_element()
    }
}

fn session_of(view: &AnyView) -> Option<Entity<FileSessionPanel>> {
    view.clone().downcast::<FileSessionPanel>().ok()
}

impl SessionTabs {
    fn state(&self, node: NodeId) -> Rc<GroupState> {
        self.strips.state(node)
    }

    fn tabs(group: &TabGroupContext, cx: &mut App) -> Vec<TabView> {
        let active_ix = group.active_ix();
        let sessions: Vec<Option<Entity<FileSessionPanel>>> = group
            .panels()
            .iter()
            .map(|panel| session_of(&panel.view()))
            .collect();

        let paths: Vec<PathBuf> = sessions
            .iter()
            .map(|s| {
                s.as_ref()
                    .map_or_else(PathBuf::new, |s| s.read(cx).path().to_path_buf())
            })
            .collect();

        let labels = tab_labels(&paths);
        sessions
            .into_iter()
            .zip(labels)
            .enumerate()
            .map(|(ix, (session, tab_label))| {
                let active = ix == active_ix;
                let (unseen, path) = session.map_or_else(
                    || (false, SharedString::default()),
                    |session| {
                        let unseen = session.update(cx, |panel, cx| panel.track_unseen_lines(active, cx));
                        (unseen, display_path(session.read(cx).path()).into())
                    },
                );

                TabView {
                    ix,
                    label: tab_label.name,
                    parent: tab_label.parent,
                    path,
                    active,
                    unseen,
                    panel: group.panels().get(ix).map(|panel| panel.panel_id(cx)),
                    closes: Closes::of(group, ix, cx),
                }
            })
            .collect()
    }

    fn render_close_slot(tab: &TabView, hover_group: SharedString, group: &TabGroupContext) -> Div {
        let ix = tab.ix;
        let panel_id = tab.panel;
        let app_closes = tab.closes == Closes::ByApp;
        let closable = tab.closes != Closes::Never;
        let close_name = tab.full_label();
        div()
            .size(CLOSE_BUTTON_SIZE)
            .flex_shrink_0()
            .when(!tab.active, |slot| {
                slot.opacity(0.0)
                    .group_hover(hover_group, |style| style.opacity(1.0))
            })
            .when(closable, |slot| {
                slot.child(
                    Button::new(("close-tab", ix))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .size(CLOSE_BUTTON_SIZE)
                        // Hidden on most tabs. Close Tab is the keyboard's way.
                        .tab_stop(false)
                        .accessibility_label(translate!("tab-close-tooltip", { "name" => isolate(&close_name) }))
                        .tooltip(translate!("tab-close-tooltip", { "name" => isolate(&close_name) }))
                        .on_click({
                            let group = group.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                if app_closes {
                                    window.dispatch_action(Box::new(CloseActiveTab), cx);
                                } else if let Some(id) = panel_id {
                                    group.close(id, window, cx);
                                }
                            }
                        }),
                )
            })
    }

    fn context_menu(
        menu: PopupMenu,
        panel: PanelId,
        closable: bool,
        owner: &WeakEntity<WatchTower>,
        cx: &App,
    ) -> PopupMenu {
        let movable = owner
            .upgrade()
            .is_some_and(|app| app.read(cx).can_move_tab());

        let on_tab = |act: fn(&mut WatchTower, PanelId, &mut Window, &mut Context<WatchTower>)| {
            let owner = owner.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                if owner
                    .update(cx, |app, cx| act(app, panel, window, cx))
                    .is_err()
                {
                    trace!("The window closed before its tab's menu item was chosen");
                }
            }
        };

        menu.item(
            PopupMenuItem::new(translate!("menu-move-tab-to-new-window"))
                .action(Box::new(MoveTabToNewWindow))
                .disabled(!movable)
                .on_click(on_tab(|app, panel, window, cx| {
                    app.move_tab_to_new_window(panel, window, cx);
                })),
        )
        .item(
            PopupMenuItem::new(translate!("menu-open-in-text-editor"))
                .action(Box::new(OpenInTextEditor))
                .on_click(on_tab(|app, panel, window, cx| {
                    app.open_in_text_editor(panel, window, cx);
                })),
        )
        .separator()
        .item(
            PopupMenuItem::new(translate!("menu-close-tab"))
                .action(Box::new(CloseActiveTab))
                .disabled(!closable)
                .on_click(on_tab(WatchTower::close_tab)),
        )
    }

    fn accept_drops(
        tab: Stateful<Div>,
        ix: usize,
        state: Rc<GroupState>,
        group: &TabGroupContext,
        cx: &App,
    ) -> Stateful<Div> {
        let drop_border = cx.theme().drag_border;
        let goes_after = move |window: &Window| {
            state
                .tab_bounds(ix)
                .is_some_and(|tab| is_right_half(tab, window.mouse_position().x))
        };

        let line_after = goes_after.clone();
        let alone_in = only_tab_of(group);
        tab.drag_over::<DragPanel>(move |style, drag, window, _| {
            if alone_in == Some(drag.source()) {
                return style;
            }

            let style = if line_after(window) {
                style.border_r_2()
            } else {
                style.border_l_2()
            };

            style.border_color(drop_border)
        })
        .on_drop({
            let group = group.clone();
            move |drag: &DragPanel, window, cx| {
                let slot = if goes_after(window) { ix + 1 } else { ix };
                let own_ix = group
                    .panels()
                    .iter()
                    .position(|panel| panel.panel_id(cx) == drag.panel());

                let slot = slot_without_dragged(slot, own_ix);
                group.drop_panel(drag.clone(), Some(slot), true, window, cx);
            }
        })
        .on_drop({
            let group = group.clone();
            move |item: &AnyDrag, window, cx| group.drop_item(item.clone(), None, window, cx)
        })
    }

    fn render_tab(&self, tab: TabView, group: &TabGroupContext, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let bar = theme.title_bar;
        let muted = ensure_contrast(theme.muted_foreground, bar, MIN_TEXT_CONTRAST);
        let text = if tab.active {
            ensure_contrast(theme.foreground, theme.tab_active, MIN_TEXT_CONTRAST)
        } else {
            muted
        };

        let hover_group: SharedString = format!("session-tab-{}", tab.ix).into();
        let ix = tab.ix;
        let draggable = group.is_draggable() || (!group.is_locked() && drop_target::can_join(cx));
        let drag = draggable.then(|| group.drag_panel(ix, cx)).flatten();
        let full_path = tab.path.clone();
        let label: SharedString = middle_ellipsis(&tab.label, TAB_LABEL_CHARS).into();
        let close_slot = Self::render_close_slot(&tab, hover_group.clone(), group);
        let active_bar = theme.primary;
        let menu = tab.panel.map(|panel| (panel, self.owner.clone()));
        let closable = tab.closes != Closes::Never;

        let tab_el = div()
            .id(("session-tab", ix))
            .role(gpui_kit::Role::Tab)
            .aria_label(tab.spoken_label())
            .aria_position_in_set(ix + 1)
            .aria_selected(tab.active)
            .group(hover_group)
            .relative()
            .h_full()
            .min_w(TAB_MIN_WIDTH)
            .max_w(TAB_MAX_WIDTH)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1p5()
            .pl_3()
            .pr_1()
            .border_r_1()
            .border_color(theme.border.opacity(0.6))
            .text_sm()
            .text_color(text)
            .when(tab.active, |tab_el| tab_el.bg(theme.tab_active))
            .when(!tab.active, |tab_el| {
                tab_el.hover(|style| style.bg(theme.tab_active.opacity(0.5)))
            })
            .when(tab.unseen, |tab_el| {
                tab_el.child(new_lines_mark(theme.primary))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
            .children(tab.parent.map(|parent| parent_folder(&parent, muted)))
            .child(close_slot)
            .when(tab.active, |tab_el| {
                tab_el.child(active_underline(active_bar))
            })
            .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx))
            .on_click({
                let group = group.clone();
                move |_, window, cx| group.select_tab(ix, window, cx)
            })
            .when_some(drag, |tab_el, drag| {
                let preview = tab.label.clone();
                let owner = self.owner.clone();
                tab_el.on_drag(drag, move |drag, offset, window, cx| {
                    cx.stop_propagation();
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(gpui_kit::size(px(120.0), px(28.0)));
                    let label: SharedString = preview.clone().into();
                    let source = window.window_handle();
                    let owner = owner.clone();
                    cx.new(|_| TabDragPreview {
                        label,
                        source,
                        owner,
                    })
                })
            })
            .when(group.is_droppable(), |tab_el| {
                Self::accept_drops(tab_el, ix, self.state(group.node()), group, cx)
            })
            .test_support();

        match menu {
            Some((panel, owner)) => tab_el
                .context_menu(move |menu, _, cx| Self::context_menu(menu, panel, closable, &owner, cx))
                .into_any_element(),
            None => tab_el.into_any_element(),
        }
    }

    fn render_tab_menu(group: &TabGroupContext, tabs: &[TabView], window: &mut Window, cx: &mut App) -> AnyElement {
        let entries: Vec<TabEntry> = tabs
            .iter()
            .map(|tab| TabEntry {
                ix: tab.ix,
                label: tab.full_label(),
                path: tab.path.to_string(),
                active: tab.active,
            })
            .collect();

        let finder = window.use_keyed_state(
            SharedString::from(format!("tab-finder-{:?}", group.node())),
            cx,
            |window, cx| {
                let query = cx.new(|cx| InputState::new(window, cx).placeholder(translate!("tab-list-filter")));
                let subscription = cx.subscribe_in(
                    &query,
                    window,
                    |finder: &mut TabFinder, _, event: &InputEvent, window, cx| match event {
                        InputEvent::Change => {
                            finder.current = 0;
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => finder.open_current(window, cx),
                        _ => {}
                    },
                );

                TabFinder {
                    query,
                    open: false,
                    entries: Vec::new(),
                    current: 0,
                    group: None,
                    scroll: ScrollHandle::new(),
                    _subscription: subscription,
                }
            },
        );

        finder.update(cx, |finder, _| {
            finder.entries = entries;
            finder.group = Some(group.clone());
        });

        let open = finder.read(cx).open;
        let on_change = finder.clone();
        let content = finder.clone();
        let menu = Popover::new("tab-list")
            .anchor(gpui_kit::Anchor::TopRight)
            .open(open)
            .on_open_change(move |open: &bool, window, cx| {
                let open = *open;
                on_change.update(cx, |finder, cx| {
                    finder.open = open;
                    finder.current = finder
                        .entries
                        .iter()
                        .position(|entry| entry.active)
                        .unwrap_or_default();

                    if open {
                        finder
                            .query
                            .update(cx, |query, cx| query.set_value("", window, cx));

                        finder.query.update(cx, |query, cx| query.focus(window, cx));
                    }

                    cx.notify();
                });
            })
            .trigger(
                Button::new("tab-list")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronDown)
                    .accessibility_label(translate!("tab-list-tooltip"))
                    .tooltip(translate!("tab-list-tooltip")),
            )
            .content(move |_, _, _| content.clone());

        // In a split, the focus may be in another group. Choosing the file
        // this group already shows must not hand it back there.
        match group.panels().get(group.active_ix()) {
            Some(panel) => focus_on_press(panel.focus_handle(cx))
                .child(menu)
                .into_any_element(),
            None => menu.into_any_element(),
        }
    }
}

fn only_tab_of(group: &TabGroupContext) -> Option<NodeId> {
    (group.panels().len() == 1).then(|| group.node())
}

fn empty_space(group: &TabGroupContext, tab_count: usize, cx: &App) -> Stateful<Div> {
    let empty = window_drag_region(
        div()
            .id("tab-bar-empty-space")
            .h_full()
            .flex_1()
            .min_w(px(32.0)),
    );

    if !group.is_droppable() {
        return empty;
    }

    let group = group.clone();
    let node = group.node();
    let target = cx.theme().drop_target;
    let alone_in = only_tab_of(&group);
    empty
        .drag_over::<DragPanel>(move |style, drag, _, _| {
            if alone_in == Some(drag.source()) {
                style
            } else {
                style.bg(target)
            }
        })
        .on_drop(move |drag: &DragPanel, window, cx| {
            // Always a slot, as the dock may split without one.
            let own_ix = (drag.source() == node).then_some(0);
            let slot = slot_without_dragged(tab_count, own_ix);
            group.drop_panel(drag.clone(), Some(slot), false, window, cx);
        })
}

fn fade(color: Hsla, at_start: bool) -> Div {
    let (angle, from, to) = if at_start {
        (90.0, color, color.opacity(0.0))
    } else {
        (270.0, color, color.opacity(0.0))
    };

    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(TAB_FADE_WIDTH)
        .when(at_start, Styled::left_0)
        .when(!at_start, Styled::right_0)
        .bg(linear_gradient(
            angle,
            linear_color_stop(from, 0.0),
            linear_color_stop(to, 1.0),
        ))
}

impl TabGroupRenderer for SessionTabs {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.frame(group, window, cx)
    }

    fn content_frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        // The dock would split the window for a tab dropped near an edge. Only
        // this window's own tabs are dropped here, and they stay where they are:
        // one from another window joins this one without the dock.
        self.inner
            .content_frame(group, window, cx)
            .can_drop(|_, window, _| {
                window.refresh();
                false
            })
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(&self, _: DropIndicator, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        main_windows::is_drop_target(window.window_handle(), cx).then(|| {
            div()
                .id("drop-highlight")
                .absolute()
                .inset_0()
                .bg(cx.theme().drop_target)
                .test_support()
                .into_any_element()
        })
    }

    fn render_empty(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.inner.render_empty(group, window, cx)
    }

    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        let state = self.state(group.node());
        let tabs = Self::tabs(group, cx);
        let theme = cx.theme().clone();
        let bar = theme.title_bar;

        let bounds = state.bounds.get();
        // Leave room for the macOS window buttons when this group's bar is at
        // the window's top-left corner (or hasn't been laid out yet).
        let inset = TAB_STRIP_IS_TITLE_BAR
            && bounds.is_none_or(|b| b.origin.x < TRAFFIC_LIGHT_INSET && b.origin.y < TOP_EDGE_TOLERANCE);

        // Where the application draws the title bar, the bars in the window's
        // top corners carry the window buttons and round with the window.
        let CornerButtons {
            corners,
            left,
            right,
        } = CornerButtons::of(bounds, window, cx);

        let radii = window_corner_radii(window, cx);
        let active_ix = group.active_ix();
        if state.shown_ix.replace(Some(active_ix)) != Some(active_ix) {
            state.scroll.scroll_to_item(active_ix);
        }

        let offset = state.scroll.offset().x;
        let max = state.scroll.max_offset().x;
        let scrolled_start = offset < -SCROLL_TOLERANCE;
        let scrolled_end = max > SCROLL_TOLERANCE && -offset < max - SCROLL_TOLERANCE;
        let tab_count = tabs.len();
        let menu = (tab_count > 1).then(|| Self::render_tab_menu(group, &tabs, window, cx));
        let tab_elements: Vec<AnyElement> = tabs
            .into_iter()
            .map(|tab| self.render_tab(tab, group, cx))
            .collect();

        let bounds_state = Rc::clone(&state);

        h_flex()
            .id("session-tab-bar")
            .relative()
            .w_full()
            .h(TAB_BAR_HEIGHT)
            .flex_shrink_0()
            .bg(bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .when(corners.left, |bar_el| bar_el.rounded_tl(radii.top_left))
            .when(corners.right, |bar_el| bar_el.rounded_tr(radii.top_right))
            .child(
                canvas(
                    move |bounds, _, _| bounds_state.bounds.set(Some(bounds)),
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(inset, |bar_el| {
                bar_el.child(window_drag_region(
                    div()
                        .id("traffic-light-inset")
                        .h_full()
                        .w(TRAFFIC_LIGHT_INSET)
                        .flex_shrink_0(),
                ))
            })
            .children(left)
            .child(
                div()
                    .relative()
                    .h_full()
                    .min_w_0()
                    .flex_shrink(1.0)
                    .child(
                        h_flex()
                            .id("session-tabs")
                            .role(gpui_kit::Role::TabList)
                            .aria_label(translate!("tab-list-label"))
                            .aria_size_of_set(tab_elements.len())
                            .h_full()
                            .overflow_x_scroll()
                            .track_scroll(&state.scroll)
                            .children(tab_elements),
                    )
                    .when(scrolled_start, |strip| strip.child(fade(bar, true)))
                    .when(scrolled_end, |strip| strip.child(fade(bar, false))),
            )
            .child(empty_space(group, tab_count, cx))
            .children(menu.map(|menu| div().px_1().flex_shrink_0().child(menu)))
            .children(right)
            .into_any_element()
    }
}

fn active_underline(color: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(2.0))
        .bg(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::{fixture, rstest};

    fn entry(ix: usize, label: &str, path: &str) -> TabEntry {
        TabEntry {
            ix,
            label: label.to_string(),
            path: path.to_string(),
            active: false,
        }
    }

    #[fixture]
    fn entries() -> Vec<TabEntry> {
        vec![
            entry(0, "app-server.log", "/var/log/api/app-server.log"),
            entry(
                1,
                "app-server.log — worker",
                "/var/log/worker/app-server.log",
            ),
            entry(2, "db.log", "/var/log/db/db.log"),
        ]
    }

    #[rstest]
    #[case("", &[0, 1, 2])]
    #[case("APP", &[0, 1])]
    #[case("app worker", &[1])]
    #[case("/db/", &[2])]
    #[case("nothing", &[])]
    fn the_tab_list_filters_by_name_and_folder(
        entries: Vec<TabEntry>,
        #[case] query: &str,
        #[case] expected: &[usize],
    ) {
        let ixs: Vec<usize> = filter_tabs(&entries, query).iter().map(|e| e.ix).collect();
        assert_eq!(ixs, expected);
    }

    #[test]
    fn same_file_names_show_their_folder() {
        let labels = tab_labels(&[
            PathBuf::from("/logs/app-server.log"),
            PathBuf::from("/logs/other/app-server.log"),
            PathBuf::from("/logs/live.log"),
        ]);

        let label = |name: &str, parent: Option<&str>| TabLabel {
            name: name.to_string(),
            parent: parent.map(str::to_string),
        };

        assert_eq!(labels[0], label("app-server.log", Some("logs")));
        assert_eq!(labels[1], label("app-server.log", Some("other")));
        assert_eq!(labels[2], label("live.log", None));
    }
}
