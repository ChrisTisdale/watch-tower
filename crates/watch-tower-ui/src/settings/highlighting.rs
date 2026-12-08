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

//! The highlight rule editor in Settings.
//!
//! One compact row per rule holds its name, pattern, match options, a menu,
//! and a one-line preview drawn as the log draws it. An invalid regular
//! expression is marked under the pattern. Colors and style are in a section
//! the row's disclosure opens.

use super::widgets::{PREVIEW_SAMPLES, render_preview};
use super::{SettingsView, page_header_style};
use crate::controls::toggle_button;
use crate::highlight_engine::{CompiledHighlightRule, PatternError};
use crate::rule_color::{HighlightPalette, RuleColor, ThemeColorToken, parse_hex_hsla, parse_rule_color};
use crate::state::{AppState, Changed};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Colorize as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Entity, Hsla, IntoElement, SharedString, Window, div, px};
use std::sync::Arc;
use tracing::info;
use watch_tower_config::{HighlightRuleConfig, HighlightScope, MatchOptions, next_highlight_rule_number};
use watch_tower_localization::translate;

/// Opacities offered for theme-colored row tints, in percent.
const TINT_OPACITIES: [u8; 6] = [5, 8, 10, 15, 20, 30];
/// Tint opacity used when a theme color is first picked as a background.
const DEFAULT_TINT_OPACITY: u8 = 10;
/// Indent of a rule's preview and details, past the disclosure and switch.
const DETAIL_INDENT: gpui_kit::Pixels = px(64.0);
/// Width of a rule's name field.
const NAME_WIDTH: gpui_kit::Pixels = px(150.0);

/// What a rule color is set to, as the editor offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorChoice {
    None,
    /// A theme color, with its opacity in percent.
    Theme(ThemeColorToken, u8),
    /// A fixed hex color, or text that isn't a valid color.
    Custom,
}

impl ColorChoice {
    #[must_use]
    pub fn of(value: Option<&str>) -> Self {
        let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Self::None;
        };
        match parse_rule_color(value) {
            Some(RuleColor::Theme { token, percent }) => Self::Theme(token, percent),
            _ => Self::Custom,
        }
    }
}

/// The stored form of a theme color: `theme:danger`, or `theme:danger/10`
/// below full opacity.
#[must_use]
pub fn theme_color_value(token: ThemeColorToken, percent: u8) -> String {
    if percent >= 100 {
        format!("theme:{}", token.name())
    } else {
        format!("theme:{}/{percent}", token.name())
    }
}

/// What a rule's row shows besides its fields: a line styled by the rule,
/// and why its pattern can't be used, if it can't. The rule is compiled as
/// if it were on, so a rule that is off still shows both.
struct RulePreview {
    line: String,
    /// The rule alone, compiled; empty when its pattern is invalid.
    rules: Arc<[CompiledHighlightRule]>,
    error: Option<String>,
}

impl RulePreview {
    fn of(rule: &HighlightRuleConfig) -> Self {
        let compiled = CompiledHighlightRule::compile(HighlightRuleConfig {
            enabled: true,
            ..rule.clone()
        });
        let error = compiled.as_ref().err().map(PatternError::message);
        let compiled = compiled.ok();
        Self {
            line: preview_line(rule, compiled.as_ref()),
            rules: compiled.into_iter().collect(),
            error,
        }
    }
}

/// A log line to preview `rule` on: the first sample line its compiled form
/// matches, or, for plain text, a sample line containing it.
fn preview_line(rule: &HighlightRuleConfig, compiled: Option<&CompiledHighlightRule>) -> String {
    if let Some(line) = compiled.and_then(|compiled| PREVIEW_SAMPLES.iter().find(|line| compiled.matches(line))) {
        return (*line).to_owned();
    }
    if !rule.match_options.is_regex && !rule.pattern.trim().is_empty() {
        return format!(
            "2026-12-04T09:00:31Z INFO  [app] {} id=42",
            rule.pattern.trim()
        );
    }
    PREVIEW_SAMPLES[0].to_owned()
}

