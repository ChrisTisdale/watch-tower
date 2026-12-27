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

use super::{SEARCH_FIELD_SPACE, SIDEBAR_INSET, SIDEBAR_WIDTH};
use gpui_kit::component::setting::{SelectIndex, SettingsState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, FocusHandle, KeyDownEvent, Orientation, Role, TestSupportExt as _, Window, div,
};
use watch_tower_localization::translate;

/// The pages, as a list of tabs in place of the sidebar. The sidebar is a tree,
/// and `VoiceOver` can't move past its second row.
#[derive(IntoElement)]
pub(super) struct PageList {
    pub(super) search: AnyElement,
    /// Each page the search finds, with its place among all of them.
    pub(super) pages: Vec<(usize, String)>,
    pub(super) settings: Entity<SettingsState>,
    pub(super) focus: FocusHandle,
}

impl RenderOnce for PageList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            search,
            pages,
            settings,
            focus,
        } = self;

        let shown = settings.read(cx).selected_index().page_ix;
        let selected = pages
            .iter()
            .position(|(page, _)| *page == shown)
            .unwrap_or(0);

        let order: Vec<usize> = pages.iter().map(|(page, _)| *page).collect();
        let focused = focus.is_focused(window);
        let ring = focused && window.last_input_was_keyboard();
        let theme = cx.theme();
        let keyboard_settings = settings.clone();
        let rows = pages.into_iter().enumerate().map(|(ix, (page, title))| {
            let active = ix == selected;
            let settings = settings.clone();
            h_flex()
                .id(("settings-page", page))
                .role(Role::Tab)
                .aria_label(title.clone())
                .aria_position_in_set(ix + 1)
                .aria_selected(active)
                .when(
                    active && focused,
                    StatefulInteractiveElement::aria_active_descendant,
                )
                .test_support()
                .w_full()
                .flex_shrink_0()
                .h_7()
                .px_2()
                .rounded(theme.radius)
                .text_sm()
                .map(|row| {
                    if active {
                        row.font_medium()
                            .bg(theme.sidebar_accent)
                            .text_color(theme.sidebar_accent_foreground)
                    } else {
                        row.hover(|row| {
                            row.bg(theme.sidebar_accent.opacity(0.8))
                                .text_color(theme.sidebar_accent_foreground)
                        })
                    }
                })
                .when(active && ring, |row| row.focus_ring_style(window, cx))
                .on_click(move |_, _, cx| show_page(&settings, page, cx))
                .child(title)
        });

        v_flex()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(SIDEBAR_WIDTH)
            .pt(SEARCH_FIELD_SPACE)
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(search)
            .child(
                div().flex_1().min_h_0().child(
                    v_flex()
                        .id("settings-pages")
                        .role(Role::TabList)
                        .aria_label(translate!("settings-pages"))
                        .aria_orientation(Orientation::Vertical)
                        .aria_size_of_set(order.len())
                        .track_focus(&focus.tab_stop(true))
                        .test_support()
                        .size_full()
                        .overflow_y_scroll()
                        .p(SIDEBAR_INSET)
                        .gap_2()
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            if event.keystroke.modifiers.modified() {
                                return;
                            }

                            let target = match event.keystroke.key.as_str() {
                                "up" => selected.saturating_sub(1),
                                "down" => selected + 1,
                                "home" => 0,
                                "end" => order.len().saturating_sub(1),
                                _ => return,
                            };

                            window.prevent_default();
                            cx.stop_propagation();
                            if let Some(&page) = order.get(target) {
                                show_page(&keyboard_settings, page, cx);
                            }
                        })
                        .children(rows),
                ),
            )
    }
}

fn show_page(settings: &Entity<SettingsState>, page: usize, cx: &mut App) {
    let index = SelectIndex {
        page_ix: page,
        group_ix: None,
    };

    settings.update(cx, |settings, cx| settings.set_selected_index(index, cx));
}
