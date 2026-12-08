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

//! The controls Settings rows are built from, and the log preview.

use super::choice::Choice;
use crate::highlight_engine::CompiledHighlightRule;
use crate::session::line_gutter::gutter_width;
use crate::session::log_row::{HorizontalScroll, RowContext, RowSpec, render_row};
use crate::state::{AppState, Changed};
use crate::style::{CONTROL_WIDTH, ContentMetrics};
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, IntoElement, Window, div};
use std::sync::Arc;
use watch_tower_config::LogViewConfig;

/// Styles the popup of a settings dropdown: as wide as its control, and
/// scrollable when the choices do not fit.
pub(super) fn choice_menu(menu: PopupMenu) -> PopupMenu {
    menu.min_w(CONTROL_WIDTH)
        .max_w(CONTROL_WIDTH)
        .scrollable(true)
}

/// A choice in a settings dropdown, with a check mark on the `current` one.
///
/// The mark is an icon rather than [`PopupMenuItem::checked`]: a scrollable
/// menu scrolls its checked item to the top a few frames after it opens, so
/// the list visibly jumps. The control's own label already names the current
/// choice for assistive technology.
pub(super) fn choice_item(label: impl Into<gpui_kit::SharedString>, current: bool) -> PopupMenuItem {
    let item = PopupMenuItem::new(label);
    if current {
        item.icon(IconName::Check)
    } else {
        item
    }
}

/// Sample log lines for the log text preview.
pub(super) const PREVIEW_BEFORE: &str = "2026-12-04T09:00:30Z INFO  [api] GET /health 200 2ms";
pub(super) const PREVIEW_SAMPLE: &str = "2026-12-04T09:00:31Z ERROR [api] request failed status=500";
pub(super) const PREVIEW_AFTER: &str = "2026-12-04T09:00:32Z DEBUG [db] pool size=8 idle=6";
pub(super) const PREVIEW_WARNING: &str = "2026-12-04T09:00:32Z WARN  [db] slow query took 1.2s";
/// A line with a tab and ANSI color codes, so tab width, show tabs and the
/// ANSI setting all visibly change the preview.
pub(super) const PREVIEW_FORMATTED: &str =
    "2026-12-04T09:00:33Z INFO  [job]\tstatus=\u{1b}[32mok\u{1b}[0m\tduration=\u{1b}[1;33m42ms\u{1b}[0m";
/// Sample lines a highlight rule's preview picks from, most telling first.
pub(super) const PREVIEW_SAMPLES: [&str; 4] = [PREVIEW_SAMPLE, PREVIEW_WARNING, PREVIEW_BEFORE, PREVIEW_AFTER];

/// A setting's title and description, by localization key, so its row and
/// its search terms show the same text.
#[derive(Clone, Copy)]
pub(super) struct SettingDef {
    title_key: &'static str,
    description_key: &'static str,
}

impl SettingDef {
    pub(super) const fn new(title_key: &'static str, description_key: &'static str) -> Self {
        Self {
            title_key,
            description_key,
        }
    }

    pub(super) fn title(self) -> String {
        watch_tower_localization::translate(self.title_key, None)
    }

    pub(super) fn description(self) -> String {
        watch_tower_localization::translate(self.description_key, None)
    }

    /// The search terms of the row: `context` (such as the page and group
    /// titles), then the row's title and description.
    pub(super) fn terms(self, context: &[String]) -> Vec<String> {
        let mut terms = context.to_vec();
        terms.extend([self.title(), self.description()]);
        terms
    }
}

/// A setting row: title and description on the left, the control on the right.
pub(super) fn setting_row(cx: &App, title: String, description: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(Label::new(title).text_sm())
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                ),
        )
        .child(div().flex_shrink_0().child(control))
        .into_any_element()
}

