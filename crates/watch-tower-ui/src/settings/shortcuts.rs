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

//! The Keyboard shortcuts page of Settings: every shortcut the user can
//! change, grouped, with its keys; and the standard shortcuts, read-only.

use super::page_header_style;
use super::widgets::{SettingDef, choice_row};
use crate::commands::accelerator::ShortcutOs;
use crate::commands::conflicts::{BlockReason, Warning};
use crate::commands::recorder::{CaptureMode, Feedback, ShortcutRecorder};
use crate::commands::registry::{EffectiveShortcut, Group, SHORTCUTS, ShortcutDef, Source, effective_shortcuts};
use crate::state::{AppState, Changed};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::label::Label;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Hsla, IntoElement, SharedString, Window, div};
use tracing::info;
use watch_tower_config::{ShortcutDisplay, ShortcutsConfig};
use watch_tower_localization::translate;

const SHORTCUT_DISPLAY: SettingDef = SettingDef::new(
    "settings-shortcut-display",
    "settings-shortcut-display-description",
);

#[derive(Debug)]
pub struct ShortcutsEditor;

/// The shortcuts the page lists for `group` on `os`, in registry order.
#[must_use]
pub fn configurable_in(group: Group, os: ShortcutOs) -> Vec<&'static ShortcutDef> {
    SHORTCUTS
        .iter()
        .filter(|def| def.group == group && def.is_available(os) && !def.is_fixed(os))
        .collect()
}

/// The standard shortcuts that can't be changed on `os`.
#[must_use]
pub fn fixed_on(os: ShortcutOs) -> Vec<&'static ShortcutDef> {
    SHORTCUTS
        .iter()
        .filter(|def| def.is_available(os) && def.is_fixed(os))
        .collect()
}

fn config(cx: &App) -> &ShortcutsConfig {
    &AppState::config(cx).shortcuts
}

/// How keys are written on this page, from the Shortcut display setting.
fn display_style(cx: &App) -> ShortcutDisplay {
    config(cx).display
}

fn effective_for(def: &ShortcutDef, cx: &App) -> Option<EffectiveShortcut> {
    effective_shortcuts(config(cx), ShortcutOs::current())
        .into_iter()
        .find(|s| s.def.id == def.id)
}

/// The name of the primary modifier on this platform.
const fn primary_modifier_name(os: ShortcutOs) -> &'static str {
    match os {
        ShortcutOs::Mac => "Cmd",
        ShortcutOs::Windows | ShortcutOs::Linux => "Ctrl",
    }
}

