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

use super::choice::TabWidth;
use super::number_stepper::NumberStepper;
use super::searchable_dropdown::SearchableDropdown;
use super::widgets::{
    PREVIEW_AFTER, PREVIEW_BEFORE, PREVIEW_FORMATTED, PREVIEW_SAMPLE, PREVIEW_WARNING, SettingDef, TitledGroup,
    choice_row, render_log_view_choice, render_preview, setting_row, switch_row,
};
use super::{SettingsView, page_header_style};
use crate::state::{AppState, Changed};
use crate::style::{installed_font_families, match_installed_font};
use crate::theme;
use gpui_kit::component::label::Label;
use gpui_kit::component::setting::{SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App};
use watch_tower_config::{AnsiMode, MAX_CONTENT_FONT_SIZE, MIN_CONTENT_FONT_SIZE, RowDensity, ThemeSource};
use watch_tower_localization::translate;

const THEME_SOURCE: SettingDef = SettingDef::titled("settings-theme-source");
const SHOW_WHITESPACE: SettingDef = SettingDef::new(
    "settings-show-whitespace",
    "settings-show-whitespace-description",
);
const CONTENT_FONT_SIZE: SettingDef = SettingDef::new(
    "settings-content-font-size",
    "settings-content-font-size-description",
);
const ROW_DENSITY: SettingDef = SettingDef::titled("settings-row-density");
const TAB_WIDTH: SettingDef = SettingDef::titled("settings-tab-width");
const ANSI: SettingDef = SettingDef::new("settings-ansi", "settings-ansi-description");

#[derive(Clone, Copy)]
enum ThemeSelection {
    Fixed,
    Light,
    Dark,
}

impl SettingsView {
    pub(super) fn appearance_page(
        keywords: &impl Fn(Vec<String>) -> Vec<&'static str>,
        flat: bool,
        cx: &App,
    ) -> SettingPage {
        let theme_item = |selection: ThemeSelection, title: String| {
            SettingItem::render(move |_opts, _window, cx| Self::render_theme_item(cx, selection)).keywords(keywords(
                vec![translate!("settings-appearance"), translate!("settings-theme"), title],
            ))
        };
        let themes = TitledGroup::new(translate!("settings-theme")).with_item(
            SettingItem::render(|_, _, cx| Self::render_theme_source_item(cx)).keywords(keywords(
                THEME_SOURCE.terms(&[translate!("settings-appearance"), translate!("settings-theme")]),
            )),
        );
        let themes = match theme::desktop::theme_source(cx) {
            ThemeSource::Desktop => themes,
            ThemeSource::System => themes
                .with_item(theme_item(
                    ThemeSelection::Light,
                    translate!("settings-light-theme"),
                ))
                .with_item(theme_item(
                    ThemeSelection::Dark,
                    translate!("settings-dark-theme"),
                )),
            ThemeSource::Fixed => themes.with_item(theme_item(
                ThemeSelection::Fixed,
                translate!("settings-color-theme"),
            )),
        };
        SettingPage::new(translate!("settings-appearance"))
            .header_style(&page_header_style())
            .group(themes.build(flat))
            .group(Self::log_text_group(keywords).build(flat))
    }

