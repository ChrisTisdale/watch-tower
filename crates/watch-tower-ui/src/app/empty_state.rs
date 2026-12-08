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

use crate::commands::actions::OpenRecentFile;
use crate::commands::registry::SHORTCUTS;
use crate::controls::middle_ellipsis;
use crate::controls::{display_file_name, display_path};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::style::EMPTY_STATE_WIDTH;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{Action, App, FontWeight, IntoElement, ParentElement as _, Styled as _, Window, div, prelude::*, px};
use std::path::PathBuf;
use watch_tower_localization::translate;

const ICON_COLUMN_WIDTH: f32 = 20.0;

/// One row of the action list: what it shows and the action it runs.
struct EmptyStateAction {
    id: &'static str,
    icon: IconName,
    label: String,
    action: Box<dyn Action>,
}

/// The screen shown when no file is open.
#[derive(Debug)]
pub struct EmptyStateView;

impl EmptyStateView {
    #[must_use]
    pub fn render(recent: &[PathBuf], window: &Window, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        let actions = SHORTCUTS.iter().filter_map(|def| {
            def.empty_state.as_ref().map(|slot| EmptyStateAction {
                id: slot.label_key,
                icon: slot.icon.clone(),
                label: translate!(slot.label_key),
                action: (def.action)(),
            })
        });

        v_flex()
            .id("empty-state")
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .bg(theme.background)
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::FileText)
                            .size(px(48.0))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(translate!("empty-title")),
                    )
                    .child(
                        div()
                            .max_w(px(460.0))
                            .text_center()
                            .text_sm()
                            .text_color(muted)
                            .child(translate!("empty-description")),
                    ),
            )
            .child(
                v_flex()
                    .w(EMPTY_STATE_WIDTH)
                    .p_1()
                    .gap_1()
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .children(actions.map(|action| Self::action_row(action, muted, window))),
            )
            .when(!recent.is_empty(), |state| {
                state.child(Self::recent_list(recent, muted, cx))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(translate!("empty-drop-hint")),
            )
    }

    /// Up to five recently opened files, each a row that opens it again.
    fn recent_list(recent: &[PathBuf], muted: gpui_kit::Hsla, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w(EMPTY_STATE_WIDTH)
            .gap_1()
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(translate!("empty-recent")),
            )
            .child(
                v_flex()
                    .p_1()
                    .gap_1()
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .children(recent.iter().take(5).enumerate().map(|(ix, path)| {
                        let name = display_file_name(path);
                        let folder = path
                            .parent()
                            .map_or_else(String::new, |p| middle_ellipsis(&display_path(p), 36));
                        let path = path.clone();
                        Button::new(("empty-recent", ix))
                            .accessibility_label(format!("{name} — {}", display_path(&path)))
                            .ghost()
                            .w_full()
                            .justify_start()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        div()
                                            .w(px(ICON_COLUMN_WIDTH))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_center()
                                            .text_color(muted)
                                            .child(Icon::new(IconName::File).small()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .max_w(px(180.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_right()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(folder),
                                    ),
                            )
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(Box::new(OpenRecentFile { path: path.clone() }), cx);
                            })
                    })),
            )
    }

    /// A full-width button laid out in three shared columns: icon, label, shortcut.
    fn action_row(action: EmptyStateAction, muted: gpui_kit::Hsla, window: &Window) -> impl IntoElement {
        let shortcut = Kbd::binding_for_action(action.action.as_ref(), None, window);
        Button::new(action.id)
            .accessibility_label(action.label.clone())
            .ghost()
            .w_full()
            .justify_start()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .w(px(ICON_COLUMN_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .text_color(muted)
                            .child(Icon::new(action.icon).small()),
                    )
                    .child(div().flex_1().min_w_0().text_left().child(action.label))
                    .child(div().flex_shrink_0().children(shortcut)),
            )
            .on_click(move |_, window, cx| {
                window.dispatch_action(action.action.boxed_clone(), cx);
            })
    }
}
