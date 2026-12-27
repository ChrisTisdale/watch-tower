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

use crate::app::main_windows;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Modifiers, MouseButton, MouseMoveEvent, Pixels, PlatformInput, Point, ScaledPixels,
    Window, point, px,
};
use tracing::trace;

const FAR_OUTSIDE: Pixels = px(-10_000.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Targeting {
    AfterRelease,
    ByPosition,
    /// On Windows, only unsafe calls tell which window is in front, so the
    /// positions may name a covered one.
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub window: AnyWindowHandle,
    pub position: Point<Pixels>,
}

#[must_use]
pub fn targeting(cx: &App) -> Option<Targeting> {
    #[cfg(test)]
    {
        cx.try_global::<stand_in::System>()?.targeting
    }

    #[cfg(not(test))]
    if cfg!(target_os = "macos") {
        Some(Targeting::ByPosition)
    } else if cfg!(target_os = "windows") {
        Some(Targeting::Confirmed)
    } else if cx.compositor_name() == "Wayland" {
        Some(Targeting::AfterRelease)
    } else {
        None
    }
}

#[must_use]
pub fn can_join(cx: &App) -> bool {
    main_windows::open_windows(cx).len() > 1 && targeting(cx).is_some()
}

pub fn windows_changed(cx: &mut App) {
    if targeting(cx).is_some() {
        cx.refresh_windows();
    }
}

pub fn at(position: Point<Pixels>, source: &Window, cx: &mut App) -> Option<Target> {
    if targeting(cx) == Some(Targeting::Confirmed) {
        return last_active_at(on_screen(position, source), source, cx);
    }

    let (target, bounds) = by_position(position, source, cx)?;
    is_uncovered(bounds, cx).then_some(target)
}

/// As [`at`], when the button is released. `last` is the window the drag was
/// over just before. Whether that is covered was checked then, and isn't again:
/// the system tells what is at the pointer now, and a fast one has already moved
/// on from `position`.
pub fn at_release(
    position: Point<Pixels>,
    last: Option<AnyWindowHandle>,
    source: &Window,
    cx: &mut App,
) -> Option<Target> {
    if targeting(cx) == Some(Targeting::Confirmed) {
        return at(position, source, cx);
    }

    let (target, bounds) = by_position(position, source, cx)?;
    (last == Some(target.window) || is_uncovered(bounds, cx)).then_some(target)
}

fn by_position(position: Point<Pixels>, source: &Window, cx: &mut App) -> Option<(Target, Bounds<Pixels>)> {
    if targeting(cx) != Some(Targeting::ByPosition) {
        return None;
    }

    // Bounds are relative to each window's own display, and nothing tells how
    // the displays are arranged.
    let display = source.display(cx)?;
    let pointer = source.bounds().origin + position;
    if !display.bounds().contains(&pointer) {
        trace!("The pointer is on another display");
        return None;
    }

    let own = source.window_handle();
    let windows: Vec<_> = front_to_back(cx)
        .into_iter()
        .filter(|window| *window != own)
        .filter_map(|window| {
            let (on, bounds) = window
                .update(cx, |_, window, cx| {
                    let display = window.display(cx).map(|display| display.id());
                    (display, window.bounds())
                })
                .ok()?;

            (on == Some(display.id())).then_some((window, bounds))
        })
        .collect();

    let (window, bounds) = frontmost_at(&windows, pointer)?;
    let is_main = main_windows::open_windows(cx)
        .iter()
        .any(|open| open.handle == window);

    is_main.then(|| {
        let position = pointer - bounds.origin;
        (Target { window, position }, bounds)
    })
}

/// Windows gives the bounds of a window divided by that window's scale, so two
/// windows can only be compared in the screen's own pixels.
#[must_use]
pub fn on_screen(position: Point<Pixels>, window: &Window) -> Point<ScaledPixels> {
    (window.bounds().origin + position).scale(window.scale_factor())
}

fn last_active_at(pointer: Point<ScaledPixels>, source: &Window, cx: &mut App) -> Option<Target> {
    let own = source.window_handle();
    let windows: Vec<_> = main_windows::by_activity(cx)
        .into_iter()
        .filter(|window| *window != own)
        .filter_map(|window| {
            window
                .update(cx, |_, window, _| (window.bounds(), window.scale_factor()))
                .ok()
                .map(|(bounds, scale)| (window, bounds, scale))
        })
        .collect();

    let (window, position) = first_on_screen_at(&windows, pointer)?;
    Some(Target { window, position })
}

fn first_on_screen_at<W: Copy>(
    windows: &[(W, Bounds<Pixels>, f32)],
    pointer: Point<ScaledPixels>,
) -> Option<(W, Point<Pixels>)> {
    windows
        .iter()
        .map(|&(window, bounds, scale)| (window, bounds.scale(scale), scale))
        .find(|(_, bounds, _)| bounds.contains(&pointer))
        .map(|(window, bounds, scale)| {
            let position = pointer - bounds.origin;
            let position = point(
                px(position.x.as_f32() / scale),
                px(position.y.as_f32() / scale),
            );

            (window, position)
        })
}

pub fn open_to_drop_at(position: Point<Pixels>, source: &Window, cx: &mut App) -> Option<Target> {
    at(position, source, cx).filter(|target| {
        let has_dialog = target
            .window
            .update(cx, |_, window, cx| window.has_active_dialog(cx));

        matches!(has_dialog, Ok(false))
    })
}

pub fn show_drop(target: Target, cx: &mut App) {
    // Not from within the source's handler: a listener that stops an event
    // stops it for the whole application.
    cx.defer(move |cx| {
        if cx.has_active_drag() {
            move_pointer(target, cx);
        }
    });
}

pub fn hide_drop(window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| move_pointer_away(window, cx));
}