    fn render_theme_source_item(cx: &App) -> AnyElement {
        let mut options = vec![ThemeSource::System, ThemeSource::Fixed];
        if theme::desktop::is_available() {
            options.insert(0, ThemeSource::Desktop);
        }
        choice_row(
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
        let appearance = &AppState::config(cx).appearance.theme;
        let (id, title, current_theme) = match selection {
            ThemeSelection::Fixed => (
                "theme-fixed-dropdown-btn",
                translate!("settings-color-theme"),
                appearance.theme.clone(),
            ),
            ThemeSelection::Light => (
                "theme-light-dropdown-btn",
                translate!("settings-light-theme"),
                appearance.light_theme.clone(),
            ),
            ThemeSelection::Dark => (
                "theme-dark-dropdown-btn",
                translate!("settings-dark-theme"),
                appearance.dark_theme.clone(),
            ),
        };
        let options = theme::available_themes(cx)
            .into_iter()
            .map(|option| (Some(option.name.to_string()), option.label.to_string()));
        setting_row(
            title.clone(),
            None,
            SearchableDropdown::new(id, title, move |name, _, cx| {
                let Some(name) = name else {
                    return;
                };
                AppState::update(cx, Changed::THEME, |config| {
                    let theme = &mut config.appearance.theme;
                    let field = match selection {
                        ThemeSelection::Fixed => &mut theme.theme,
                        ThemeSelection::Light => &mut theme.light_theme,
                        ThemeSelection::Dark => &mut theme.dark_theme,
                    };
                    *field = name;
                });
            })
            .with_search_placeholder(translate!("settings-theme-search"))
            .with_options(Some(current_theme), options),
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

    fn log_text_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> TitledGroup {
        let terms = |title: String, description: Option<String>| {
            let mut terms = vec![
                translate!("settings-appearance"),
                translate!("settings-log-text"),
                title,
            ];
            terms.extend(description);
            keywords(terms)
        };
        TitledGroup::new(translate!("settings-log-text"))
            .with_item(
                SettingItem::render(|_, _, cx| Self::render_content_font_item(cx)).keywords(terms(
                    translate!("settings-content-font"),
                    Some(translate!("settings-content-font-description")),
                )),
            )
            .with_item(
                SettingItem::render(|_, _, cx| Self::render_font_size_item(cx)).keywords(terms(
                    CONTENT_FONT_SIZE.title(),
                    CONTENT_FONT_SIZE.description(),
                )),
            )
            .with_item(
                SettingItem::render(|_, _, cx| {
                    render_log_view_choice(
                        "row-density",
                        &ROW_DENSITY,
                        AppState::log_view(cx).row_density,
                        vec![RowDensity::Compact, RowDensity::Normal, RowDensity::Relaxed],
                        |log_view, density| log_view.row_density = density,
                    )
                })
                .keywords(terms(ROW_DENSITY.title(), ROW_DENSITY.description())),
            )
            .with_item(Self::tab_width_item().keywords(terms(TAB_WIDTH.title(), TAB_WIDTH.description())))
            .with_item(
                SettingItem::render(|_, _, cx| {
                    render_log_view_choice(
                        "ansi-mode",
                        &ANSI,
                        AppState::log_view(cx).ansi,
                        vec![AnsiMode::Render, AnsiMode::Strip],
                        |log_view, mode| log_view.ansi = mode,
                    )
                })
                .keywords(terms(ANSI.title(), ANSI.description())),
            )
            .with_item(Self::show_whitespace_item().keywords(terms(
                SHOW_WHITESPACE.title(),
                SHOW_WHITESPACE.description(),
            )))
            .with_item(Self::preview_item().keywords(terms(translate!("settings-preview"), None)))
    }

    fn render_font_size_item(cx: &App) -> AnyElement {
        let title = CONTENT_FONT_SIZE.title();
        setting_row(
            title.clone(),
            CONTENT_FONT_SIZE.description(),
            NumberStepper::new(
                "content-font-size",
                title,
                AppState::log_view(cx).clamped_font_size(),
                MIN_CONTENT_FONT_SIZE..=MAX_CONTENT_FONT_SIZE,
                |size, _, cx| {
                    AppState::update(cx, Changed::empty(), |config| {
                        config.log_view.font_size = size;
                    });
                },
            )
            .with_button_names(
                translate!("settings-font-size-increase"),
                translate!("settings-font-size-decrease"),
            ),
        )
    }

    fn render_content_font_item(cx: &App) -> AnyElement {
        let default_font = cx.theme().mono_font_family.to_string();
        let installed = installed_font_families(cx);
        let configured = AppState::log_view(cx)
            .font_family
            .as_deref()
            .map(str::trim)
            .filter(|font| !font.is_empty());
        let matched = configured.and_then(|font| match_installed_font(font, installed));
        let description = match configured {
            Some(font) if matched.is_none() => {
                translate!("settings-content-font-missing", { "font" => font.to_owned(), "fallback" => default_font.clone() })
            }
            _ => translate!("settings-content-font-description"),
        };
        let current = matched.or(configured).map(str::to_owned);
        let options = selectable_fonts(installed).map(|font| (Some(font.to_owned()), font.to_owned()));
        let default_label = translate!("settings-content-font-default", { "font" => default_font.clone() });
        let title = translate!("settings-content-font");
        setting_row(
            title.clone(),
            description,
            SearchableDropdown::new("content-font", title, |font, _, cx| {
                AppState::update(cx, Changed::empty(), |config| {
                    config.log_view.font_family = font;
                });
            })
            .with_search_placeholder(translate!("settings-content-font-search"))
            .with_options(current, options)
            .with_default(default_font, default_label),
        )
    }
}

/// The installed fonts to offer: macOS starts the names of its private ones
/// with a dot.
fn selectable_fonts(installed: &[String]) -> impl Iterator<Item = &str> {
    installed
        .iter()
        .map(String::as_str)
        .filter(|font| !font.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::selectable_fonts;

    #[test]
    fn private_system_fonts_are_not_offered() {
        let installed = [".SF NS Mono", "Courier", "Menlo"].map(str::to_owned);
        assert!(selectable_fonts(&installed).eq(["Courier", "Menlo"]));
    }
}
