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

use gpui_kit::{App, Global};
use tracing::{debug, info};
use watch_tower_config::{AppConfig, Config, ConfigLoadProblem};

/// The configuration and what is derived from it, shared as a GPUI global.
#[derive(Debug)]
pub struct AppState {
    config: AppConfig,
    system_is_dark: Option<bool>,
}

impl AppState {
    #[must_use]
    pub fn new(config: AppConfig) -> Self {
        info!("Initializing AppState");
        debug!(appearance = ?config.appearance(), "AppState initialized");
        Self {
            config,
            system_is_dark: None,
        }
    }

    /// The current settings.
    #[must_use]
    pub fn config(cx: &App) -> &Config {
        cx.global::<Self>().config.config()
    }

    /// Whether the system appearance was dark when the theme was last applied.
    #[must_use]
    pub fn system_is_dark(cx: &App) -> Option<bool> {
        cx.global::<Self>().system_is_dark
    }

    /// Why the configuration file couldn't be used at startup, if it couldn't.
    #[must_use]
    pub fn load_problem(cx: &App) -> Option<ConfigLoadProblem> {
        cx.global::<Self>().config.load_problem().cloned()
    }

    /// Records the system appearance the theme is chosen for.
    pub fn set_system_is_dark(is_dark: bool, cx: &mut App) {
        cx.global_mut::<Self>().system_is_dark = Some(is_dark);
    }
}

impl Global for AppState {}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn records_the_system_appearance_and_load_problem(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| cx.set_global(AppState::new(AppConfig::default())));
        assert_eq!(cx.update(|cx| AppState::load_problem(cx)), None);
        assert_eq!(cx.update(|cx| AppState::system_is_dark(cx)), None);
        cx.update(|cx| AppState::set_system_is_dark(true, cx));
        assert_eq!(cx.update(|cx| AppState::system_is_dark(cx)), Some(true));
        assert_eq!(
            cx.update(|cx| AppState::config(cx)
                .appearance
                .effective_theme(true)
                .to_owned()),
            "Catppuccin Macchiato"
        );
    }
}