/// Moves the rule at `ix` one place up or down. Returns false if it can't move.
pub const fn move_rule(rules: &mut [HighlightRuleConfig], ix: usize, up: bool) -> bool {
    let other = if up { ix.checked_sub(1) } else { Some(ix + 1) };
    match other {
        Some(other) if other < rules.len() && ix < rules.len() => {
            rules.swap(ix, other);
            true
        }
        _ => false,
    }
}

/// The color shown in the color picker: only fixed hex colors have one.
fn fixed_color(value: &str) -> Option<Hsla> {
    match parse_rule_color(value)? {
        RuleColor::Fixed(color) => Some(color),
        RuleColor::Theme { .. } => None,
    }
}

fn token_label(token: ThemeColorToken) -> String {
    match token {
        ThemeColorToken::Danger => translate!("settings-color-danger"),
        ThemeColorToken::Warning => translate!("settings-color-warning"),
        ThemeColorToken::Info => translate!("settings-color-info"),
        ThemeColorToken::Success => translate!("settings-color-success"),
        ThemeColorToken::Primary => translate!("settings-color-primary"),
        ThemeColorToken::Foreground | ThemeColorToken::Muted => translate!("settings-color-muted"),
    }
}

fn rules(cx: &App) -> Vec<HighlightRuleConfig> {
    AppState::config(cx).highlight_rules.clone()
}

/// Changes the rule with `rule_id` and saves the rules if anything changed.
fn update_rule(rule_id: &str, cx: &mut App, change: impl FnOnce(&mut HighlightRuleConfig)) {
    let mut all = rules(cx);
    if let Some(rule) = all.iter_mut().find(|r| r.id == rule_id) {
        let before = rule.clone();
        change(rule);
        if *rule != before {
            AppState::update(cx, Changed::HIGHLIGHT, |config| {
                config.highlight_rules = all;
            });
        }
    }
}

fn set_color(rule_id: &str, foreground: bool, value: Option<String>, cx: &mut App) {
    update_rule(rule_id, cx, |rule| {
        if foreground {
            rule.foreground = value;
        } else {
            rule.background = value;
        }
    });
}

fn value_of(rule_id: &str, foreground: bool, cx: &App) -> Option<String> {
    rules(cx)
        .into_iter()
        .find(|r| r.id == rule_id)
        .and_then(|r| {
            if foreground {
                r.foreground
            } else {
                r.background
            }
        })
}

struct RuleInputHolder {
    input: Entity<InputState>,
    _subscription: gpui_kit::Subscription,
}

struct RuleColorHolder {
    input: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    _subscriptions: Vec<gpui_kit::Subscription>,
}

#[derive(Debug)]
pub struct HighlightRulesEditor;

impl HighlightRulesEditor {
    pub fn render_rules_list(window: &mut Window, cx: &mut App) -> impl IntoElement {
        let all = rules(cx);
        let total = all.len();
        let rows: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(ix, rule)| Self::render_rule(ix, rule, total, window, cx))
            .collect();