/// As [`hide_drop`], when the drag is about to end. This can't be deferred: the
/// dock follows the pointer only during a drag, and would otherwise keep the
/// tab's last place for the next one.
pub fn hide_last_drop(window: AnyWindowHandle, cx: &mut App) {
    move_pointer_away(window, cx);
    // Whether an event goes on to further listeners is noted once for all
    // windows, and this may be called while another one handles an event.
    cx.propagate();
}

fn move_pointer_away(window: AnyWindowHandle, cx: &mut App) {
    if cx.has_active_drag() {
        let position = point(FAR_OUTSIDE, FAR_OUTSIDE);
        move_pointer(Target { window, position }, cx);
    }
}

fn move_pointer(Target { window, position }: Target, cx: &mut App) {
    let moved = window.update(cx, |_, window, cx| {
        let event = MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };

        window.dispatch_event(PlatformInput::MouseMove(event), cx);
    });

    if moved.is_err() {
        trace!("The window a tab is dragged over has closed");
    }
}

fn frontmost_at<W: Copy>(windows: &[(W, Bounds<Pixels>)], pointer: Point<Pixels>) -> Option<(W, Bounds<Pixels>)> {
    windows
        .iter()
        .find(|(_, bounds)| bounds.contains(&pointer))
        .copied()
}

#[cfg(not(test))]
fn front_to_back(cx: &App) -> Vec<AnyWindowHandle> {
    cx.window_stack().unwrap_or_default()
}

#[cfg(all(target_os = "macos", not(test)))]
fn is_uncovered(bounds: Bounds<Pixels>, _: &App) -> bool {
    let Some(found) = watch_tower_platform::own_window_at_pointer() else {
        trace!("Another application's window is at the pointer");
        return false;
    };

    let is_same = is_nearly(bounds, [found.x, found.y, found.width, found.height]);
    if !is_same {
        trace!(?found, ?bounds, "Another window is at the pointer");
    }

    is_same
}

#[cfg(all(not(target_os = "macos"), not(test)))]
const fn is_uncovered(_: Bounds<Pixels>, _: &App) -> bool {
    false
}

#[cfg(any(target_os = "macos", test))]
fn is_nearly(bounds: Bounds<Pixels>, frame: [f64; 4]) -> bool {
    [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
        .into_iter()
        .zip(frame)
        .all(|(length, expected)| (f64::from(length.as_f32()) - expected).abs() <= 1.0)
}

#[cfg(test)]
use stand_in::{front_to_back, is_uncovered};

#[cfg(test)]
pub mod stand_in {
    use super::{App, Bounds, Pixels, Targeting, main_windows};
    use gpui_kit::{AnyWindowHandle, Global};

    #[derive(Debug, Default)]
    pub struct System {
        pub targeting: Option<Targeting>,
        pub covered: bool,
    }

    impl Global for System {}

    pub fn install(targeting: Targeting, cx: &mut App) {
        cx.set_global(System {
            targeting: Some(targeting),
            covered: false,
        });
    }

    pub(super) fn front_to_back(cx: &App) -> Vec<AnyWindowHandle> {
        main_windows::by_activity(cx)
    }

    pub(super) fn is_uncovered(_: Bounds<Pixels>, cx: &App) -> bool {
        !cx.global::<System>().covered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::size;
    use rstest::rstest;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[rstest]
    #[case::only_the_front(50.0, 50.0, Some("front"))]
    #[case::both(150.0, 150.0, Some("front"))]
    #[case::only_the_back(250.0, 250.0, Some("back"))]
    #[case::neither(500.0, 50.0, None)]
    #[case::left_of_the_display(-10.0, 50.0, None)]
    fn the_front_window_at_the_pointer_is_found(#[case] x: f32, #[case] y: f32, #[case] found: Option<&str>) {
        let windows = [
            ("front", rect(0.0, 0.0, 200.0, 200.0)),
            ("back", rect(100.0, 100.0, 200.0, 200.0)),
        ];

        let window = frontmost_at(&windows, point(px(x), px(y))).map(|(window, _)| window);
        assert_eq!(window, found);
    }

    #[rstest]
    #[case::same_scale(1.0, 1.0, 1050.0, 50.0)]
    #[case::from_a_larger_scale(1.5, 1.0, 1050.0, 50.0)]
    #[case::to_a_larger_scale(1.0, 1.5, 700.0, 1.0 / 0.03)]
    fn windows_of_different_scales_are_compared_on_the_screen(
        #[case] from: f32,
        #[case] to: f32,
        #[case] left: f32,
        #[case] y: f32,
    ) {
        let target = Bounds::new(point(px(1000.0 / to), px(0.0)), size(px(600.0), px(400.0)));
        let pointer = point(px(1050.0 / from), px(50.0 / from)).scale(from);
        let (window, position) = first_on_screen_at(&[("target", target, to)], pointer).expect("it is there");
        assert_eq!(window, "target");
        let expected = point(px(left) - target.left(), px(y));
        assert!((position - expected).magnitude() < 0.01, "{position:?}");
    }

    #[test]
    fn a_window_is_recognized_by_its_bounds() {
        let bounds = rect(10.0, 20.0, 300.0, 200.0);
        assert!(is_nearly(bounds, [10.4, 19.6, 300.0, 200.0]));
        assert!(!is_nearly(bounds, [38.0, 48.0, 300.0, 200.0]));
        assert!(!is_nearly(bounds, [10.0, 20.0, 300.0, 230.0]));
    }
}
