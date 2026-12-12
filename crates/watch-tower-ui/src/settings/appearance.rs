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

use super::choice::{FontSize, TabWidth};
use super::menu_button::MenuButton;
use super::widgets::{
    PREVIEW_AFTER, PREVIEW_BEFORE, PREVIEW_FORMATTED, PREVIEW_SAMPLE, PREVIEW_WARNING, SettingDef, choice_item,
    choice_menu, choice_row, render_log_view_choice, render_preview, setting_row, switch_row,
};
use super::{SettingsView, page_header_style};
use crate::state::{AppState, Changed};
use crate::style::{CONTROL_WIDTH, installed_font_families, match_installed_font};
use crate::theme;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, Entity, IntoElement, SharedString, Window, div};
use watch_tower_config::{AnsiMode, MAX_CONTENT_FONT_SIZE, MIN_CONTENT_FONT_SIZE, RowDensity, ThemeSource};
use watch_tower_localization::translate;

const THEME_SOURCE: SettingDef = SettingDef::new("settings-theme-source", "settings-theme-source-description");
const SHOW_WHITESPACE: SettingDef = SettingDef::new(
    "settings-show-whitespace",
    "settings-show-whitespace-description",
);
const CONTENT_FONT_SIZE: SettingDef = SettingDef::new(
    "settings-content-font-size",
    "settings-content-font-size-description",
);
const ROW_DENSITY: SettingDef = SettingDef::new("settings-row-density", "settings-row-density-description");
const TAB_WIDTH: SettingDef = SettingDef::new("settings-tab-width", "settings-tab-width-description");
const ANSI: SettingDef = SettingDef::new("settings-ansi", "settings-ansi-description");

struct FontInputHolder {
    input: Entity<InputState>,
    _subscription: gpui_kit::Subscription,
}

#[derive(Clone, Copy)]
enum ThemeSelection {
    Fixed,
    Light,
    Dark,
}

