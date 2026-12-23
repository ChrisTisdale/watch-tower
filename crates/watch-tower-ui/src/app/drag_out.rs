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

use gpui_kit::component::dock::PanelId;
use gpui_kit::{AnyWindowHandle, Bounds, Pixels, Point, px};

const DISTANCE: Pixels = px(48.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraggedTab {
    pub panel: PanelId,
    pub offset: Point<Pixels>,
    pub window: Bounds<Pixels>,
}

/// GPUI only tells whether something is dragged, which may be the splitter
/// between two panes. So this must be cleared when the drag ends.
#[derive(Debug, Default)]
pub struct DragOut {
    tab: Option<DraggedTab>,
    target: Option<AnyWindowHandle>,
}

impl DragOut {
    pub const fn note(&mut self, tab: DraggedTab) {
        self.tab = Some(tab);
    }

    #[must_use]
    pub const fn is_dragging(&self) -> bool {
        self.tab.is_some()
    }

    #[must_use]
    pub const fn target(&self) -> Option<AnyWindowHandle> {
        self.target
    }

    pub fn move_over(&mut self, target: Option<AnyWindowHandle>) -> Option<AnyWindowHandle> {
        std::mem::replace(&mut self.target, target).filter(|&left| target != Some(left))
    }

    pub const fn clear(&mut self) -> Option<AnyWindowHandle> {
        self.tab = None;
        self.target.take()
    }

    pub fn release(&mut self, position: Point<Pixels>) -> Option<DraggedTab> {
        self.tab
            .take()
            .filter(|tab| !tab.window.contains(&position))
    }
}

impl DraggedTab {
    #[must_use]
    pub fn is_far_outside(&self, position: Point<Pixels>) -> bool {
        is_far_outside(self.window, position)
    }
}

fn is_far_outside(window: Bounds<Pixels>, position: Point<Pixels>) -> bool {
    [
        window.left() - position.x,
        position.x - window.right(),
        window.top() - position.y,
        position.y - window.bottom(),
    ]
    .iter()
    .any(|&distance| distance > DISTANCE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};
    use rstest::rstest;

    #[rstest]
    #[case::inside(500.0, 300.0, false)]
    #[case::at_the_edge(1000.0, 600.0, false)]
    #[case::just_right_of_it(1048.0, 300.0, false)]
    #[case::right_of_it(1049.0, 300.0, true)]
    #[case::just_left_of_it(-48.0, 300.0, false)]
    #[case::left_of_it(-49.0, 300.0, true)]
    #[case::just_above_it(500.0, -48.0, false)]
    #[case::above_it(500.0, -49.0, true)]
    #[case::just_below_it(500.0, 648.0, false)]
    #[case::below_it(500.0, 649.0, true)]
    fn a_tab_is_far_outside_beyond_the_distance(#[case] x: f32, #[case] y: f32, #[case] outside: bool) {
        let window = Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(600.0)));
        assert_eq!(is_far_outside(window, point(px(x), px(y))), outside);
    }
}
