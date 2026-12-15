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

use crate::app::application::{StartupFiles, WatchTower};
use crate::commands::actions::register_global_actions;
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::shortcuts;
use crate::state::AppState;
use crate::style::{TAB_STRIP_IS_TITLE_BAR, TRAFFIC_LIGHT_POSITION, WINDOW_MIN_SIZE, default_window_bounds};
use crate::theme;
use crate::{natural_sort, session_state};
use gpui_kit::{App, AppContext, QuitMode, TitlebarOptions, WindowBounds, WindowOptions};
use std::path::PathBuf;
use tracing::{debug, error, info, trace};
use watch_tower_config::AppConfig;
use watch_tower_localization::{self as localization, translate};
use watch_tower_platform as app_icon;

fn on_run(config: AppConfig, mut files: Vec<PathBuf>, cx: &mut App) {
    info!("Starting Watch Tower application runtime");
    files.sort_by(|a, b| natural_sort::natural_path_cmp(a, b));
    let files = StartupFiles::new(files, cx);
    debug!(%files, "Initializing gpui-kit runtime subsystem");
    theme::init_gpui_kit(cx);
    cx.set_global(AppState::new(config));
    AppState::flush_on_quit(cx);

    theme::init_and_watch(cx);

    app_icon::install();
    cx.activate(true);
    trace!("Registering global action handlers");
    register_global_actions(cx);
    shortcuts::apply(cx);
    ShortcutRecorder::init(cx);

    let saved = session_state::SessionState::load().window;
    let window_bounds = match saved {
        Some(g) if g.maximized => WindowBounds::Maximized(g.bounds()),
        Some(g) => WindowBounds::Windowed(g.bounds()),
        None => WindowBounds::Windowed(default_window_bounds(None, cx)),
    };
    // macOS animates maximizing a window that is on screen, which takes about
    // a third of a second. A hidden one changes size at once, so show it after.
    let show_after_maximizing = cfg!(target_os = "macos") && matches!(window_bounds, WindowBounds::Maximized(_));
    let options = WindowOptions {
        show: !show_after_maximizing,
        window_bounds: Some(window_bounds),
        window_min_size: Some(WINDOW_MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some(translate!("app-title").into()),
            appears_transparent: TAB_STRIP_IS_TITLE_BAR,
            traffic_light_position: TAB_STRIP_IS_TITLE_BAR.then_some(TRAFFIC_LIGHT_POSITION),
        }),
        app_owns_titlebar_drag: TAB_STRIP_IS_TITLE_BAR,
        app_id: Some(app_icon::APP_ID.to_owned()),
        icon: app_icon::window_icon(),
        ..Default::default()
    };

    debug!("Opening primary application window");
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        if show_after_maximizing {
            // GPUI has already queued the maximizing, and this is queued behind it.
            window.activate_window();
        }
        cx.new(|cx| {
            let watch_tower = WatchTower::new(window, cx);
            WatchTower::open_startup_files(files, window, cx);
            watch_tower
        })
    });
    cx.spawn(async move |_| {
        if let Err(err) = opening.await {
            error!(error = %err, "Failed to open primary application window");
            // Without a window there is nothing to show the error in, and on
            // macOS quitting doesn't return to `main`, so report it and exit.
            eprintln!("Watch Tower couldn't open its window: {err:#}");
            std::process::exit(1);
        }
    })
    .detach();
}

/// Starts the application and opens `files` in tabs. Returns when the
/// application quits.
pub fn run(app_config: AppConfig, files: Vec<PathBuf>) {
    let locale = &app_config.config().locale;
    localization::configure(
        locale.locale.as_deref(),
        &locale.number_format(),
        locale.group_line_numbers,
    );
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| on_run(app_config, files, cx));
}