impl ShortcutsEditor {
    /// The Settings page. `keywords` turns a row's search terms into the
    /// match markers the Settings search uses.
    pub fn page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, cx: &App) -> SettingPage {
        let os = ShortcutOs::current();
        let style = display_style(cx);
        let effective = effective_shortcuts(config(cx), os);
        let keys_of = |def: &ShortcutDef| -> Vec<String> {
            effective
                .iter()
                .find(|s| s.def.id == def.id)
                .map_or_else(Vec::new, |s| {
                    s.accelerators
                        .iter()
                        .map(|k| k.display(os, style))
                        .collect()
                })
        };
        let page_title = translate!("settings-shortcuts");
        let mut page = SettingPage::new(page_title.clone())
            .header_style(&page_header_style())
            .group(SettingGroup::new().item(
                SettingItem::render(|_, _, cx| Self::render_intro(cx)).keywords(keywords(vec![
                    page_title.clone(),
                    translate!("shortcuts-intro"),
                    translate!("shortcuts-reset-all"),
                ])),
            ));
        // Only macOS has a symbol form to choose instead of text.
        if os == ShortcutOs::Mac {
            page = page.group(SettingGroup::new().item(
                SettingItem::render(|_, _, cx| render_shortcut_display_item(cx)).keywords(keywords(
                    SHORTCUT_DISPLAY.terms(std::slice::from_ref(&page_title)),
                )),
            ));
        }
        for group in Group::ALL {
            let defs = configurable_in(group, os);
            if defs.is_empty() {
                continue;
            }
            let group_title = translate!(group.label_key());
            let mut setting_group = SettingGroup::new().title(group_title.clone());
            if let Some(key) = group.description_key() {
                setting_group = setting_group.description(translate!(key));
            }
            for def in defs {
                let mut terms = vec![page_title.clone(), group_title.clone(), translate!(&def.label_key())];
                terms.extend(keys_of(def));
                setting_group = setting_group
                    .item(SettingItem::render(move |_, _, cx| Self::render_row(def, cx)).keywords(keywords(terms)));
            }
            page = page.group(setting_group);
        }
        let system_title = translate!("shortcuts-group-system");
        let mut system = SettingGroup::new()
            .title(system_title.clone())
            .description(translate!("shortcuts-group-system-description"));
        for def in fixed_on(os) {
            let mut terms = vec![page_title.clone(), system_title.clone(), translate!(&def.label_key())];
            terms.extend(keys_of(def));
            system = system
                .item(SettingItem::render(move |_, _, cx| Self::render_fixed_row(def, cx)).keywords(keywords(terms)));
        }
        page.group(system)
    }

    /// The page's introduction, with Reset All.
    fn render_intro(cx: &App) -> AnyElement {
        let customized = !config(cx).has_no_overrides();
        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(translate!("shortcuts-intro")),
            )
            .child(
                Button::new("shortcuts-reset-all")
                    .small()
                    .outline()
                    .label(translate!("shortcuts-reset-all"))
                    .disabled(!customized)
                    .on_click(|_, window, cx| Self::reset_all(window, cx)),
            )
            .into_any_element()
    }

    /// Resets every shortcut, and offers to undo it from a notification.
    fn reset_all(window: &mut Window, cx: &mut App) {
        let previous = config(cx).clone();
        info!("Resetting all keyboard shortcuts");
        ShortcutRecorder::stop(cx);
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            config.shortcuts.reset_all();
        });
        window.push_notification(
            Notification::new()
                .message(translate!("shortcuts-reset-all-done"))
                .placement(gpui_kit::Anchor::BottomRight)
                .action(move |_, _, cx| {
                    let previous = previous.clone();
                    Button::new("undo-reset-shortcuts")
                        .small()
                        .outline()
                        .label(translate!("settings-rule-undo"))
                        .on_click(cx.listener(move |notification, _, window, cx| {
                            let previous = previous.clone();
                            info!("Restoring keyboard shortcuts");
                            AppState::update(cx, Changed::SHORTCUTS, |config| {
                                // Undo restores the keys only, not a display change made since.
                                let display = config.shortcuts.display;
                                config.shortcuts = previous;
                                config.shortcuts.display = display;
                            });
                            notification.dismiss(window, cx);
                        }))
                }),
            cx,
        );
    }

    /// One shortcut: its name, a button per key (click to record new keys,
    /// × to remove it), + to add another key, and Reset. A line under it
    /// explains what is happening while recording, or what went wrong.
    fn render_row(def: &'static ShortcutDef, cx: &App) -> AnyElement {
        let Some(shortcut) = effective_for(def, cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let changed = !matches!(shortcut.source, Source::Default);
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_center()
            .child(Label::new(translate!(&def.label_key())).text_sm())
            .when(changed, |title| {
                title.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(translate!("shortcuts-customized")),
                )
            });

        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(title)
                    .child(Self::render_keys(def, &shortcut, changed, cx)),
            )
            .children(Self::render_note(def, &shortcut, cx))
            .into_any_element()
    }

    /// A shortcut's key buttons, then + and Reset.
    fn render_keys(def: &'static ShortcutDef, shortcut: &EffectiveShortcut, changed: bool, cx: &App) -> AnyElement {
        let os = ShortcutOs::current();
        let adding = ShortcutRecorder::is_recording(def.id, CaptureMode::Add, cx);
        let mut keys = h_flex().gap_1().items_center().flex_shrink_0();
        for (index, accel) in shortcut.accelerators.iter().enumerate() {
            let recording = ShortcutRecorder::is_recording(def.id, CaptureMode::Replace(index), cx);
            let label = accel.display(os, display_style(cx));
            keys = keys.child(
                h_flex()
                    .items_center()
                    .child(
                        Button::new(SharedString::from(format!("shortcut-{}-{index}", def.id)))
                            .small()
                            .outline()
                            .toggled(recording)
                            .label(if recording {
                                translate!("shortcuts-recording")
                            } else {
                                label.clone()
                            })
                            .on_click(move |_, window, cx| {
                                ShortcutRecorder::start(def, CaptureMode::Replace(index), window, cx);
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "shortcut-{}-{index}-remove",
                            def.id
                        )))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .accessibility_label(translate!("shortcuts-remove", { "keys" => label.clone() }))
                        .tooltip(translate!("shortcuts-remove", { "keys" => label }))
                        .on_click(move |_, _, cx| ShortcutRecorder::remove(def, index, cx)),
                    ),
            );
        }
        if adding {
            keys = keys.child(
                Button::new(SharedString::from(format!("shortcut-{}-adding", def.id)))
                    .small()
                    .outline()
                    .toggled(true)
                    .label(translate!("shortcuts-recording"))
                    .on_click(|_, _, cx| ShortcutRecorder::stop(cx)),
            );
        } else if shortcut.accelerators.is_empty() {
            keys = keys.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(translate!("shortcuts-none")),
            );
        }
        keys.child(
            Button::new(SharedString::from(format!("shortcut-{}-add", def.id)))
                .small()
                .ghost()
                .label("+")
                .accessibility_label(translate!("shortcuts-add"))
                .tooltip(translate!("shortcuts-add"))
                .on_click(move |_, window, cx| ShortcutRecorder::start(def, CaptureMode::Add, window, cx)),
        )
        .child(
            Button::new(SharedString::from(format!("shortcut-{}-reset", def.id)))
                .small()
                .ghost()
                .label("↺")
                .disabled(!changed)
                .accessibility_label(translate!("shortcuts-reset"))
                .tooltip(translate!("shortcuts-reset"))
                .on_click(move |_, _, cx| ShortcutRecorder::reset(def, cx)),
        )
        .into_any_element()
    }

    /// The line under a row, if there is something to say.
    fn render_note(def: &'static ShortcutDef, shortcut: &EffectiveShortcut, cx: &App) -> Option<AnyElement> {
        let os = ShortcutOs::current();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (text, color, use_here): (String, Hsla, bool) = match ShortcutRecorder::feedback(def.id, cx) {
            Some(Feedback::Blocked(reason, accel)) => {
                let keys = accel.display(os, display_style(cx));
                let text = match reason {
                    BlockReason::NeedsModifier => {
                        translate!("shortcuts-blocked-needs-modifier", { "primary" => primary_modifier_name(os) })
                    }
                    BlockReason::ReservedBySystem => translate!("shortcuts-blocked-system", { "keys" => keys }),
                    BlockReason::UsedByFixedShortcut(other) => translate!(
                        "shortcuts-blocked-fixed",
                        { "keys" => keys, "name" => translate!(&other.label_key()) }
                    ),
                };
                (text, theme.danger, false)
            }
            Some(Feedback::Conflict { other, accel, .. }) => (
                translate!(
                    "shortcuts-conflict",
                    { "keys" => accel.display(os, display_style(cx)), "name" => translate!(&other.label_key()) }
                ),
                theme.warning,
                true,
            ),
            Some(Feedback::Warn(warning, accel)) => {
                let text = match warning {
                    Warning::ShadowedInTextFields => translate!("shortcuts-warn-text-fields"),
                    Warning::TypesCharacter => translate!("shortcuts-warn-types-character"),
                    Warning::SystemMayUse => {
                        translate!("shortcuts-warn-system", { "keys" => accel.display(os, display_style(cx)) })
                    }
                };
                (text, theme.warning, false)
            }
            None if ShortcutRecorder::is_recording_any(def.id, cx) => {
                (translate!("shortcuts-recording-hint"), muted, false)
            }
            None => match &shortcut.source {
                Source::Invalid(values) => (
                    translate!("shortcuts-invalid-config", { "values" => values.join(", ") }),
                    theme.warning,
                    false,
                ),
                _ => return None,
            },
        };
        Some(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(color)
                        .child(text),
                )
                .when(use_here, |line| {
                    line.child(
                        Button::new(SharedString::from(format!("shortcut-{}-use-here", def.id)))
                            .xsmall()
                            .outline()
                            .label(translate!("shortcuts-use-here"))
                            .on_click(move |_, _, cx| ShortcutRecorder::use_here(def.id, cx)),
                    )
                })
                .into_any_element(),
        )
    }

    /// A standard shortcut: its name and keys, which can't be changed.
    fn render_fixed_row(def: &'static ShortcutDef, cx: &App) -> AnyElement {
        let os = ShortcutOs::current();
        let keys = def.default_accelerators(os);
        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_3()
            .child(
                Label::new(translate!(&def.label_key()))
                    .text_sm()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!("shortcut-{}-fixed", def.id)))
                    .gap_1()
                    .flex_shrink_0()
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(translate!("shortcuts-fixed")).build(window, cx)
                    })
                    .children(
                        keys.iter()
                            .map(|accel| Kbd::label(accel.display(os, display_style(cx))).outline()),
                    ),
            )
            .into_any_element()
    }
}

