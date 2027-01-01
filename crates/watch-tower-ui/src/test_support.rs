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

//! Checks the UI tests share.

use crate::state::AppState;
use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{App, ElementId, Modifiers, Role, TestAppContext, VisualTestContext, Window};
use std::path::Path;
use std::time::Duration;
use watch_tower_config::AppConfig;
use watch_tower_directories::AppDirectories;
use watch_tower_tail::STALLED_AFTER;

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

/// Lets so much time pass that reads under way count as stuck.
pub fn outlast_stall(cx: &TestAppContext) {
    for _ in 0..=STALLED_AFTER.as_secs() {
        settle(cx);
    }
}

pub fn right_click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.right_click(id, cx);
    });

    cx.run_until_parked();
}

/// The items of the open menu, without the titles of the menu bar.
pub fn open_menu_items(window: &mut Window) -> Vec<ElementSnapshot> {
    const MENU: &str = "popup-menu";
    if window.find_all(MENU).is_empty() {
        return Vec::new();
    }

    window.within(MENU).find_all_by_role(Role::MenuItem)
}

/// The items of the open menu, and whether each can be chosen.
pub fn menu_items(cx: &mut VisualTestContext) -> Vec<(String, bool)> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        open_menu_items(window)
            .into_iter()
            .filter_map(|item| Some((item.label()?.to_owned(), item.disabled() != Some(true))))
            .collect()
    })
}

pub fn choose_item(cx: &mut VisualTestContext, name: &str) {
    let item = cx.update(|window, cx| {
        window.render_frame(cx);
        open_menu_items(window)
            .into_iter()
            .find(|item| item.label().is_some_and(|label| label.starts_with(name)))
            .expect("the menu has the item")
    });

    cx.simulate_click(item.bounds().center(), Modifiers::default());
    settle(cx);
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

pub fn assert_names_are_unique(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    let mut seen = std::collections::BTreeSet::new();
    let repeated: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|element| element.role().is_some_and(|role| OPERABLE.contains(&role)))
        .filter_map(|element| element.label().map(str::to_owned))
        .filter(|label| !seen.insert(label.clone()))
        .collect();

    assert!(
        repeated.is_empty(),
        "names several controls share: {repeated:#?}"
    );
}

pub fn list_sizes(window: &mut Window, cx: &mut App) -> Vec<(String, u64)> {
    fn collect(node: &serde_json::Value, sizes: &mut Vec<(String, u64)>) {
        if let (Some(label), Some(size)) = (node["label"].as_str(), node["size_of_set"].as_u64()) {
            sizes.push((label.to_owned(), size));
        }

        match node {
            serde_json::Value::Object(fields) => fields.values().for_each(|field| collect(field, sizes)),
            serde_json::Value::Array(items) => items.iter().for_each(|item| collect(item, sizes)),
            _ => {}
        }
    }

    window.render_frame(cx);
    let tree = window
        .debug_a11y_tree_json()
        .expect("accessibility is active");

    let tree = serde_json::from_str(&tree).expect("the tree is JSON");
    let mut sizes = Vec::new();
    collect(&tree, &mut sizes);
    sizes
}
