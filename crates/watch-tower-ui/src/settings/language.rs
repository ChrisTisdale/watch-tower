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

use super::searchable_dropdown::SearchableDropdown;
use super::widgets::{SettingDef, setting_row, switch_row};
use super::{SettingsView, page_header_style};
use crate::state::{AppState, Changed};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::{AnyElement, App};
use watch_tower_config::{LocaleConfig, SYSTEM_NUMBER_FORMAT};
use watch_tower_localization::translate;

const GROUP_LINE_NUMBERS: SettingDef = SettingDef::new(
    "settings-group-line-numbers",
    "settings-group-line-numbers-description",
);

impl SettingsView {
    pub(super) fn language_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingPage {
        SettingPage::new(translate!("settings-language-region"))
            .header_style(&page_header_style())
            .group(
                SettingGroup::new()
                    .title(translate!("settings-language"))
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_locale_item(cx)).keywords(keywords(
                            vec![
                                translate!("settings-language-region"),
                                translate!("settings-locale"),
                                translate!("settings-locale-description", { "language" => watch_tower_localization::current_language_name() }),
                            ],
                        )),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(translate!("settings-numbers"))
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_number_format_item(cx)).keywords(
                            keywords(vec![
                                translate!("settings-language-region"),
                                translate!("settings-numbers"),
                                translate!("settings-number-format"),
                            ]),
                        ),
                    )
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_group_line_numbers_item(cx)).keywords(
                            keywords(GROUP_LINE_NUMBERS.terms(&[translate!("settings-language-region"),
                                translate!("settings-numbers")])),
                        ),
                    ),
            )
    }

    fn locale_config(cx: &App) -> &LocaleConfig {
        &AppState::config(cx).locale
    }

    fn render_locale_item(cx: &App) -> AnyElement {
        let mut options = vec![(None, translate!("settings-locale-system"))];
        options.extend(
            watch_tower_localization::available_locales()
                .into_iter()
                .map(|locale| (Some(locale.id), locale.label)),
        );
        let title = translate!("settings-locale");
        setting_row(
            title.clone(),
            translate!("settings-locale-description", { "language" => watch_tower_localization::current_language_name() }),
            SearchableDropdown::new("locale-dropdown-btn", title, |value, window, cx| {
                AppState::update(cx, Changed::LOCALE, |config| config.locale.locale = value);
                window.set_window_title(&translate!("settings-title"));
            })
            .with_search_placeholder(translate!("settings-locale-search"))
            .with_options(Self::locale_config(cx).locale.clone(), options),
        )
    }

    fn render_number_format_item(cx: &App) -> AnyElement {
        let system = watch_tower_localization::system_locale_name().unwrap_or_else(|| translate!("settings-unknown"));
        let mut options = vec![
            (None, translate!("settings-number-format-language")),
            (
                Some(SYSTEM_NUMBER_FORMAT.to_owned()),
                translate!("settings-number-format-system", { "region" => system }),
            ),
        ];
        options.extend(
            watch_tower_localization::number_format_locales()
                .into_iter()
                .map(|locale| (Some(locale.id), locale.label)),
        );
        let title = translate!("settings-number-format");
        setting_row(
            title.clone(),
            translate!("settings-number-format-description", { "example" => 1_234_567 }),
            SearchableDropdown::new("number-format-dropdown-btn", title, |value, _, cx| {
                AppState::update(cx, Changed::LOCALE, |config| {
                    config.locale.number_format = value;
                });
            })
            .with_search_placeholder(translate!("settings-number-format-search"))
            .with_options(Self::locale_config(cx).number_format.clone(), options),
        )
    }

    fn render_group_line_numbers_item(cx: &App) -> AnyElement {
        switch_row(
            "switch-group-line-numbers",
            &GROUP_LINE_NUMBERS,
            Self::locale_config(cx).group_line_numbers,
            |checked, cx| {
                AppState::update(cx, Changed::LOCALE, |config| {
                    config.locale.group_line_numbers = checked;
                });
            },
        )
    }
}
