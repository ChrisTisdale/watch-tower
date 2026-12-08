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

//! Themes: the bundled theme files, the user's own themes, choosing the
//! light or dark theme for the system appearance, and the theme's log level
//! colors for highlight rules.

pub mod level_colors;

use crate::state::AppState;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString};
use level_colors::LevelColors;
use std::path::PathBuf;
use tracing::{debug, error, info, trace, warn};
use watch_tower_config::app_dirs;
use watch_tower_localization::translate;

fn source_custom_themes_dir() -> Option<PathBuf> {
    match app_dirs() {
        Ok(dirs) => {
            let custom_themes = dirs.config_dir.join("themes");
            if custom_themes.exists() {
                Some(custom_themes)
            } else {
                debug!("No custom themes found");
                None
            }
        }
        Err(e) => {
            warn!("Failed to get app directories: {e}");
            None
        }
    }
}

/// Loads the themes compiled into the application and, when the
/// configuration folder has a `themes` folder, watches it for changes.
pub fn init_and_watch(cx: &mut App) {
    if let Some(dir) = source_custom_themes_dir() {
        info!(themes_dir = %dir.display(), "Watching the custom source themes directory");
        if let Err(err) = ThemeRegistry::watch_dir(dir, cx, move |cx| {
            trace!("Theme directory changed event triggered");
            load_bundled_themes(cx);
            apply_configured_theme(cx);
        }) {
            load_bundled_themes(cx);
            error!("Failed to watch themes directory: {err}");
        }
    } else {
        debug!("No custom themes directory found, using only bundled themes");
        load_bundled_themes(cx);
    }
}

/// Adds the bundled themes to the registry, before the first window looks
/// one up.
fn load_bundled_themes(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for &(file, json) in crate::resources::THEMES {
        match registry.load_themes_from_str(json) {
            Ok(()) => trace!(file, "Loaded bundled theme file"),
            Err(err) => error!(file, "Failed to parse bundled theme file: {err}"),
        }
    }
}

pub fn apply_configured_theme(cx: &mut App) {
    let is_dark = AppState::system_is_dark(cx).unwrap_or_else(|| ThemeMode::from(cx.window_appearance()).is_dark());
    apply_for_appearance(is_dark, cx);
}

pub fn apply_for_appearance(is_dark: bool, cx: &mut App) {
    AppState::set_system_is_dark(is_dark, cx);
    let name = AppState::config(cx)
        .appearance
        .effective_theme(is_dark)
        .to_string();
    apply_theme_by_name(&name, cx);
}

pub fn apply_theme_by_name(name: &str, cx: &mut App) {
    let Some(theme_cfg) = ThemeRegistry::global(cx).themes().get(name).cloned() else {
        warn!(
            theme = name,
            "Theme not found in ThemeRegistry; keeping active theme"
        );
        return;
    };

    info!(theme = name, mode = ?theme_cfg.mode, "Applying theme");
    // Level colors come from the user's themes folder when a file there has
    // the theme, otherwise from the bundled files.
    let level_colors = source_custom_themes_dir()
        .and_then(|dir| LevelColors::load(&dir, name))
        .unwrap_or_else(|| LevelColors::bundled(name));
    AppState::set_level_colors(level_colors, cx);
    let mode = theme_cfg.mode;
    {
        let global_theme = Theme::global_mut(cx);
        match mode {
            ThemeMode::Light => global_theme.light_theme = theme_cfg,
            ThemeMode::Dark => global_theme.dark_theme = theme_cfg,
        }
    }

    trace!(
        theme = name,
        "Theme global state updated; notifying theme change"
    );
    Theme::change(mode, None, cx);
}

/// Every loaded theme, sorted, as its name and the label the Settings window
/// shows for it, such as "Catppuccin Latte (Light)".
#[must_use]
pub fn available_themes(cx: &App) -> Vec<(SharedString, SharedString)> {
    ThemeRegistry::global(cx)
        .sorted_themes()
        .into_iter()
        .map(|cfg| {
            let mode_tag = if cfg.mode.is_dark() {
                translate!("theme-dark")
            } else {
                translate!("theme-light")
            };
            let label: SharedString =
                translate!("theme-option", { "name" => cfg.name.clone(), "mode" => mode_tag }).into();
            (cfg.name.clone(), label)
        })
        .collect()
}
