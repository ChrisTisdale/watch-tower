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

use super::choice::Choice;
use super::menu_button::MenuButton;
use super::page_header_style;
use super::reveal::revealed_text;
use crate::controls::readable;
use crate::highlight_engine::CompiledHighlightRule;
use crate::session::line_gutter::gutter_width;
use crate::session::log_row::{HorizontalScroll, RowContext, RowSpec, render_row};
use crate::state::{AppState, Changed};
use crate::style::{CONTROL_WIDTH, ContentMetrics};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, Entity, Role, SharedString, TestSupportExt as _, Window, div, relative, text};
use std::sync::Arc;
use watch_tower_config::LogViewConfig;
use watch_tower_localization::translate;

pub(super) fn choice_menu(menu: PopupMenu) -> PopupMenu {
    menu.min_w(CONTROL_WIDTH)
        .max_w(CONTROL_WIDTH)
        .scrollable(true)
}

pub(super) fn choice_item(label: impl Into<SharedString>, current: bool) -> PopupMenuItem {
    // Not `checked`: on macOS that gives the item a yes or no value, and
    // `VoiceOver` stops at it.
    let item = PopupMenuItem::new(label);
    if current {
        item.icon(IconName::Check)
    } else {
        item
    }
}

pub(super) const PREVIEW_BEFORE: &str = "2026-12-04T09:00:30Z INFO  [api] GET /health 200 2ms";
pub(super) const PREVIEW_SAMPLE: &str = "2026-12-04T09:00:31Z ERROR [api] request failed status=500";
pub(super) const PREVIEW_AFTER: &str = "2026-12-04T09:00:32Z DEBUG [db] pool size=8 idle=6";
pub(super) const PREVIEW_WARNING: &str = "2026-12-04T09:00:32Z WARN  [db] slow query took 1.2s";
pub(super) const PREVIEW_FORMATTED: &str =
    "2026-12-04T09:00:33Z INFO  [job]\tstatus=\u{1b}[32mok\u{1b}[0m\tduration=\u{1b}[1;33m42ms\u{1b}[0m";

pub(super) const PREVIEW_SAMPLES: [&str; 4] = [PREVIEW_SAMPLE, PREVIEW_WARNING, PREVIEW_BEFORE, PREVIEW_AFTER];

/// Builds a page from its groups.
///
/// The page is a list that only has the groups in view, and the sidebar lists
/// the titled ones below the page. Neither works with assistive technology: it
/// can't reach what isn't there, and it deselects the page's row on moving to a
/// group, which arrives as a click that folds the page. A `flat` page is one
/// group, with each title drawn as an item.
pub(super) struct PageBuilder {
    page: SettingPage,
    flat: bool,
    items: Vec<SettingItem>,
}

impl PageBuilder {
    pub(super) fn new(title: String, flat: bool) -> Self {
        Self {
            page: SettingPage::new(title).header_style(&page_header_style()),
            flat,
            items: Vec::new(),
        }
    }

    pub(super) fn with_group(mut self, group: PageGroup) -> Self {
        let PageGroup {
            title,
            description,
            items,
        } = group;

        if !self.flat {
            let mut group = SettingGroup::new().items(items);
            if let Some(title) = title {
                group = group.title(title);
            }

            if let Some(description) = description {
                group = group.description(description);
            }

            self.page = self.page.group(group);
            return self;
        }

        if let Some(title) = title {
            let mut keywords: Vec<SharedString> = Vec::new();
            for item in &items {
                if let SettingItem::Element { keywords: own, .. } = item {
                    keywords.extend(own.iter().cloned());
                }
            }

            let first = self.items.is_empty();
            let heading = SettingItem::render(move |_, _, cx| group_heading(&title, description.clone(), first, cx));
            self.items.push(heading.keywords(keywords));
        }

        self.items.extend(items);
        self
    }

    pub(super) fn build(self) -> SettingPage {
        if self.flat {
            self.page.group(SettingGroup::new().items(self.items))
        } else {
            self.page
        }
    }
}

#[derive(Default)]
pub(super) struct PageGroup {
    title: Option<String>,
    description: Option<String>,
    items: Vec<SettingItem>,
}

