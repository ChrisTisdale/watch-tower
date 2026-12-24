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

//! A button that shows a setting's value and opens a list to pick another.
//!
//! A `PopupMenu` tells assistive technology that it has the focus, but not
//! which of its items is highlighted, so a screen reader stays silent in it.

use crate::press_focus::{button_focus, focus_on_press};
use crate::style::CONTROL_WIDTH;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AccessibleAction, Anchor, App, ClickEvent, ElementId, Entity, FocusHandle, KeyDownEvent, MouseButton, Role,
    ScrollHandle, TestSupportExt as _, Window, anchored, deferred, div, px, rems,
};
use std::rc::Rc;
use std::time::Duration;

/// The context the library binds the arrow keys, Enter and Escape in.
const LIST_KEY_CONTEXT: &str = "PopupMenu";

/// How long a closed list stays, unseen, for assistive technology. `VoiceOver`
/// can keep its cursor on an option that goes away as the focus leaves it.
const LINGER: Duration = Duration::from_millis(150);

type Choose = Rc<dyn Fn(usize, &mut Window, &mut App)>;

struct ListState {
    open: bool,
    lingers: bool,
    pressed_while_open: bool,
    highlighted: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

#[derive(IntoElement)]
pub(super) struct ChoiceButton {
    id: &'static str,
    title: String,
    current_label: String,
    options: Vec<String>,
    current: Option<usize>,
    choose: Choose,
}

impl ChoiceButton {
    /// `choose` gets the position of the picked option.
    pub(super) fn new(
        id: &'static str,
        title: &str,
        options: Vec<String>,
        current: Option<usize>,
        choose: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let current_label = current
            .and_then(|ix| options.get(ix))
            .cloned()
            .unwrap_or_default();
        Self {
            id,
            title: title.to_owned(),
            current_label,
            options,
            current,
            choose: Rc::new(choose),
        }
    }

    /// The value to show when it is none of the options.
    pub(super) fn with_fallback_label(mut self, label: String) -> Self {
        if self.current.is_none() {
            self.current_label = label;
        }
        self
    }
}

impl RenderOnce for ChoiceButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            title,
            current_label,
            options,
            current,
            choose,
        } = self;
        let state = window.use_keyed_state(
            ElementId::NamedChild(ElementId::from(id).into(), "choices".into()),
            cx,
            |_, cx| ListState {
                open: false,
                lingers: false,
                pressed_while_open: false,
                highlighted: 0,
                focus: cx.focus_handle(),
                scroll: ScrollHandle::new(),
            },
        );
        if state.read(cx).open && !state.read(cx).focus.is_focused(window) {
            state.update(cx, |state, _| state.open = false);
        }
        let open = state.read(cx).open;

        let mut button = Button::new(id)
            .w(CONTROL_WIDTH)
            .role(Role::ComboBox)
            .aria_expanded(open)
            .accessibility_label(format!("{title}: {current_label}"))
            .label(current_label)
            .dropdown_caret(true)
            .outline();
        let button_focus = button_focus(&mut button, window, cx);
        let show = {
            let state = state.clone();
            let first = current.unwrap_or(0);
            move |window: &mut Window, cx: &mut App| show_list(&state, first, window, cx)
        };
        let button = button.track_focus(&button_focus).on_click({
            let state = state.clone();
            let show = show.clone();
            move |event, window, cx| {
                let closes = state.update(cx, |state, _| std::mem::take(&mut state.pressed_while_open));
                if !closes || matches!(event, ClickEvent::Keyboard(_)) {
                    show(window, cx);
                }
            }
        });

        let list = (open || state.read(cx).lingers).then(|| {
            ChoiceList {
                title,
                options,
                current,
                choose,
                state: state.clone(),
                button_focus: button_focus.clone(),
            }
            .render(window, cx)
        });

        div()
            .relative()
            .child(
                div()
                    .capture_any_mouse_down(move |_, _, cx| {
                        state.update(cx, |state, _| state.pressed_while_open = state.open);
                    })
                    .child(focus_on_press(button_focus).child(button)),
            )
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if !open && !key.modifiers.modified() && matches!(key.key.as_str(), "up" | "down") {
                    cx.stop_propagation();
                    show(window, cx);
                }
            })
            .children(list)
    }
}

fn show_list(state: &Entity<ListState>, highlighted: usize, window: &mut Window, cx: &mut App) {
    let focus = state.update(cx, |state, cx| {
        state.open = true;
        state.lingers = false;
        cx.notify();
        state.focus.clone()
    });
    focus.focus(window, cx);
    highlight(state, highlighted, cx);
}

fn close_list(state: &Entity<ListState>, window: &Window, cx: &mut App) {
    let lingers = window.is_a11y_active();
    state.update(cx, |state, cx| {
        if !state.open {
            return;
        }
        state.open = false;
        state.lingers = lingers;
        cx.notify();
        if lingers {
            cx.spawn(async move |state, cx| {
                cx.background_executor().timer(LINGER).await;
                state.update(cx, |state, cx| {
                    state.lingers = false;
                    cx.notify();
                })
            })
            .detach_and_log_err(cx);
        }
    });
}

