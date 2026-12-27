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

//! Scrolling a settings page to the text assistive technology moves to.
//!
//! It asks the text itself, and GPUI has no answer of its own.

use gpui_kit::prelude::*;
use gpui_kit::{
    AccessibleAction, App, Bounds, Div, ElementId, Pixels, PlatformInput, Role, ScrollDelta, ScrollEvent, Stateful,
    Window, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// The most the window's title and the page's heading take above the page.
const ABOVE_PAGE: Pixels = px(110.0);
/// The most the bar with the Done button takes below it.
const BELOW_PAGE: Pixels = px(70.0);

/// Text that brings itself into view when assistive technology asks.
pub(super) fn revealed_text(id: impl Into<ElementId>, role: Role, text: String) -> Stateful<Div> {
    let place = Rc::new(Cell::new(Bounds::default()));
    let text_element = div()
        .on_children_prepainted({
            let place = Rc::clone(&place);
            move |children, _, _| {
                if let Some(&bounds) = children.first() {
                    place.set(bounds);
                }
            }
        })
        .id(id)
        .role(role)
        .on_a11y_action(AccessibleAction::ScrollIntoView, move |_, window, cx| {
            bring_into_view(place.get(), window, cx);
        });

    if role == Role::Label {
        text_element.aria_value(text.clone())
    } else {
        text_element.aria_label(text.clone())
    }
    .child(text)
}

/// Scrolls the page as a wheel would, to put `place` in the middle.
///
/// GPUI's own way, `Window::request_autoscroll`, makes a list draw twice, which
/// panics in GPUI 0.3.0 with assistive technology connected:
/// <https://github.com/zed-industries/gpui/issues/176>.
pub(super) fn bring_into_view(place: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let height = window.viewport_size().height;
    if place.top() >= ABOVE_PAGE && place.bottom() <= height - BELOW_PAGE {
        return;
    }

    let middle = (ABOVE_PAGE + height - BELOW_PAGE) / 2.0;
    let scroll = ScrollEvent {
        position: point(place.center().x, middle),
        delta: ScrollDelta::Pixels(point(px(0.0), middle - place.center().y)),
        ..Default::default()
    };

    window.dispatch_event(PlatformInput::Scroll(scroll), cx);
}