impl PageGroup {
    pub(super) fn new(title: String) -> Self {
        Self {
            title: Some(title),
            ..Self::default()
        }
    }

    pub(super) fn with_description(mut self, description: String) -> Self {
        self.description = Some(description);
        self
    }

    pub(super) fn with_item(mut self, item: SettingItem) -> Self {
        self.items.push(item);
        self
    }
}

fn group_heading(title: &str, description: Option<String>, first: bool, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_1()
        .when(!first, Styled::pt_4)
        .text_color(muted)
        .line_height(relative(1.25))
        .child(
            revealed_text("group-heading", Role::Heading, title.to_owned())
                .aria_level(2)
                .test_support(),
        )
        .children(description.map(|description| Label::new(description).text_sm().text_color(muted)))
        .into_any_element()
}

#[derive(Clone)]
pub(super) struct SettingDef {
    title_key: &'static str,
    description_key: Option<&'static str>,
}

impl SettingDef {
    pub(super) const fn new(title_key: &'static str, description_key: &'static str) -> Self {
        Self {
            title_key,
            description_key: Some(description_key),
        }
    }

    pub(super) const fn titled(title_key: &'static str) -> Self {
        Self {
            title_key,
            description_key: None,
        }
    }

    pub(super) fn title(&self) -> String {
        translate(self.title_key, None)
    }

    pub(super) fn description(&self) -> Option<String> {
        self.description_key.map(|key| translate(key, None))
    }

    pub(super) fn terms(&self, context: &[String]) -> Vec<String> {
        let mut terms = context.to_vec();
        terms.push(self.title());
        terms.extend(self.description());
        terms
    }
}

/// A setting's title beside its control. The description shows in a card on
/// hovering the info button after the title, keeping the rows short. The card,
/// unlike a tooltip, wraps the description at a set width and stays open while
/// the pointer is over it.
pub(super) fn setting_row(
    title: String,
    description: impl Into<Option<String>>,
    control: impl IntoElement,
) -> AnyElement {
    SettingRow {
        title,
        description: description.into(),
        control: control.into_any_element(),
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct SettingRow {
    title: String,
    description: Option<String>,
    control: AnyElement,
}

impl RenderOnce for SettingRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            title,
            description,
            control,
        } = self;

        let expanded = window.use_keyed_state(
            SharedString::from(format!("setting-expanded-{title}")),
            cx,
            |_, _| false,
        );

        let below = description
            .clone()
            .filter(|_| *expanded.read(cx))
            .map(|description| {
                div()
                    .text_xs()
                    .text_color(readable(cx.theme().muted_foreground, cx))
                    .child(text!(description))
            });

        let details = description.map(|description| setting_details(&title, description, expanded, cx));
        v_flex()
            .id(SharedString::from(format!("setting-{title}")))
            .w_full()
            .gap_1()
            .child(setting_header(title, details, control))
            .children(below)
    }
}

fn setting_header(title: String, details: Option<HoverCard>, control: AnyElement) -> impl IntoElement {
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_3()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .items_center()
                .child(revealed_text("setting-title", Role::Label, title).text_sm())
                .children(details),
        )
        .child(div().flex_shrink_0().child(control))
}

fn setting_details(title: &str, description: String, expanded: Entity<bool>, cx: &App) -> HoverCard {
    let is_expanded = *expanded.read(cx);
    let info = Button::new(SharedString::from(format!("setting-info-{title}")))
        .icon(IconName::Info)
        .ghost()
        .xsmall()
        .accessibility_label(translate!("settings-about-setting", { "setting" => title }))
        .aria_expanded(is_expanded)
        .on_click(move |_, _, cx| expanded.write(cx, !is_expanded));

    HoverCard::new(SharedString::from(format!("setting-details-{title}")))
        .anchor(Anchor::TopLeft)
        .open_delay(DETAILS_DELAY)
        .trigger(info)
        .content(move |_, _, _| {
            div()
                .max_w(DETAILS_WIDTH)
                .text_sm()
                .child(description.clone())
        })
}

