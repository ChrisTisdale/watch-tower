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

//! The Watch Tower window, built with GPUI.

mod app;

use app::WatchTower;
use gpui_kit::{App, AppContext as _, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, px, size};

/// Starts the application and opens its window. Returns when the application quits.
pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(on_run);
}

fn on_run(cx: &mut App) {
    gpui_kit::init(cx);
    cx.activate(true);

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(1200.0), px(800.0)),
            cx,
        )),
        window_min_size: Some(size(px(640.0), px(400.0))),
        titlebar: Some(TitlebarOptions {
            title: Some("Watch Tower".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    if let Err(err) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| WatchTower)) {
        eprintln!("Watch Tower couldn't open its window: {err}");
        std::process::exit(1);
    }
}
