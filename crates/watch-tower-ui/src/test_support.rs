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

//! Checks the UI tests share.

use crate::state::AppState;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{App, Role, TestAppContext, Window};
use std::path::Path;
use std::time::Duration;
use watch_tower_config::AppConfig;
use watch_tower_directories::AppDirectories;

/// The default settings, saved under `dir` instead of the user's own
/// configuration.
pub fn app_state(dir: &Path) -> AppState {
    AppState::saving_in(
        AppConfig::default(),
        AppDirectories {
            config_dir: dir.join("config"),
            log_dir: dir.join("logs"),
            state_dir: dir.join("state"),
        },
    )
}

/// Lets the timers that are running end, such as the pause before a search,
/// and the work they start.
pub fn settle(cx: &TestAppContext) {
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
}

/// Roles a person reaches and operates, which a screen reader must be able
/// to name.
const OPERABLE: [Role; 12] = [
    Role::Button,
    Role::CheckBox,
    Role::ComboBox,
    Role::Link,
    Role::MenuItem,
    Role::MenuItemCheckBox,
    Role::MenuItemRadio,
    Role::RadioButton,
    Role::Slider,
    Role::Switch,
    Role::Tab,
    Role::TextInput,
];

/// Draws the window and panics naming every control without an accessible
/// name. Returns how many controls were checked, so a caller can tell the
/// check saw the surface at all.
pub fn assert_controls_are_named(window: &mut Window, cx: &mut App) -> usize {
    window.render_frame(cx);
    let controls: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|element| element.role().is_some_and(|role| OPERABLE.contains(&role)))
        .collect();
    let unnamed: Vec<_> = controls
        .iter()
        .filter(|element| element.label().is_none_or(|label| label.trim().is_empty()))
        .map(|element| format!("{:?} {:?}", element.role(), element.path().last()))
        .collect();
    assert!(
        unnamed.is_empty(),
        "controls without an accessible name: {unnamed:#?}"
    );
    controls.len()
}
