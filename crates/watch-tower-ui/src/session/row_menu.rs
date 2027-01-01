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

use crate::session::log_row::HorizontalScroll;
use crate::session::row_selection::RowSelection;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollbarHandle as _;
use gpui_kit::{
    Action, App, Bounds, Context, Entity, FocusHandle, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    PlatformInput, Point, UniformListScrollHandle, Window, point, px,
};

#[derive(Debug, Default)]
pub struct RowMenu {
    pub focus: Option<FocusHandle>,
    /// The press that opens the menu isn't a click on the row under it.
    pub opening_from_keyboard: bool,
}

impl RowMenu {
    /// True from when the menu takes the focus. A list's `contains_focused`
    /// misses its menu until it has been drawn once, which made the list flash.
    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window))
    }
}

pub fn menu_command<V: 'static>(
    label: String,
    action: impl Action,
    view: &Entity<V>,
    run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label)
        .action(Box::new(action))
        .on_click(move |_, window, cx| view.update(cx, |view, cx| run(view, window, cx)))
}

/// Where the rows of a list are in the window.
pub struct RowPlaces<'a> {
    pub view: Bounds<Pixels>,
    /// The bottom of a row, or `None` if the list doesn't have it.
    pub bottom: Box<dyn Fn(usize) -> Option<Pixels> + 'a>,
}

/// The rows of a `uniform_list`, whose first one is `first_row`.
pub fn uniform_rows(list: &UniformListScrollHandle, first_row: usize, row_height: Pixels) -> RowPlaces<'static> {
    let (view, scrolled) = {
        let state = list.0.borrow();
        (state.base_handle.bounds(), state.base_handle.offset().y)
    };

    RowPlaces {
        view,
        bottom: Box::new(move |row| {
            let row = row.checked_sub(first_row)?;
            Some(view.top() + scrolled + (row + 1) * row_height)
        }),
    }
}

/// Where a menu opened from the keyboard goes: under the selection if its end
/// is in view, else under the cursor's row, as far along as the pointer. With
/// neither in view, it goes at the pointer.
pub fn keyboard_menu_position(
    selection: &RowSelection,
    rows: &RowPlaces<'_>,
    columns: &HorizontalScroll,
    pointer: Point<Pixels>,
) -> Point<Pixels> {
    let text = columns.viewport_bounds();
    let area = Bounds::from_corners(
        point(text.left(), rows.view.top()),
        rows.view.bottom_right(),
    );

    let end = selection
        .rows()
        .ranges()
        .last()
        .map(|range| range.end.saturating_sub(1));

    let along = if (area.left()..area.right()).contains(&pointer.x) {
        pointer.x
    } else {
        area.left()
    };

    [end, selection.cursor]
        .into_iter()
        .flatten()
        .filter_map(|row| (rows.bottom)(row))
        // A pixel up, so that it is still in the row.
        .map(|bottom| point(along, bottom - px(1.0)))
        .find(|position| area.contains(position))
        .unwrap_or_else(|| {
            if rows.view.contains(&pointer) {
                pointer
            } else {
                area.origin
            }
        })
}

/// Opens the menu at `position`, which only a right press can choose. The
/// pointer is then put back where it is.
pub fn open_menu_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let pointer = window.mouse_position();
    let press = MouseDownEvent {
        button: MouseButton::Right,
        position,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    };

    window.dispatch_event(PlatformInput::MouseDown(press), cx);
    let back = MouseMoveEvent {
        position: pointer,
        pressed_button: None,
        modifiers: Modifiers::none(),
    };

    window.dispatch_event(PlatformInput::MouseMove(back), cx);
}