/// A setting row with a switch that calls `toggle` with the new state.
pub(super) fn switch_row(
    cx: &App,
    id: &'static str,
    def: SettingDef,
    checked: bool,
    toggle: impl Fn(bool, &mut App) + 'static,
) -> AnyElement {
    setting_row(
        cx,
        def.title(),
        def.description(),
        Switch::new(id)
            .checked(checked)
            .on_click(move |checked, _, cx| toggle(*checked, cx)),
    )
}

/// A dropdown of \`options\` (value and label) that calls \`select\` with the chosen value.
pub(super) fn dropdown(
    id: &'static str,
    current: Option<String>,
    options: Vec<(Option<String>, String)>,
    select: fn(Option<String>, &mut Window, &mut App),
) -> impl IntoElement {
    let current_label = options
        .iter()
        .find(|(value, _)| *value == current)
        .map_or_else(
            || current.clone().unwrap_or_default(),
            |(_, label)| label.clone(),
        );
    Button::new(id)
        .w(CONTROL_WIDTH)
        .label(current_label)
        .dropdown_caret(true)
        .outline()
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            options
                .iter()
                .fold(choice_menu(menu), |menu, (value, label)| {
                    let value = value.clone();
                    menu.item(
                        choice_item(label.clone(), value == current)
                            .on_click(move |_, window, cx| select(value.clone(), window, cx)),
                    )
                })
        })
}

/// A setting row with a dropdown of `options` that calls `apply` with the chosen one.
pub(super) fn choice_row<T>(
    cx: &App,
    id: &'static str,
    title: String,
    description: String,
    current: T,
    options: Vec<T>,
    apply: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement
where
    T: Choice,
{
    let apply = std::rc::Rc::new(apply);
    let spoken = format!("{title}: {}", current.label());
    setting_row(
        cx,
        title,
        description,
        Button::new(id)
            .w(CONTROL_WIDTH)
            .label(current.label())
            .accessibility_label(spoken)
            .dropdown_caret(true)
            .outline()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                options.iter().fold(choice_menu(menu), |menu, &value| {
                    let apply = std::rc::Rc::clone(&apply);
                    menu.item(
                        choice_item(value.label(), value == current)
                            .on_click(move |_, window, cx| apply(value, window, cx)),
                    )
                })
            }),
    )
}

/// A setting row with a dropdown that changes a log view setting.
pub(super) fn render_log_view_choice<T>(
    cx: &App,
    id: &'static str,
    def: SettingDef,
    current: T,
    options: Vec<T>,
    update: fn(&mut LogViewConfig, T),
) -> AnyElement
where
    T: Choice,
{
    choice_row(
        cx,
        id,
        def.title(),
        def.description(),
        current,
        options,
        move |value, _, cx| {
            AppState::update(cx, Changed::empty(), |config| {
                update(&mut config.log_view, value);
            });
        },
    )
}

/// Log rows drawn exactly as the log view draws them, in the content font and
/// row height, each styled by `rules`.
pub(super) fn render_preview(
    lines: &[&str],
    rules: Arc<[CompiledHighlightRule]>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let metrics = ContentMetrics::current(window, cx);
    let first_line = 1203;
    let gutter = gutter_width(first_line + lines.len(), metrics.digit_advance);
    let theme = cx.theme();
    let row_cx = RowContext::new(
        theme,
        AppState::highlight_palette(cx),
        rules,
        metrics,
        gutter,
        &HorizontalScroll::default(),
        false,
    );
    let rows: Vec<AnyElement> = lines
        .iter()
        .enumerate()
        .map(|(ix, text)| {
            let (line, style) = row_cx.prepare(text);
            render_row(
                RowSpec {
                    id: ("preview-row", ix).into(),
                    line_number: first_line + ix,
                    line,
                    style,
                    selected: false,
                    cursor: false,
                },
                &row_cx,
            )
            .into_any_element()
        })
        .collect();
    v_flex()
        .w_full()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .children(rows)
        .into_any_element()
}