        v_flex()
            .w_full()
            .gap_3()
            .child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .children(rows),
            )
            .child(
                h_flex().w_full().justify_start().child(
                    Button::new("add-highlight-rule")
                        .small()
                        .outline()
                        .label(translate!("settings-add-rule"))
                        .on_click(|_, _, cx| Self::add_rule(cx)),
                ),
            )
    }

    fn add_rule(cx: &mut App) {
        let mut all = rules(cx);
        let number = next_highlight_rule_number(&all);
        let id = format!("rule-{number}");
        let name = translate!("settings-new-rule-name", { "number" => number });
        info!(rule_id = %id, rule_name = %name, "Adding new highlight rule");
        all.push(HighlightRuleConfig {
            id,
            name,
            name_key: None,
            pattern: translate!("settings-new-rule-pattern"),
            match_options: MatchOptions {
                is_regex: false,
                case_sensitive: false,
            },
            enabled: true,
            foreground: Some("theme:info".to_string()),
            background: Some("theme:info/8".to_string()),
            bold: false,
            scope: HighlightScope::Row,
        });
        AppState::update(cx, Changed::HIGHLIGHT, |config| {
            config.highlight_rules = all;
        });
    }

    /// Deletes a rule and offers to undo it from a notification.
    fn delete_rule(rule_id: &str, window: &mut Window, cx: &mut App) {
        let mut all = rules(cx);
        let Some(ix) = all.iter().position(|r| r.id == rule_id) else {
            return;
        };
        let removed = all.remove(ix);
        info!(rule_id = %removed.id, "Deleting highlight rule");
        AppState::update(cx, Changed::HIGHLIGHT, |config| {
            config.highlight_rules = all;
        });
        let message = translate!("settings-rule-deleted", { "name" => removed.display_name() });
        window.push_notification(
            Notification::new()
                .message(message)
                .placement(gpui_kit::Anchor::BottomRight)
                .action(move |_, _, cx| {
                    let removed = removed.clone();
                    Button::new("undo-delete-rule")
                        .small()
                        .outline()
                        .label(translate!("settings-rule-undo"))
                        .on_click(cx.listener(move |notification, _, window, cx| {
                            let mut all = rules(cx);
                            if !all.iter().any(|r| r.id == removed.id) {
                                info!(rule_id = %removed.id, "Restoring deleted highlight rule");
                                all.insert(ix.min(all.len()), removed.clone());
                                AppState::update(cx, Changed::HIGHLIGHT, |config| {
                                    config.highlight_rules = all;
                                });
                            }
                            notification.dismiss(window, cx);
                        }))
                }),
            cx,
        );
    }

    fn move_by_id(rule_id: &str, up: bool, cx: &mut App) {
        let mut all = rules(cx);
        if let Some(ix) = all.iter().position(|r| r.id == rule_id)
            && move_rule(&mut all, ix, up)
        {
            AppState::update(cx, Changed::HIGHLIGHT, |config| {
                config.highlight_rules = all;
            });
        }
    }

    fn text_holder(
        rule: &HighlightRuleConfig,
        field: &'static str,
        value: &str,
        placeholder: String,
        apply: fn(&mut HighlightRuleConfig, String),
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<RuleInputHolder> {
        let holder = window.use_keyed_state(
            SharedString::from(format!("highlight-rule-{field}-{}", rule.id)),
            cx,
            {
                let rule_id = rule.id.clone();
                let value = SharedString::from(value.to_string());
                move |window, cx| {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(value)
                            .placeholder(placeholder)
                    });
                    let subscription = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            let new_value = input.read(cx).value().to_string();
                            update_rule(&rule_id, cx, |rule| apply(rule, new_value));
                        }
                    });
                    RuleInputHolder {
                        input,
                        _subscription: subscription,
                    }
                }
            },
        );
        holder.update(cx, |holder, cx| {
            if holder.input.read(cx).value() != value {
                holder.input.update(cx, |input, cx| {
                    input.set_value(value.to_string(), window, cx);
                });
            }
        });
        holder
    }

    fn color_holder(
        rule: &HighlightRuleConfig,
        foreground: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<RuleColorHolder> {
        let field = if foreground {
            "foreground"
        } else {
            "background"
        };
        let value = if foreground {
            rule.foreground.clone()
        } else {
            rule.background.clone()
        }
        .unwrap_or_default();
        let holder = window.use_keyed_state(
            SharedString::from(format!("highlight-rule-{field}-{}", rule.id)),
            cx,
            {
                let rule_id = rule.id.clone();
                let value = SharedString::from(value.clone());
                move |window, cx| {
                    let initial = fixed_color(&value);
                    let picker = cx.new(|cx| {
                        let state = ColorPickerState::new(window, cx);
                        if let Some(color) = initial {
                            state.default_value(color)
                        } else {
                            state
                        }
                    });
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(value)
                            .placeholder("#RRGGBB")
                    });
                    let input_picker = picker.clone();
                    let input_rule_id = rule_id.clone();
                    let input_subscription = cx.subscribe_in(
                        &input,
                        window,
                        move |_, input, event: &InputEvent, window, cx| {
                            if matches!(event, InputEvent::Change) {
                                let value = input.read(cx).value().trim().to_string();
                                if let Some(color) = parse_hex_hsla(&value) {
                                    input_picker.update(cx, |picker, cx| picker.set_value(color, window, cx));
                                    set_color(&input_rule_id, foreground, Some(value), cx);
                                }
                                cx.refresh_windows();
                            }
                        },
                    );
                    let picker_input = input.clone();
                    let picker_subscription = cx.subscribe_in(
                        &picker,
                        window,
                        move |_, _, event: &ColorPickerEvent, window, cx| {
                            let ColorPickerEvent::Change(color) = event;
                            if let Some(color) = color {
                                let value = color.to_hex();
                                picker_input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                                set_color(&rule_id, foreground, Some(value), cx);
                                cx.refresh_windows();
                            }
                        },
                    );
                    RuleColorHolder {
                        input,
                        picker,
                        _subscriptions: vec![input_subscription, picker_subscription],
                    }
                }
            },
        );
        // Keep the field and picker in step when a swatch changes the color.
        holder.update(cx, |holder, cx| {
            if let Some(color) = fixed_color(&value)
                && holder.input.read(cx).value().trim() != value
            {
                holder
                    .input
                    .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                holder
                    .picker
                    .update(cx, |picker, cx| picker.set_value(color, window, cx));
            }
        });
        holder
    }

    /// The button that shows or hides a rule's details.
    fn render_disclosure(ix: usize, expanded: Entity<bool>, is_expanded: bool) -> Button {
        Button::new(("rule-disclosure", ix))
            .xsmall()
            .ghost()
            .icon(if is_expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .aria_expanded(is_expanded)
            .accessibility_label(translate!("settings-rule-details"))
            .tooltip(translate!("settings-rule-details"))
            .on_click(move |_, window, cx| {
                expanded.update(cx, |open, cx| {
                    *open = !*open;
                    cx.notify();
                });
                window.refresh();
            })
    }

    /// The regex and case-sensitivity toggles of a rule's pattern.
    fn render_match_toggles(ix: usize, rule: &HighlightRuleConfig, mono: SharedString, cx: &App) -> Div {
        let id = rule.id.clone();
        h_flex()
            .gap_2()
            .items_center()
            .child(
                toggle_button(
                    Button::new(("rule-regex", ix)),
                    rule.match_options.is_regex,
                    cx,
                )
                .label(translate!("toggle-regex-label"))
                .font_family(mono)
                .text_size(px(12.0))
                .accessibility_label(translate!("settings-toggle-regex"))
                .tooltip(translate!("settings-toggle-regex"))
                .on_click({
                    let id = id.clone();
                    move |_, _, cx| {
                        update_rule(&id, cx, |rule| {
                            rule.match_options.is_regex = !rule.match_options.is_regex;
                        });
                    }
                }),
            )
            .child(
                toggle_button(
                    Button::new(("rule-case", ix)),
                    rule.match_options.case_sensitive,
                    cx,
                )
                .icon(IconName::CaseSensitive)
                .accessibility_label(translate!("settings-toggle-case"))
                .tooltip(translate!("settings-toggle-case"))
                .on_click(move |_, _, cx| {
                    update_rule(&id, cx, |rule| {
                        rule.match_options.case_sensitive = !rule.match_options.case_sensitive;
                    });
                }),
            )
    }

    /// The menu that moves or deletes a rule.
    fn render_rule_menu(ix: usize, id: String, total: usize) -> impl IntoElement {
        Button::new(("rule-menu", ix))
            .xsmall()
            .ghost()
            .icon(IconName::Ellipsis)
            .accessibility_label(translate!("settings-rule-more"))
            .tooltip(translate!("settings-rule-more"))
            .dropdown_menu(move |menu, _, _| {
                let up_id = id.clone();
                let down_id = id.clone();
                let delete_id = id.clone();
                menu.item(
                    PopupMenuItem::new(translate!("settings-move-up"))
                        .disabled(ix == 0)
                        .on_click(move |_, _, cx| Self::move_by_id(&up_id, true, cx)),
                )
                .item(
                    PopupMenuItem::new(translate!("settings-move-down"))
                        .disabled(ix + 1 >= total)
                        .on_click(move |_, _, cx| Self::move_by_id(&down_id, false, cx)),
                )
                .separator()
                .item(
                    PopupMenuItem::new(translate!("delete"))
                        .danger()
                        .on_click(move |_, window, cx| Self::delete_rule(&delete_id, window, cx)),
                )
            })
    }

    fn render_rule(
        ix: usize,
        rule: &HighlightRuleConfig,
        total: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let expanded = window.use_keyed_state(
            SharedString::from(format!("highlight-rule-expanded-{}", rule.id)),
            cx,
            |_, _| false,
        );
        let is_expanded = *expanded.read(cx);
        let name = Self::text_holder(
            rule,
            "name",
            &rule.display_name(),
            translate!("settings-rule-name"),
            HighlightRuleConfig::rename,
            window,
            cx,
        );
        let pattern = Self::text_holder(
            rule,
            "pattern",
            &rule.pattern,
            translate!("settings-rule-pattern"),
            |rule, value| rule.pattern = value,
            window,
            cx,
        );
        let RulePreview {
            line: preview,
            rules: preview_rules,
            error,
        } = RulePreview::of(rule);
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let border = theme.border;
        let danger = theme.danger;
        let id = rule.id.clone();

        let header = h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(Self::render_disclosure(ix, expanded, is_expanded))
            .child(
                Switch::new(("rule-enabled", ix))
                    .checked(rule.enabled)
                    .accessibility_label(rule.display_name())
                    .on_click({
                        let id = id.clone();
                        move |checked, _, cx| {
                            let checked = *checked;
                            update_rule(&id, cx, |rule| rule.enabled = checked);
                        }
                    }),
            )
            .child(
                div()
                    .w(NAME_WIDTH)
                    .flex_shrink_0()
                    .child(Input::new(&name.read(cx).input).small()),
            )
            .child(
                div().flex_1().min_w(px(120.0)).child(
                    Input::new(&pattern.read(cx).input)
                        .small()
                        .font_family(mono.clone())
                        .when(error.is_some(), |input| input.border_color(danger)),
                ),
            )
            .child(Self::render_match_toggles(ix, rule, mono, cx))
            .child(Self::render_rule_menu(ix, id, total));

        v_flex()
            .id(("rule-row", ix))
            .w_full()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(border)
            .child(header)
            .when_some(error, |row, error| {
                row.child(
                    div()
                        .pl(DETAIL_INDENT)
                        .text_xs()
                        .text_color(danger)
                        .child(translate!("settings-rule-pattern-invalid", { "message" => error })),
                )
            })
            .child(
                div()
                    .id(("rule-preview", ix))
                    .pl(DETAIL_INDENT)
                    // The preview is styled by this rule alone; a rule that is
                    // off is dimmed.
                    .when(!rule.enabled, |preview| preview.opacity(0.5))
                    .child(render_preview(&[&preview], preview_rules, window, cx)),
            )
            .when(is_expanded, |row| {
                row.child(Self::render_details(ix, rule, window, cx))
            })
            .into_any_element()
    }

    fn render_details(ix: usize, rule: &HighlightRuleConfig, window: &mut Window, cx: &mut App) -> AnyElement {
        let id = rule.id.clone();
        let matched_only = rule.scope == HighlightScope::Match;
        let text = Self::render_color_choices(ix, rule, true, window, cx);
        let background = Self::render_color_choices(ix, rule, false, window, cx);
        let style = h_flex()
            .gap_1()
            .flex_wrap()
            .items_center()
            .child(
                toggle_button(Button::new(("rule-scope-row", ix)), !matched_only, cx)
                    .label(translate!("settings-rule-style-row"))
                    .on_click({
                        let id = id.clone();
                        move |_, _, cx| update_rule(&id, cx, |rule| rule.scope = HighlightScope::Row)
                    }),
            )
            .child(
                toggle_button(Button::new(("rule-scope-match", ix)), matched_only, cx)
                    .label(translate!("settings-rule-style-match"))
                    .on_click({
                        let id = id.clone();
                        move |_, _, cx| update_rule(&id, cx, |rule| rule.scope = HighlightScope::Match)
                    }),
            )
            .child(div().w(px(8.0)))
            .child(
                toggle_button(Button::new(("rule-bold", ix)), rule.bold, cx)
                    .label(translate!("toggle-bold-label"))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .accessibility_label(translate!("settings-toggle-bold"))
                    .tooltip(translate!("settings-toggle-bold"))
                    .on_click(move |_, _, cx| update_rule(&id, cx, |rule| rule.bold = !rule.bold)),
            )
            .into_any_element();
        v_flex()
            .pl(DETAIL_INDENT)
            .pt_1()
            .gap_2()
            .child(Self::detail_row(
                translate!("settings-rule-foreground"),
                text,
                cx,
            ))
            .child(Self::detail_row(
                translate!("settings-rule-background"),
                background,
                cx,
            ))
            .child(Self::detail_row(
                translate!("settings-rule-style"),
                style,
                cx,
            ))
            .into_any_element()
    }

    fn detail_row(label: String, control: AnyElement, cx: &App) -> AnyElement {
        h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(
                div()
                    .w(px(120.0))
                    .flex_shrink_0()
                    .pt_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(control))
            .into_any_element()
    }

    /// None, the theme colors as swatches, and Custom; with a theme
    /// background also its opacity, and with Custom a picker and hex field.
    fn render_color_choices(
        ix: usize,
        rule: &HighlightRuleConfig,
        foreground: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let field = if foreground { "fg" } else { "bg" };
        let value = if foreground {
            rule.foreground.clone()
        } else {
            rule.background.clone()
        };
        let choice = ColorChoice::of(value.as_deref());
        let palette = HighlightPalette::from_theme(cx.theme());
        let id = rule.id.clone();
        let current_opacity = match choice {
            ColorChoice::Theme(_, percent) => percent,
            _ if foreground => 100,
            _ => DEFAULT_TINT_OPACITY,
        };
        let chip_id = |name: &str| SharedString::from(format!("rule-{field}-{name}-{ix}"));

        let mut chips = h_flex().gap_1().flex_wrap().items_center().child(
            toggle_button(
                Button::new(chip_id("none")),
                choice == ColorChoice::None,
                cx,
            )
            .label(translate!("settings-rule-color-none"))
            .on_click({
                let id = id.clone();
                move |_, _, cx| set_color(&id, foreground, None, cx)
            }),
        );
        for token in ThemeColorToken::CHOICES {
            let selected = matches!(choice, ColorChoice::Theme(t, _) if t == token);
            let swatch = palette.resolve(RuleColor::Theme {
                token,
                percent: 100,
            });
            let label = token_label(token);
            let id = id.clone();
            chips = chips.child(
                toggle_button(Button::new(chip_id(token.name())), selected, cx)
                    .child(div().size(px(12.0)).rounded_sm().bg(swatch))
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(move |_, _, cx| {
                        let percent = if foreground {
                            100
                        } else {
                            current_opacity.min(99)
                        };
                        set_color(&id, foreground, Some(theme_color_value(token, percent)), cx);
                    }),
            );
        }
        let resolved = value
            .as_deref()
            .and_then(parse_rule_color)
            .map(|color| palette.resolve(color));
        chips = chips.child(
            toggle_button(
                Button::new(chip_id("custom")),
                choice == ColorChoice::Custom,
                cx,
            )
            .label(translate!("settings-rule-color-custom"))
            .on_click({
                let id = id.clone();
                move |_, _, cx| {
                    if ColorChoice::of(value_of(&id, foreground, cx).as_deref()) != ColorChoice::Custom {
                        let color = resolved.unwrap_or(palette.primary);
                        set_color(&id, foreground, Some(color.to_hex()), cx);
                    }
                }
            }),
        );

        v_flex()
            .gap_2()
            .child(chips)
            .when_some(
                match choice {
                    ColorChoice::Theme(token, percent) if !foreground => Some((token, percent)),
                    _ => None,
                },
                |column, (token, percent)| column.child(Self::render_opacity_choices(ix, &id, token, percent, cx)),
            )
            .when(choice == ColorChoice::Custom, |column| {
                let invalid = value
                    .as_deref()
                    .is_some_and(|v| parse_rule_color(v).is_none());
                column.child(Self::render_custom_color(
                    rule, foreground, invalid, window, cx,
                ))
            })
            .into_any_element()
    }

    /// The opacity choices of a theme background color.
    fn render_opacity_choices(ix: usize, id: &str, token: ThemeColorToken, percent: u8, cx: &App) -> Div {
        let mut opacities = h_flex().gap_1().flex_wrap().items_center().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .mr_1()
                .child(translate!("settings-rule-opacity")),
        );
        for option in TINT_OPACITIES {
            let id = id.to_string();
            opacities = opacities.child(
                toggle_button(
                    Button::new(SharedString::from(format!("rule-bg-opacity-{option}-{ix}"))),
                    option == percent,
                    cx,
                )
                .label(format!("{option}%"))
                .on_click(move |_, _, cx| {
                    set_color(&id, false, Some(theme_color_value(token, option)), cx);
                }),
            );
        }
        opacities
    }

    /// The picker and hex field of a custom color, with a note when the value is invalid.
    fn render_custom_color(
        rule: &HighlightRuleConfig,
        foreground: bool,
        invalid: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let holder = Self::color_holder(rule, foreground, window, cx);
        let input = holder.read(cx).input.clone();
        let picker = holder.read(cx).picker.clone();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        ColorPicker::new(&picker)
                            .accessibility_label(if foreground {
                                translate!("settings-rule-foreground")
                            } else {
                                translate!("settings-rule-background")
                            })
                            .small(),
                    )
                    .child(div().w(px(140.0)).child(Input::new(&input).small())),
            )
            .when(invalid, |column| {
                column.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(translate!("settings-rule-color-invalid")),
                )
            })
    }
}

