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

use super::reveal::revealed_text;
use super::widgets::{PageBuilder, PageGroup, SettingDef, choice_row};
use crate::commands::accelerator::ShortcutOs;
use crate::commands::conflicts::{BlockReason, Warning};
use crate::commands::recorder::{CaptureMode, Feedback, ShortcutRecorder};
use crate::commands::registry::{EffectiveShortcut, Group, SHORTCUTS, ShortcutDef, Source, effective_shortcuts};
use crate::controls::readable;
use crate::notice::{Notice, NoticeTimeout};
use crate::press_focus::FocusButton;
use crate::state::{AppState, Changed};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::setting::{SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Hsla, Role, SharedString, Window, div, text};
use tracing::debug;
use watch_tower_config::{ShortcutDisplay, ShortcutsConfig};
use watch_tower_localization::translate;

const SHORTCUT_DISPLAY: SettingDef = SettingDef::titled("settings-shortcut-display");

#[derive(Debug)]
pub struct ShortcutsEditor;

#[must_use]
pub fn configurable_in(group: Group, os: ShortcutOs) -> Vec<&'static ShortcutDef> {
    SHORTCUTS
        .iter()
        .filter(|def| def.group == group && def.is_available(os) && !def.is_fixed(os))
        .collect()
}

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

fn display_style(cx: &App) -> ShortcutDisplay {
    config(cx).display
}

fn effective_for(def: &ShortcutDef, cx: &App) -> Option<EffectiveShortcut> {
    effective_shortcuts(config(cx), ShortcutOs::current())
        .into_iter()
        .find(|s| s.def.id == def.id)
}

const fn primary_modifier_name(os: ShortcutOs) -> &'static str {
    match os {
        ShortcutOs::Mac => "Cmd",
        ShortcutOs::Windows | ShortcutOs::Linux => "Ctrl",
    }
}