impl SettingsView {
    pub(super) fn appearance_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, cx: &App) -> SettingPage {
        let theme_item = |selection: ThemeSelection, title: String, description: String| {
            SettingItem::render(move |_opts, _window, cx| Self::render_theme_item(cx, selection)).keywords(keywords(
                vec![
                    translate!("settings-appearance"),
                    translate!("settings-theme"),
                    title,
                    description,
                ],
            ))
        };
        let themes = SettingGroup::new()
            .title(translate!("settings-theme"))
            .item(
                SettingItem::render(|_, _, cx| Self::render_theme_source_item(cx)).keywords(keywords(
                    THEME_SOURCE.terms(&[translate!("settings-appearance"), translate!("settings-theme")]),
                )),
            );
        let themes = match theme::desktop::theme_source(cx) {
            ThemeSource::Desktop => themes,
            ThemeSource::System => themes
                .item(theme_item(
                    ThemeSelection::Light,
                    translate!("settings-light-theme"),
                    translate!("settings-light-theme-description"),
                ))
                .item(theme_item(
                    ThemeSelection::Dark,
                    translate!("settings-dark-theme"),
                    translate!("settings-dark-theme-description"),
                )),
            ThemeSource::Fixed => themes.item(theme_item(
                ThemeSelection::Fixed,
                translate!("settings-color-theme"),
                translate!("settings-color-theme-description"),
            )),
        };
        SettingPage::new(translate!("settings-appearance"))
            .header_style(&page_header_style())
            .group(themes)
            .group(Self::log_text_group(keywords))
    }

    fn render_theme_source_item(cx: &App) -> AnyElement {
        let mut options = vec![ThemeSource::System, ThemeSource::Fixed];
        if theme::desktop::is_available() {
            options.insert(0, ThemeSource::Desktop);
        }
        choice_row(
            cx,
            "theme-source",
            THEME_SOURCE.title(),
            THEME_SOURCE.description(),
            theme::desktop::theme_source(cx),
            options,
            |mode, _, cx| {
                AppState::update(cx, Changed::THEME, |config| {
                    config.appearance.theme.mode = mode;
                });
            },
        )
    }

    fn render_theme_item(cx: &App, selection: ThemeSelection) -> AnyElement {
        let theme_options = theme::available_themes(cx);
        let appearance = &AppState::config(cx).appearance.theme;
        let (id, title, description, current_theme) = match selection {
            ThemeSelection::Fixed => (
                "theme-fixed-dropdown-btn",
                translate!("settings-color-theme"),
                translate!("settings-color-theme-description"),
                appearance.theme.clone(),
            ),
            ThemeSelection::Light => (
                "theme-light-dropdown-btn",
                translate!("settings-light-theme"),
                translate!("settings-light-theme-description"),
                appearance.light_theme.clone(),
            ),
            ThemeSelection::Dark => (
                "theme-dark-dropdown-btn",
                translate!("settings-dark-theme"),
                translate!("settings-dark-theme-description"),
                appearance.dark_theme.clone(),
            ),
        };
        let current_label = theme_options
            .iter()
            .find(|option| option.name.as_str() == current_theme.as_str())
            .map_or_else(
                || current_theme.clone().into(),
                |option| option.label.clone(),
            );

        setting_row(
            cx,
            title.clone(),
            description,
            MenuButton::new(
                Button::new(id)
                    .w(CONTROL_WIDTH)
                    .accessibility_label(format!("{title}: {current_label}"))
                    .label(current_label)
                    .dropdown_caret(true)
                    .outline(),
                Anchor::TopRight,
                move |menu, _, _| {
                    let menu = theme_options.iter().fold(menu, |menu, option| {
                        let checked = option.name.as_str() == current_theme.as_str();
                        let value = option.name.clone();
                        menu.item(
                            choice_item(option.label.clone(), checked).on_click(move |_, _, cx| {
                                AppState::update(cx, Changed::THEME, |config| {
                                    let theme = &mut config.appearance.theme;
                                    let field = match selection {
                                        ThemeSelection::Fixed => &mut theme.theme,
                                        ThemeSelection::Light => &mut theme.light_theme,
                                        ThemeSelection::Dark => &mut theme.dark_theme,
                                    };
                                    *field = value.to_string();
                                });
                            }),
                        )
                    });
                    choice_menu(menu)
                },
            ),
        )
    }

    fn tab_width_item() -> SettingItem {
        SettingItem::render(|_, _, cx| {
            let current = AppState::log_view(cx).tab_width;
            let mut options = vec![2, 4, 8];
            if !options.contains(&current) {
                options.push(current);
                options.sort_unstable();
            }
            render_log_view_choice(
                cx,
                "tab-width",
                &TAB_WIDTH,
                TabWidth(current),
                options.into_iter().map(TabWidth).collect(),
                |log_view, width| log_view.tab_width = width.0,
            )
        })
    }

    fn show_whitespace_item() -> SettingItem {
        SettingItem::render(|_, _, cx| {
            switch_row(
                cx,
                "switch-show-whitespace",
                &SHOW_WHITESPACE,
                AppState::log_view(cx).show_whitespace,
                |checked, cx| {
                    AppState::update(cx, Changed::empty(), |config| {
                        config.log_view.show_whitespace = checked;
                    });
                },
            )
        })
    }

    fn preview_item() -> SettingItem {
        SettingItem::render(|_, window, cx| {
            let lines = [
                PREVIEW_BEFORE,
                PREVIEW_SAMPLE,
                PREVIEW_WARNING,
                PREVIEW_AFTER,
                PREVIEW_FORMATTED,
            ];
            v_flex()
                .w_full()
                .gap_1()
                .child(Label::new(translate!("settings-preview")).text_sm())
                .child(render_preview(
                    &lines,
                    AppState::highlight_rules(cx),
                    window,
                    cx,
                ))
                .into_any_element()
        })
    }

    fn log_text_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingGroup {
        let terms = |title: String, description: String| {
            keywords(vec![
                translate!("settings-appearance"),
                translate!("settings-log-text"),
                title,
                description,
            ])
        };
        SettingGroup::new()
            .title(translate!("settings-log-text"))
            .item(
                SettingItem::render(|_, window, cx| Self::render_content_font_item(window, cx)).keywords(terms(
                    translate!("settings-content-font"),
                    translate!("settings-content-font-description", { "fallback" => String::new() }),
                )),
            )
            .item(
                SettingItem::render(|_, _, cx| {
                    render_log_view_choice(
                        cx,
                        "content-font-size",
                        &CONTENT_FONT_SIZE,
                        FontSize(AppState::log_view(cx).clamped_font_size()),
                        (MIN_CONTENT_FONT_SIZE..=MAX_CONTENT_FONT_SIZE)
                            .map(FontSize)
                            .collect(),
                        |log_view, size| log_view.font_size = size.0,
                    )
                })
                .keywords(terms(
                    CONTENT_FONT_SIZE.title(),
                    CONTENT_FONT_SIZE.description(),
                )),
            )
            .item(
                SettingItem::render(|_, _, cx| {
                    render_log_view_choice(
                        cx,
                        "row-density",
                        &ROW_DENSITY,
                        AppState::log_view(cx).row_density,
                        vec![RowDensity::Compact, RowDensity::Normal, RowDensity::Relaxed],
                        |log_view, density| log_view.row_density = density,
                    )
                })
                .keywords(terms(ROW_DENSITY.title(), ROW_DENSITY.description())),
            )
            .item(Self::tab_width_item().keywords(terms(TAB_WIDTH.title(), TAB_WIDTH.description())))
            .item(
                SettingItem::render(|_, _, cx| {
                    render_log_view_choice(
                        cx,
                        "ansi-mode",
                        &ANSI,
                        AppState::log_view(cx).ansi,
                        vec![AnsiMode::Render, AnsiMode::Strip],
                        |log_view, mode| log_view.ansi = mode,
                    )
                })
                .keywords(terms(ANSI.title(), ANSI.description())),
            )
            .item(Self::show_whitespace_item().keywords(terms(
                SHOW_WHITESPACE.title(),
                SHOW_WHITESPACE.description(),
            )))
            .item(Self::preview_item().keywords(terms(translate!("settings-preview"), String::new())))
    }

    fn render_content_font_item(window: &mut Window, cx: &mut App) -> AnyElement {
        let configured = AppState::log_view(cx)
            .font_family
            .clone()
            .unwrap_or_default();
        let default_font = cx.theme().mono_font_family.to_string();
        // A new default makes a new input, to show it as the placeholder.
        let key = SharedString::from(format!("content-font-input-{default_font}"));
        let holder = window.use_keyed_state(key, cx, {
            let configured = configured.clone();
            let default_font = default_font.clone();
            move |window, cx| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(configured)
                        .placeholder(default_font)
                });
                let subscription = cx.subscribe(&input, |_, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().trim().to_string();
                        AppState::update(cx, Changed::empty(), |config| {
                            config.log_view.font_family = (!value.is_empty()).then_some(value);
                        });
                    }
                });
                FontInputHolder {
                    input,
                    _subscription: subscription,
                }
            }
        });
        let missing =
            !configured.trim().is_empty() && match_installed_font(&configured, installed_font_families(cx)).is_none();
        let description = if missing {
            translate!("settings-content-font-missing", { "font" => configured.trim().to_string(), "fallback" => default_font })
        } else {
            translate!("settings-content-font-description", { "fallback" => default_font })
        };
        let input = holder.read(cx).input.clone();
        setting_row(
            cx,
            translate!("settings-content-font"),
            description,
            div()
                .w(CONTROL_WIDTH)
                .flex_shrink_0()
                .child(Input::new(&input)),
        )
    }
}