impl SettingsView {
    pub(super) fn highlighting_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingPage {
        SettingPage::new(translate!("settings-highlighting"))
            .header_style(&page_header_style())
            .group(
                SettingGroup::new()
                    .title(translate!("settings-highlight-rules"))
                    .description(translate!("settings-highlight-description"))
                    .item(
                        SettingItem::render(|_opts, window, cx| {
                            HighlightRulesEditor::render_rules_list(window, cx).into_any_element()
                        })
                        .keywords(keywords(vec![
                            translate!("settings-highlighting"),
                            translate!("settings-highlight-rules"),
                            translate!("settings-highlight-description"),
                            translate!("settings-rule-pattern"),
                            translate!("settings-rule-foreground"),
                            translate!("settings-rule-background"),
                        ])),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use watch_tower_config::default_highlight_rules;

    fn rule(pattern: &str, is_regex: bool) -> HighlightRuleConfig {
        HighlightRuleConfig {
            id: "rule-1".to_string(),
            name: "Rule".to_string(),
            name_key: None,
            pattern: pattern.to_string(),
            match_options: MatchOptions {
                is_regex,
                case_sensitive: false,
            },
            enabled: false,
            foreground: None,
            background: None,
            bold: false,
            scope: HighlightScope::Row,
        }
    }

    #[test]
    fn colors_are_offered_as_none_theme_or_custom() {
        assert_eq!(ColorChoice::of(None), ColorChoice::None);
        assert_eq!(ColorChoice::of(Some("  ")), ColorChoice::None);
        assert_eq!(
            ColorChoice::of(Some("theme:danger/10")),
            ColorChoice::Theme(ThemeColorToken::Danger, 10)
        );
        assert_eq!(
            ColorChoice::of(Some("theme:warning")),
            ColorChoice::Theme(ThemeColorToken::Warning, 100)
        );
        assert_eq!(ColorChoice::of(Some("#FFD700")), ColorChoice::Custom);
        assert_eq!(ColorChoice::of(Some("nonsense")), ColorChoice::Custom);
    }

    #[test]
    fn theme_colors_round_trip_through_their_stored_form() {
        for token in ThemeColorToken::CHOICES {
            for percent in [5, 10, 30, 100] {
                let value = theme_color_value(token, percent);
                assert_eq!(
                    ColorChoice::of(Some(&value)),
                    ColorChoice::Theme(token, percent)
                );
            }
        }
        assert_eq!(
            theme_color_value(ThemeColorToken::Danger, 100),
            "theme:danger"
        );
        assert_eq!(theme_color_value(ThemeColorToken::Info, 8), "theme:info/8");
    }

    #[test]
    fn preview_uses_a_matching_sample_line() {
        let defaults = default_highlight_rules();
        assert!(RulePreview::of(&defaults[0]).line.contains("ERROR"));
        assert!(RulePreview::of(&defaults[1]).line.contains("WARN"));
        // Plain text that no sample contains is shown in a sample line.
        assert!(
            RulePreview::of(&rule("checkout", false))
                .line
                .contains("checkout")
        );
        // A regex that matches nothing falls back to the first sample.
        assert_eq!(
            RulePreview::of(&rule("^zzz$", true)).line,
            PREVIEW_SAMPLES[0]
        );
        // So does an invalid one.
        assert_eq!(
            RulePreview::of(&rule("(ERROR", true)).line,
            PREVIEW_SAMPLES[0]
        );
    }

    #[rstest]
    #[case::unclosed_group("level=(ERROR", true, true)]
    #[case::plain_text_is_literal("level=(ERROR", false, false)]
    #[case::valid_regex("ERROR|WARN", true, false)]
    fn invalid_patterns_are_reported_even_for_disabled_rules(
        #[case] pattern: &str,
        #[case] is_regex: bool,
        #[case] invalid: bool,
    ) {
        // `rule` makes rules that are off.
        let preview = RulePreview::of(&rule(pattern, is_regex));
        assert_eq!(preview.error.is_some(), invalid);
        assert_eq!(preview.rules.is_empty(), invalid);
    }

    #[test]
    fn rules_move_up_and_down_within_bounds() {
        let mut list = vec![rule("a", false), rule("b", false), rule("c", false)];
        assert!(!move_rule(&mut list, 0, true));
        assert!(move_rule(&mut list, 0, false));
        assert_eq!(list[1].pattern, "a");
        assert!(move_rule(&mut list, 2, true));
        assert_eq!(list[1].pattern, "c");
        assert!(!move_rule(&mut list, 2, false));
    }
}