fn highlight(state: &Entity<ListState>, ix: usize, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.highlighted = ix;
        state.scroll.scroll_to_item(ix);
        cx.notify();
    });
}

struct ChoiceList {
    title: String,
    options: Vec<String>,
    current: Option<usize>,
    choose: Choose,
    state: Entity<ListState>,
    button_focus: FocusHandle,
}

impl ChoiceList {
    fn render(self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let Self {
            title,
            options,
            current,
            choose,
            state,
            button_focus,
        } = self;
        let last = options.len().saturating_sub(1);
        let (open, highlighted, focus, scroll) = {
            let state = state.read(cx);
            (
                state.open,
                state.highlighted,
                state.focus.clone(),
                state.scroll.clone(),
            )
        };
        let close = Rc::new({
            let state = state.clone();
            move |window: &mut Window, cx: &mut App| {
                close_list(&state, window, cx);
                button_focus.focus(window, cx);
            }
        });
        let pick: Choose = Rc::new({
            let close = Rc::clone(&close);
            move |ix, window, cx| {
                close(window, cx);
                choose(ix, window, cx);
            }
        });
        let count = options.len();
        let rows = options
            .into_iter()
            .enumerate()
            .map(|(ix, label)| {
                option_row(
                    ix,
                    label,
                    current == Some(ix),
                    open && highlighted == ix,
                    &state,
                    &pick,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let move_to = |target: usize| {
            let state = state.clone();
            move |cx: &mut App| highlight(&state, target, cx)
        };
        let (up, down) = (
            move_to(highlighted.checked_sub(1).unwrap_or(last)),
            move_to(if highlighted < last {
                highlighted + 1
            } else {
                0
            }),
        );
        let max_height = (window.viewport_size().height * 0.6).min(px(320.0));
        let popup = v_flex()
            .id("choice-list")
            .role(Role::ListBox)
            .aria_label(title)
            .aria_size_of_set(count)
            .test_support()
            .key_context(LIST_KEY_CONTEXT)
            .when(open, |list| list.track_focus(&focus))
            .popover_style(cx)
            .map(|list| {
                if open {
                    list.occlude()
                } else {
                    list.opacity(0.0)
                }
            })
            .w(CONTROL_WIDTH)
            .max_h(max_height)
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .p_1()
            .gap_y_0p5()
            .on_action(move |_: &SelectUp, _, cx| up(cx))
            .on_action(move |_: &SelectDown, _, cx| down(cx))
            .on_action(move |_: &Confirm, window, cx| pick(highlighted, window, cx))
            .on_action({
                let close = Rc::clone(&close);
                move |_: &Cancel, window, cx| close(window, cx)
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| list_key(event, &state, last, window, cx))
            .when(open, |list| {
                list.on_mouse_down_out(move |_, window, cx| close(window, cx))
            })
            .children(rows);
        below_button(popup)
    }
}

fn list_key(event: &KeyDownEvent, state: &Entity<ListState>, last: usize, window: &mut Window, cx: &mut App) {
    match event.keystroke.key.as_str() {
        "home" => highlight(state, 0, cx),
        "end" => highlight(state, last, cx),
        "space" => window.dispatch_action(Box::new(Confirm { secondary: false }), cx),
        _ => return,
    }
    cx.stop_propagation();
}

fn below_button(popup: impl IntoElement) -> impl IntoElement {
    div().absolute().bottom_0().right_0().child(
        deferred(
            anchored()
                .anchor(Anchor::TopRight)
                .snap_to_window_with_margin(px(8.0))
                .child(div().pt_1().child(popup)),
        )
        .with_priority(1),
    )
}

fn option_row(
    ix: usize,
    label: String,
    current: bool,
    highlighted: bool,
    state: &Entity<ListState>,
    pick: &Choose,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let open = state.read(cx).open;
    let state = state.clone();
    let pick_accessibly = Rc::clone(pick);
    let pick = Rc::clone(pick);
    h_flex()
        .id(("choice", ix))
        .role(Role::ListBoxOption)
        .aria_label(label.clone())
        .aria_position_in_set(ix + 1)
        // On macOS `VoiceOver` may select an option by moving to it, and that
        // arrives as a click, which would pick it.
        .when(!cfg!(target_os = "macos"), |row| row.aria_selected(current))
        .when(
            highlighted,
            StatefulInteractiveElement::aria_active_descendant,
        )
        .test_support()
        .flex_shrink_0()
        .h(rems(1.625))
        .px_2()
        .gap_x_1()
        .rounded(theme.radius)
        .text_sm()
        .when(highlighted, |row| {
            row.bg(theme.accent).text_color(theme.accent_foreground)
        })
        .child(div().size_4().flex_shrink_0().when(current, |mark| {
            mark.child(Icon::new(IconName::Check).small())
        }))
        .child(div().min_w_0().truncate().child(label))
        .when(open, |row| {
            row.on_mouse_move(move |_, _, cx| {
                if state.read(cx).highlighted != ix {
                    state.update(cx, |state, cx| {
                        state.highlighted = ix;
                        cx.notify();
                    });
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                pick_accessibly(ix, window, cx);
            })
            .on_click(move |_, window, cx| pick(ix, window, cx))
        })
}