/// The Shortcut display choice: symbols or text, on macOS.
fn render_shortcut_display_item(cx: &App) -> AnyElement {
    choice_row(
        cx,
        "shortcut-display",
        SHORTCUT_DISPLAY.title(),
        SHORTCUT_DISPLAY.description(),
        display_style(cx),
        vec![ShortcutDisplay::Symbols, ShortcutDisplay::Text],
        |value, _, cx| {
            AppState::update(cx, Changed::empty(), |config| {
                config.shortcuts.display = value;
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_appears_once_per_platform() {
        for os in ShortcutOs::ALL {
            let mut listed: Vec<&str> = Group::ALL
                .iter()
                .flat_map(|group| configurable_in(*group, os))
                .chain(fixed_on(os))
                .map(|def| def.id)
                .collect();
            let count = listed.len();
            listed.sort_unstable();
            listed.dedup();
            assert_eq!(listed.len(), count, "{os:?}");
            let available = SHORTCUTS.iter().filter(|def| def.is_available(os)).count();
            assert_eq!(count, available, "{os:?}");
        }
    }

    #[test]
    fn quit_is_listed_where_it_can_be_changed() {
        let fixed_ids = |os| fixed_on(os).iter().map(|d| d.id).collect::<Vec<_>>();
        assert!(fixed_ids(ShortcutOs::Mac).contains(&"app.quit"));
        assert!(!fixed_ids(ShortcutOs::Windows).contains(&"app.quit"));
        assert!(
            configurable_in(Group::App, ShortcutOs::Windows)
                .iter()
                .any(|d| d.id == "app.quit")
        );
    }
}
