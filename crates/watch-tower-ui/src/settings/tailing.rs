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

use super::widgets::{SettingDef, TitledGroup, switch_row};
use super::{SettingsView, page_header_style};
use crate::state::{AppState, Changed};
use gpui_kit::component::setting::{SettingItem, SettingPage};
use gpui_kit::{AnyElement, App};
use tracing::debug;
use watch_tower_localization::translate;

const FOLLOW_TAIL: SettingDef = SettingDef::new("settings-follow-tail", "settings-follow-tail-description");
const LIVE_SEARCH: SettingDef = SettingDef::new("settings-live-search", "settings-live-search-description");
const REGEX_DEFAULT: SettingDef = SettingDef::titled("settings-regex-default");
const ALL_FILES_DEFAULT: SettingDef = SettingDef::new(
    "settings-all-files-default",
    "settings-all-files-default-description",
);

impl SettingsView {
    pub(super) fn tailing_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, flat: bool) -> SettingPage {
        SettingPage::new(translate!("settings-tailing-search"))
            .header_style(&page_header_style())
            .group(
                TitledGroup::new(translate!("settings-defaults"))
                    .with_item(
                        SettingItem::render(|_opts, _window, cx| Self::render_follow_tail_item(cx)).keywords(keywords(
                            FOLLOW_TAIL.terms(&[translate!("settings-tailing-search")]),
                        )),
                    )
                    .with_item(
                        SettingItem::render(|_opts, _window, cx| Self::render_live_search_item(cx)).keywords(keywords(
                            LIVE_SEARCH.terms(&[translate!("settings-tailing-search")]),
                        )),
                    )
                    .with_item(
                        SettingItem::render(|_opts, _window, cx| Self::render_regex_search_item(cx)).keywords(
                            keywords(REGEX_DEFAULT.terms(&[translate!("settings-tailing-search")])),
                        ),
                    )
                    .with_item(
                        SettingItem::render(|_opts, _window, cx| Self::render_all_files_item(cx)).keywords(keywords(
                            ALL_FILES_DEFAULT.terms(&[translate!("settings-tailing-search")]),
                        )),
                    )
                    .build(flat),
            )
    }

    fn render_follow_tail_item(cx: &App) -> AnyElement {
        switch_row(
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
            "switch-live-search",
            &LIVE_SEARCH,
            AppState::search(cx).live.is_on(),
            |checked, cx| {
                debug!(live = checked, "Updating default live search setting");
                AppState::update(cx, Changed::empty(), |config| {
                    config.search.live = checked.into();
                });
            },
        )
    }

    fn render_regex_search_item(cx: &App) -> AnyElement {
        switch_row(
            "switch-regex-search",
            &REGEX_DEFAULT,
            AppState::search(cx).regex.is_on(),
            |checked, cx| {
                debug!(regex = checked, "Updating default regex search setting");
                AppState::update(cx, Changed::empty(), |config| {
                    config.search.regex = checked.into();
                });
            },
        )
    }

    fn render_all_files_item(cx: &App) -> AnyElement {
        switch_row(
            "switch-all-files-search",
            &ALL_FILES_DEFAULT,
            AppState::search(cx).all_files.is_on(),
            |checked, cx| {
                debug!(
                    all_files = checked,
                    "Updating whether all files are searched by default"
                );
                AppState::update(cx, Changed::empty(), |config| {
                    config.search.all_files = checked.into();
                });
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::prelude::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, Window, div};

    struct Rows;

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(SettingsView::render_all_files_item(cx))
        }
    }

    #[gpui_kit::test]
    fn the_all_files_switch_flips_only_its_setting(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });
        let (_, cx) = cx.add_window_view(|_, _| Rows);
        cx.simulate_accessibility_activation();
        let mut expected = cx.update(|_, cx| AppState::search(cx).clone());
        for on in [true, false] {
            cx.update(|window, cx| window.click("switch-all-files-search", cx));
            cx.run_until_parked();
            expected.all_files = on.into();
            assert_eq!(cx.update(|_, cx| AppState::search(cx).clone()), expected);
            let checked = cx.update(|window, cx| {
                window.render_frame(cx);
                window.find("switch-all-files-search").checked()
            });
            assert_eq!(checked, Some(on));
        }
        cx.update(crate::test_support::assert_controls_are_named);
    }
}