impl ShortcutsEditor {
    pub fn page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, flat: bool, cx: &App) -> SettingPage {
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
        let mut page = PageBuilder::new(page_title.clone(), flat).with_group(PageGroup::default().with_item(
            SettingItem::render(|_, _, cx| Self::render_intro(cx)).keywords(keywords(vec![
                page_title.clone(),
                translate!("shortcuts-intro"),
                translate!("shortcuts-reset-all"),
            ])),
        ));

        if os == ShortcutOs::Mac {
            page = page.with_group(PageGroup::default().with_item(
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
            let mut setting_group = PageGroup::new(group_title.clone());
            if let Some(key) = group.description_key() {
                setting_group = setting_group.with_description(translate!(key));
            }

            for def in defs {
                let mut terms = vec![page_title.clone(), group_title.clone(), translate!(&def.label_key())];
                terms.extend(keys_of(def));
                setting_group = setting_group.with_item(
                    SettingItem::render(move |_, _, cx| Self::render_row(def, cx)).keywords(keywords(terms)),
                );
            }

            page = page.with_group(setting_group);
        }

        let system_title = translate!("shortcuts-group-system");
        let mut system =
            PageGroup::new(system_title.clone()).with_description(translate!("shortcuts-group-system-description"));

        for def in fixed_on(os) {
            let mut terms = vec![page_title.clone(), system_title.clone(), translate!(&def.label_key())];
            terms.extend(keys_of(def));
            system = system.with_item(
                SettingItem::render(move |_, _, cx| Self::render_fixed_row(def, cx)).keywords(keywords(terms)),
            );
        }

        page.with_group(system).build()
    }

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
                    .text_color(readable(cx.theme().muted_foreground, cx))
                    .child(text!(translate!("shortcuts-intro"))),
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

    fn reset_all(window: &mut Window, cx: &mut App) {
        let previous = config(cx).clone();
        debug!("Resetting all keyboard shortcuts");
        ShortcutRecorder::stop(cx);
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            config.shortcuts.reset_all();
        });

        Notice::plain(translate!("shortcuts-reset-all-done"))
            .with_timeout(NoticeTimeout::Never)
            .with_closing_action(
                "undo-reset-shortcuts",
                translate!("settings-rule-undo"),
                move |_, cx| {
                    let previous = previous.clone();
                    debug!("Restoring keyboard shortcuts");
                    AppState::update(cx, Changed::SHORTCUTS, |config| {
                        // Undo restores the keys only, not a display change made since.
                        let display = config.shortcuts.display;
                        config.shortcuts = previous;
                        config.shortcuts.display = display;
                    });
                },
            )
            .show(window, cx);
    }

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
            .child(
                revealed_text(
                    SharedString::from(format!("shortcut-title-{}", def.id)),
                    Role::Label,
                    translate!(&def.label_key()),
                )
                .text_sm(),
            )
            .when(changed, |title| {
                title.child(
                    div()
                        .text_xs()
                        .text_color(readable(theme.muted_foreground, cx))
                        .child(text!(
                            id = SharedString::from(format!("shortcut-{}-customized", def.id)),
                            translate!("shortcuts-customized")
                        )),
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

    fn render_keys(def: &'static ShortcutDef, shortcut: &EffectiveShortcut, changed: bool, cx: &App) -> AnyElement {
        let os = ShortcutOs::current();
        let adding = ShortcutRecorder::is_recording(def.id, CaptureMode::Add, cx);
        let name = translate!(&def.label_key());
        let count = shortcut.accelerators.len();
        let mut keys = h_flex().gap_1().items_center().flex_shrink_0();
        for (index, accel) in shortcut.accelerators.iter().enumerate() {
            let recording = ShortcutRecorder::is_recording(def.id, CaptureMode::Replace(index), cx);
            let label = accel.display(os, display_style(cx));
            let spoken = accel.display(os, ShortcutDisplay::Text);
            keys = keys.child(
                h_flex()
                    .items_center()
                    .child(FocusButton::new(
                        Button::new(SharedString::from(format!("shortcut-{}-{index}", def.id)))
                            .small()
                            .outline()
                            .toggled(recording)
                            .label(if recording {
                                translate!("shortcuts-recording")
                            } else {
                                label.clone()
                            })
                            .accessibility_label(if recording {
                                translate!("shortcuts-recording-label", { "name" => &name })
                            } else {
                                translate!("shortcuts-change-label", { "name" => &name, "keys" => &spoken })
                            })
                            .on_click(move |_, window, cx| {
                                ShortcutRecorder::start(def, CaptureMode::Replace(index), window, cx);
                            }),
                    ))
                    .child(
                        Button::new(SharedString::from(format!(
                            "shortcut-{}-{index}-remove",
                            def.id
                        )))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .accessibility_label(
                            translate!("shortcuts-remove-label", { "name" => &name, "keys" => &spoken }),
                        )
                        .tooltip(translate!("shortcuts-remove", { "keys" => label }))
                        .on_click(move |event, window, cx| {
                            // On to the add button, past the two buttons of
                            // each later key, as this one goes away.
                            if event.is_keyboard() {
                                for _ in 0..=2 * (count - 1 - index) {
                                    window.focus_next(cx);
                                }
                            }

                            ShortcutRecorder::remove(def, index, cx);
                        }),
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
                    .accessibility_label(translate!("shortcuts-recording-label", { "name" => &name }))
                    .on_click(|_, _, cx| ShortcutRecorder::stop(cx)),
            );
        } else if shortcut.accelerators.is_empty() {
            keys = keys.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(readable(cx.theme().muted_foreground, cx))
                    .child(text!(
                        id = SharedString::from(format!("shortcut-{}-none", def.id)),
                        translate!("shortcuts-none")
                    )),
            );
        }

        keys.child(FocusButton::new(
            Button::new(SharedString::from(format!("shortcut-{}-add", def.id)))
                .small()
                .ghost()
                .label("+")
                .accessibility_label(translate!("shortcuts-add-label", { "name" => &name }))
                .tooltip(translate!("shortcuts-add"))
                .on_click(move |_, window, cx| ShortcutRecorder::start(def, CaptureMode::Add, window, cx)),
        ))
        .child(
            Button::new(SharedString::from(format!("shortcut-{}-reset", def.id)))
                .small()
                .ghost()
                .label("↺")
                .disabled(!changed)
                .accessibility_label(translate!("shortcuts-reset-label", { "name" => &name }))
                .tooltip(translate!("shortcuts-reset"))
                .on_click(move |_, _, cx| ShortcutRecorder::reset(def, cx)),
        )
        .into_any_element()
    }

    fn render_note(def: &'static ShortcutDef, shortcut: &EffectiveShortcut, cx: &App) -> Option<AnyElement> {
        let os = ShortcutOs::current();
        let theme = cx.theme();
        let muted = readable(theme.muted_foreground, cx);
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

                (text, readable(theme.danger, cx), false)
            }
            Some(Feedback::Conflict { other, accel, .. }) => (
                translate!(
                    "shortcuts-conflict",
                    { "keys" => accel.display(os, display_style(cx)), "name" => translate!(&other.label_key()) }
                ),
                readable(theme.warning, cx),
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

                (text, readable(theme.warning, cx), false)
            }
            None if ShortcutRecorder::is_recording_any(def.id, cx) => {
                (translate!("shortcuts-recording-hint"), muted, false)
            }
            None => match &shortcut.source {
                Source::Invalid(values) => (
                    translate!("shortcuts-invalid-config", { "values" => values.join(", ") }),
                    readable(theme.warning, cx),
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
                        .child(LiveRegion::new(
                            SharedString::from(format!("shortcut-{}-note", def.id)),
                            text,
                        )),
                )
                .when(use_here, |line| {
                    line.child(
                        Button::new(SharedString::from(format!("shortcut-{}-use-here", def.id)))
                            .xsmall()
                            .outline()
                            .label(translate!("shortcuts-use-here"))
                            .accessibility_label(translate!(
                                "shortcuts-use-here-label",
                                { "name" => translate!(&def.label_key()) }
                            ))
                            .on_click(move |_, _, cx| ShortcutRecorder::use_here(def.id, cx)),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_fixed_row(def: &'static ShortcutDef, cx: &App) -> AnyElement {
        let os = ShortcutOs::current();
        let keys = def.default_accelerators(os);
        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_3()
            .child(
                revealed_text(
                    SharedString::from(format!("shortcut-title-{}", def.id)),
                    Role::Label,
                    translate!(&def.label_key()),
                )
                .text_sm()
                .text_color(readable(cx.theme().muted_foreground, cx)),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!("shortcut-{}-fixed", def.id)))
                    .role(Role::Label)
                    .aria_label(
                        keys.iter()
                            .map(|accel| accel.display(os, ShortcutDisplay::Text))
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .aria_description(translate!("shortcuts-fixed"))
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

fn render_shortcut_display_item(cx: &App) -> AnyElement {
    choice_row(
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
