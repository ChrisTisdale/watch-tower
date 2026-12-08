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

//! The tab strip, drawn in the window's title bar.
//!
//! The dock's own skin keeps everything but the tab bar: this renderer wraps
//! it and draws the tabs itself, with the macOS window buttons' inset, a
//! drag region that moves the window, a mark on background tabs that got
//! new lines, an overflow menu, and fades at a scrolled strip's ends.

use crate::commands::actions::CloseActiveTab;
use crate::controls::middle_ellipsis;
use crate::controls::{display_file_name, display_path};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::session::file_session_panel::FileSessionPanel;
use crate::style::{TAB_BAR_HEIGHT, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TRAFFIC_LIGHT_INSET};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    AnyDrag, BasePanelView, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DragPanel, DropIndicator, NodeId,
    PanelState, TabGroupContext, TabGroupRenderer,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, IconName, InteractiveElementExt as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Axis, Bounds, Context, Div, Entity, Hsla, IntoElement, MouseButton, MouseMoveEvent,
    Pixels, Render, ScrollHandle, SharedString, Stateful, Window, canvas, div, linear_color_stop, linear_gradient, px,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use watch_tower_localization::isolate;
use watch_tower_localization::translate;
use watch_tower_text::escape_controls;

/// The longest tab label, in characters, before its middle is elided.
const TAB_LABEL_CHARS: usize = 22;
/// Width of the fades at the ends of a scrolled tab strip.
const TAB_FADE_WIDTH: Pixels = px(16.0);
/// How close to the window's top edge a tab bar must be to count as the one
/// in the title bar, allowing for rounding in layout.
const TOP_EDGE_TOLERANCE: Pixels = px(1.0);
/// Scroll offsets within this of an end count as at that end, so rounding
/// doesn't show a fade over a strip that isn't really scrolled.
const SCROLL_TOLERANCE: Pixels = px(0.5);

/// The label of each tab: the file name, plus its parent folder when another
/// tab has the same file name.
#[must_use]
pub fn tab_labels(paths: &[PathBuf]) -> Vec<(String, Option<String>)> {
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
            (own.clone(), parent)
        })
        .collect()
}

thread_local! {
    /// Whether the left button went down on a drag region and the window
    /// hasn't started moving yet. It lives outside the element because a
    /// press re-renders the window, and the rebuilt element must still see it.
    static DRAG_PRESSED: Cell<bool> = const { Cell::new(false) };
}

/// Makes an element move the window when dragged and zoom it when
/// double-clicked, as the title bar it stands in for would.
#[must_use]
pub fn window_drag_region(element: Stateful<Div>) -> Stateful<Div> {
    element
        .on_double_click(|_, window, _| window.titlebar_double_click())
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            DRAG_PRESSED.set(!window.default_prevented());
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| DRAG_PRESSED.set(false))
        .on_mouse_move(|event: &MouseMoveEvent, window, _| {
            if event.pressed_button != Some(MouseButton::Left) {
                DRAG_PRESSED.set(false);
            } else if DRAG_PRESSED.replace(false) {
                window.start_window_move();
            }
        })
}

/// The dock's skin with Watch Tower's tab strip.
pub struct WatchTowerSkin {
    skin: Rc<DockSkin>,
    tabs: Rc<SessionTabs>,
}

// The skin and tab renderer are gpui-kit types without `Debug`.
impl std::fmt::Debug for WatchTowerSkin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchTowerSkin").finish_non_exhaustive()
    }
}