/// How long the pointer rests on the info button before the description
/// shows: as long as a tooltip waits.
const DETAILS_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// How wide a setting's description gets before it wraps.
const DETAILS_WIDTH: gpui_kit::Pixels = gpui_kit::px(280.0);

pub(super) fn switch_row(
    id: &'static str,
    def: &SettingDef,
    checked: bool,
    toggle: impl Fn(bool, &mut App) + 'static,
) -> AnyElement {
    setting_row(
        def.title(),
        def.description(),
        Switch::new(id)
            .checked(checked)
            .accessibility_label(def.title())
            .on_click(move |checked, _, cx| toggle(*checked, cx)),
    )
}

pub(super) fn choice_row<T>(
    id: &'static str,
    title: String,
    description: impl Into<Option<String>>,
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
        title,
        description,
        MenuButton::new(
            Button::new(id)
                .w(CONTROL_WIDTH)
                .label(current.label())
                .accessibility_label(spoken)
                .dropdown_caret(true)
                .outline(),
            Anchor::TopRight,
            move |menu, _, _| {
                options.iter().fold(choice_menu(menu), |menu, &value| {
                    let apply = std::rc::Rc::clone(&apply);
                    menu.item(
                        choice_item(value.label(), value == current)
                            .on_click(move |_, window, cx| apply(value, window, cx)),
                    )
                })
            },
        ),
    )
}

pub(super) fn render_log_view_choice<T>(
    id: &'static str,
    def: &SettingDef,
    current: T,
    options: Vec<T>,
    update: fn(&mut LogViewConfig, T),
) -> AnyElement
where
    T: Choice,
{
    choice_row(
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
            let row = row_cx.prepare(text);
            render_row(
                RowSpec {
                    id: ("preview-row", ix).into(),
                    line_number: first_line + ix,
                    line: row.line,
                    style: row.style,
                    selected: false,
                    cursor: false,
                    flash: None,
                    search: Vec::new(),
                    current_search: None,
                },
                &row_cx,
            )
            .role(Role::Label)
            .aria_label((*text).to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px};
    use std::time::Duration;

    const LONG_DESCRIPTION: &str = "A description long enough that it can't fit on one line of a \
        card, so it has to wrap onto several lines to be read at all.";

    struct Row;

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(setting_row(
                "Title".to_owned(),
                LONG_DESCRIPTION.to_owned(),
                div(),
            ))
        }
    }

    fn open_row(cx: &TestAppContext, dir: &std::path::Path) -> VisualTestContext {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            cx.set_global(crate::test_support::app_state(dir));
            cx.set_reduce_motion(true);
        });

        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Row)
            })
        });

        cx.run_until_parked();
        let (window, _) = cx
            .foreground_executor()
            .block_test(opening)
            .expect("the window opens");

        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_accessibility_activation();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        cx
    }

    /// The surfaces painted in the popover color that weren't there in
    /// `before`: the card, which the row itself doesn't use.
    fn cards(cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let popover = gpui_kit::Background::from(cx.theme().tokens.popover);
            let scale = window.scale_factor();
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == popover)
                .map(|quad| quad.bounds.map(|edge| px(edge.0 / scale)))
                .collect()
        })
    }

    /// Moves along the row until hovering shows the description, and
    /// returns the card it shows in.
    fn hover_info(cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        let nothing = cards(cx);
        (0..40_u16)
            .map(|step| point(px(f32::from(step) * 4.0), px(10.0)))
            .find_map(|at| {
                cx.simulate_mouse_move(at, None, Modifiers::default());
                cards(cx).into_iter().find(|card| !nothing.contains(card))
            })
    }

    #[gpui_kit::test]
    fn hovering_the_info_button_shows_the_description_wrapped(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let mut cx = open_row(cx, tmp.path());
        let card = hover_info(&mut cx).expect("hovering the info button shows a card");
        assert!(
            card.size.width <= DETAILS_WIDTH + px(40.0),
            "the card is no wider than the description wraps at: {card:?}"
        );
        assert!(
            card.size.height > px(40.0),
            "the long description takes several lines: {card:?}"
        );
    }
}
