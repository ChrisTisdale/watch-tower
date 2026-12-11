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

use super::widgets::{SettingDef, switch_row};
use super::{SettingsView, page_header_style};
use crate::state::{AppState, Changed};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::{AnyElement, App};
use tracing::debug;
use watch_tower_localization::translate;

const FOLLOW_TAIL: SettingDef = SettingDef::new("settings-follow-tail", "settings-follow-tail-description");
const LIVE_SEARCH: SettingDef = SettingDef::new("settings-live-search", "settings-live-search-description");
const REGEX_DEFAULT: SettingDef = SettingDef::new("settings-regex-default", "settings-regex-description");

impl SettingsView {
    pub(super) fn tailing_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingPage {
        SettingPage::new(translate!("settings-tailing-search"))
            .header_style(&page_header_style())
            .group(
                SettingGroup::new()
                    .title(translate!("settings-defaults"))
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_follow_tail_item(cx)).keywords(keywords(
                            FOLLOW_TAIL.terms(&[translate!("settings-tailing-search")]),
                        )),
                    )
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_live_search_item(cx)).keywords(keywords(
                            LIVE_SEARCH.terms(&[translate!("settings-tailing-search")]),
                        )),
                    )
                    .item(
                        SettingItem::render(|_opts, _window, cx| Self::render_regex_search_item(cx)).keywords(
                            keywords(REGEX_DEFAULT.terms(&[translate!("settings-tailing-search")])),
                        ),
                    ),
            )
    }

    fn render_follow_tail_item(cx: &App) -> AnyElement {
        switch_row(
            cx,
            "switch-follow-tail",
            &FOLLOW_TAIL,
            AppState::log_view(cx).follow_tail,
            |checked, cx| {
                debug!(
                    follow_tail = checked,
                    "Updating default follow tail setting"
                );
                AppState::update(cx, Changed::empty(), |config| {
                    config.log_view.follow_tail = checked;
                });
            },
        )
    }

    fn render_live_search_item(cx: &App) -> AnyElement {
        switch_row(
            cx,
            "switch-live-search",
            &LIVE_SEARCH,
            AppState::search(cx).live,
            |checked, cx| {
                debug!(live = checked, "Updating default live search setting");
                AppState::update(cx, Changed::empty(), |config| config.search.live = checked);
            },
        )
    }

    fn render_regex_search_item(cx: &App) -> AnyElement {
        switch_row(
            cx,
            "switch-regex-search",
            &REGEX_DEFAULT,
            AppState::search(cx).regex,
            |checked, cx| {
                debug!(regex = checked, "Updating default regex search setting");
                AppState::update(cx, Changed::empty(), |config| config.search.regex = checked);
            },
        )
    }
}