impl WatchTowerSkin {
    #[must_use]
    pub fn new(skin: Rc<DockSkin>) -> Self {
        let inner = skin.tab_group_renderer();
        Self {
            skin,
            tabs: Rc::new(SessionTabs {
                inner,
                groups: Rc::default(),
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

/// What the tab strip remembers about one tab group between frames.
#[derive(Default)]
struct GroupState {
    bounds: Cell<Option<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    shown_ix: Cell<Option<usize>>,
}

struct SessionTabs {
    inner: Rc<dyn TabGroupRenderer>,
    groups: Rc<RefCell<HashMap<NodeId, Rc<GroupState>>>>,
}

/// One tab, as drawn.
struct TabView {
    ix: usize,
    label: String,
    parent: Option<String>,
    path: SharedString,
    active: bool,
    /// Lines arrived since the tab was last shown.
    unseen: bool,
}

/// The dot before the title of a background tab that got new lines.
fn new_lines_mark(color: Hsla) -> Div {
    div().size(px(6.0)).flex_shrink_0().rounded_full().bg(color)
}

/// One tab in the overflow list.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TabEntry {
    ix: usize,
    label: String,
    path: String,
    active: bool,
}

/// Tabs whose name or path contains every word of `query`, ignoring case,
/// in strip order.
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

/// The filterable list of tabs shown by the strip's overflow button.
struct TabFinder {
    query: Entity<InputState>,
    open: bool,
    entries: Vec<TabEntry>,
    group: Option<TabGroupContext>,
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

    /// Enter in the filter opens the first tab that matches.
    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        if let Some(ix) = filter_tabs(&self.entries, &query)
            .first()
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
        let rows: Vec<AnyElement> = filter_tabs(&self.entries, &query)
            .into_iter()
            .map(|entry| {
                let ix = entry.ix;
                h_flex()
                    .id(("tab-finder-row", ix))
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
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        v_flex()
            .w(px(320.0))
            .gap_1()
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
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .px_2()
                                .py_1()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(translate!("tab-list-no-match")),
                        )
                    }),
            )
    }
}

struct TabDragPreview {
    label: SharedString,
}

impl Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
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
    }
}

fn session_of(view: &AnyView) -> Option<Entity<FileSessionPanel>> {
    view.clone().downcast::<FileSessionPanel>().ok()
}

impl SessionTabs {
    fn state(&self, node: NodeId) -> Rc<GroupState> {
        Rc::clone(self.groups.borrow_mut().entry(node).or_default())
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
            .map(|(ix, (session, (label, parent)))| {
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
                    label,
                    parent,
                    path,
                    active,
                    unseen,
                }
            })
            .collect()
    }

    /// The close button's slot. Its room is kept on every tab, so titles
    /// don't shift when it appears on hover.
    fn render_close_slot(tab: &TabView, hover_group: SharedString, group: &TabGroupContext, cx: &App) -> Div {
        let ix = tab.ix;
        let panel = group.panels().get(ix);
        let panel_id = panel.map(|panel| panel.panel_id(cx));
        let group_closes = panel_id.is_some_and(|id| group.is_panel_closable(id, cx));
        // The dock keeps a group's last tab, but the app can close it and show
        // the empty state, so the last file's tab closes through the app.
        let app_closes = !group_closes
            && !group.is_locked()
            && group.panels().len() == 1
            && panel.is_some_and(|panel| panel.closable(cx));
        let closable = group_closes || app_closes;
        let close_name = tab.label.clone();
        div()
            .size(px(16.0))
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
                        .size(px(16.0))
                        .accessibility_label(translate!("tab-close-tooltip", { "name" => isolate(&close_name) }))
                        .tooltip(translate!("tab-close-tooltip", { "name" => isolate(&close_name) }))
                        .on_click({
                            let group = group.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                if app_closes {
                                    // The group's only tab is the active one.
                                    window.dispatch_action(Box::new(CloseActiveTab), cx);
                                } else if let Some(id) = panel_id {
                                    group.close(id, window, cx);
                                }
                            }
                        }),
                )
            })
    }

    fn render_tab(tab: TabView, group: &TabGroupContext, cx: &App) -> AnyElement {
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
        let drag = group
            .is_draggable()
            .then(|| group.drag_panel(ix, cx))
            .flatten();
        let droppable = group.is_droppable();
        let full_path = tab.path.clone();
        let label: SharedString = middle_ellipsis(&tab.label, TAB_LABEL_CHARS).into();
        let close_slot = Self::render_close_slot(&tab, hover_group.clone(), group, cx);
        let active_bar = theme.primary;

        div()
            .id(("session-tab", ix))
            .role(gpui_kit::Role::Tab)
            .aria_label(tab.path.clone())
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
            .children(tab.parent.map(|parent| {
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("— {}", middle_ellipsis(&parent, 16)))
            }))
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
                tab_el.on_drag(drag, move |drag, offset, _, cx| {
                    cx.stop_propagation();
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(gpui_kit::size(px(120.0), px(28.0)));
                    let label: SharedString = preview.clone().into();
                    cx.new(|_| TabDragPreview { label })
                })
            })
            .when(droppable, |tab_el| {
                let drop_border = theme.drag_border;
                tab_el
                    .drag_over::<DragPanel>(move |style, _, _, _| style.border_l_2().border_color(drop_border))
                    .on_drop({
                        let group = group.clone();
                        move |drag: &DragPanel, window, cx| {
                            group.drop_panel(drag.clone(), Some(ix), true, window, cx);
                        }
                    })
                    .on_drop({
                        let group = group.clone();
                        move |item: &AnyDrag, window, cx| group.drop_item(item.clone(), None, window, cx)
                    })
            })
            .into_any_element()
    }

    /// The list of every tab in the group, for when the strip overflows: a
    /// popover with a filter field over the tab names and folders.
    fn render_tab_menu(group: &TabGroupContext, tabs: &[TabView], window: &mut Window, cx: &mut App) -> AnyElement {
        let entries: Vec<TabEntry> = tabs
            .iter()
            .map(|tab| TabEntry {
                ix: tab.ix,
                label: tab.parent.as_ref().map_or_else(
                    || tab.label.clone(),
                    |parent| format!("{} — {parent}", tab.label),
                ),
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
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter { .. } => finder.open_first(window, cx),
                        _ => {}
                    },
                );
                TabFinder {
                    query,
                    open: false,
                    entries: Vec::new(),
                    group: None,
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
        Popover::new("tab-list")
            .anchor(gpui_kit::Anchor::TopRight)
            .open(open)
            .on_open_change(move |open: &bool, window, cx| {
                let open = *open;
                on_change.update(cx, |finder, cx| {
                    finder.open = open;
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
            .content(move |_, _, _| content.clone())
            .into_any_element()
    }
}

/// A fade from the bar's color to clear, over a scrolled strip's end.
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
        self.inner.content_frame(group, window, cx)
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

    fn render_drop_indicator(&self, indicator: DropIndicator, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.inner.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.inner.render_empty(group, window, cx)
    }

    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        let state = self.state(group.node());
        let tabs = Self::tabs(group, cx);
        let theme = cx.theme().clone();
        let bar = theme.title_bar;

        // Leave room for the window buttons when this group's bar is at the
        // window's top-left corner (or hasn't been laid out yet).
        let inset = state
            .bounds
            .get()
            .is_none_or(|b| b.origin.x < TRAFFIC_LIGHT_INSET && b.origin.y < TOP_EDGE_TOLERANCE);
        let active_ix = group.active_ix();
        if state.shown_ix.replace(Some(active_ix)) != Some(active_ix) {
            state.scroll.scroll_to_item(active_ix);
        }
        let offset = state.scroll.offset().x;
        let max = state.scroll.max_offset().x;
        let scrolled_start = offset < -SCROLL_TOLERANCE;
        let scrolled_end = max > SCROLL_TOLERANCE && -offset < max - SCROLL_TOLERANCE;
        let droppable = group.is_droppable();
        let tab_count = tabs.len();
        let menu = (tab_count > 1).then(|| Self::render_tab_menu(group, &tabs, window, cx));
        let tab_elements: Vec<AnyElement> = tabs
            .into_iter()
            .map(|tab| Self::render_tab(tab, group, cx))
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
            .child(
                div()
                    .relative()
                    .h_full()
                    .min_w_0()
                    .flex_shrink(1.0)
                    .child(
                        h_flex()
                            .id("session-tabs")
                            .h_full()
                            .overflow_x_scroll()
                            .track_scroll(&state.scroll)
                            .children(tab_elements),
                    )
                    .when(scrolled_start, |strip| strip.child(fade(bar, true)))
                    .when(scrolled_end, |strip| strip.child(fade(bar, false))),
            )
            .child({
                let empty = window_drag_region(
                    div()
                        .id("tab-bar-empty-space")
                        .h_full()
                        .flex_1()
                        .min_w(px(32.0)),
                );
                if droppable {
                    let group = group.clone();
                    let node = group.node();
                    let target = theme.drop_target;
                    empty
                        .drag_over::<DragPanel>(move |style, _, _, _| style.bg(target))
                        .on_drop(move |drag: &DragPanel, window, cx| {
                            let ix = (drag.source() == node).then(|| tab_count.saturating_sub(1));
                            group.drop_panel(drag.clone(), ix, false, window, cx);
                        })
                } else {
                    empty
                }
            })
            .children(menu.map(|menu| div().px_1().flex_shrink_0().child(menu)))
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
        assert_eq!(
            labels[0],
            ("app-server.log".to_string(), Some("logs".to_string()))
        );
        assert_eq!(
            labels[1],
            ("app-server.log".to_string(), Some("other".to_string()))
        );
        assert_eq!(labels[2], ("live.log".to_string(), None));
    }
}
