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

//! The parts the search bars have in common: a tab's own, and that of the
//! search across all files.

use crate::commands::actions::{NextMatch, PreviousMatch, SearchAllFiles};
use crate::controls::{toggle_button, toolbar_button};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use crate::search::pane::{CountLabel, CountTone};
use crate::style::{MATCH_COUNT_WIDTH, NARROW_MATCH_COUNT_WIDTH, NARROW_WINDOW_WIDTH, SEARCH_STATUS_HEIGHT};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, ClickEvent, Context, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Styled as _, Task, Window, div, prelude::*, px,
};
use std::time::Duration;
use watch_tower_config::Toggle;
use watch_tower_localization::translate;

/// How long the "+N new" tag stays after live search finds matches out of view.
const NEW_MATCHES_VISIBLE: Duration = Duration::from_secs(3);
const NEW_MATCHES_FADE_IN: Duration = Duration::from_millis(250);

/// Which search a control belongs to. Both can be on screen, so their
/// controls have different ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchScope {
    File,
    AllFiles,
}

impl SearchScope {
    #[must_use]
    pub fn id(self, name: &'static str) -> ElementId {
        match self {
            Self::File => name.into(),
            Self::AllFiles => format!("all-files-{name}").into(),
        }
    }
}

/// Matches live search added out of view recently, shown as "+N new" for a
/// moment.
#[derive(Debug, Default)]
pub struct NewMatches {
    count: usize,
    /// Restarts the tag's fade-in each time more matches arrive.
    batch: usize,
    hide: Option<Task<()>>,
}

impl NewMatches {
    #[cfg(test)]
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Adds to the count while more arrive, and hides it once no more have
    /// arrived for a moment. `field` finds this value in its view.
    pub fn note<V: 'static>(&mut self, added: usize, field: fn(&mut V) -> &mut Self, cx: &Context<V>) {
        self.count += added;
        self.batch += 1;
        // Replacing the task cancels the previous timer.
        self.hide.replace(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NEW_MATCHES_VISIBLE).await;
            this.update(cx, |view, cx| {
                field(view).count = 0;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn clear(&mut self) {
        self.count = 0;
        self.hide.take();
    }

    fn render(&self, cx: &App) -> Option<impl IntoElement> {
        if self.count == 0 {
            return None;
        }
        let theme = cx.theme();
        Some(
            div()
                .flex_shrink_0()
                .px_1p5()
                .rounded_full()
                .bg(theme.primary)
                .text_color(ensure_contrast(
                    theme.primary_foreground,
                    theme.primary,
                    MIN_TEXT_CONTRAST,
                ))
                .text_xs()
                .whitespace_nowrap()
                .child(translate!("search-match-new", { "count" => self.count }))
                .with_animation(
                    ("search-new-matches", self.batch),
                    Animation::new(NEW_MATCHES_FADE_IN),
                    Styled::opacity,
                ),
        )
    }
}

/// The query field, with the match count in it.
#[derive(Debug)]
pub struct QueryField<'a> {
    pub scope: SearchScope,
    pub input: &'a Entity<InputState>,
    pub count: CountLabel,
    pub searching: bool,
    pub has_error: bool,
    pub new_matches: &'a NewMatches,
}

impl QueryField<'_> {
    pub fn render(
        self,
        on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Input {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        let has_query = !self.input.read(cx).value().is_empty();
        let count_text = self.count.text().unwrap_or_default();
        let count_color = match self.count.tone() {
            CountTone::Muted => muted,
            CountTone::Warning => ensure_contrast(theme.warning, theme.background, MIN_TEXT_CONTRAST),
            CountTone::Danger => ensure_contrast(theme.danger, theme.background, MIN_TEXT_CONTRAST),
        };
        let count_width = if window.viewport_size().width < NARROW_WINDOW_WIDTH {
            NARROW_MATCH_COUNT_WIDTH
        } else {
            MATCH_COUNT_WIDTH
        };

        // The spinner, count and clear button have fixed widths and the
        // spinner keeps its slot when idle, so nothing moves while typing.
        Input::new(self.input)
            .small()
            .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
            .suffix(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .size(px(12.0))
                            .flex_shrink_0()
                            .when(
                                self.count != CountLabel::Searching && !self.searching,
                                Styled::invisible,
                            )
                            .child(Spinner::new().xsmall().color(muted)),
                    )
                    .children(self.new_matches.render(cx))
                    .child(
                        LiveRegion::new(self.scope.id("search-match-count"), count_text)
                            .w(count_width)
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_right()
                            .text_xs()
                            .text_color(count_color),
                    )
                    .child(
                        Button::new(self.scope.id("search-clear"))
                            .icon(IconName::Close)
                            .xsmall()
                            .text()
                            .tab_stop(false)
                            .disabled(!has_query)
                            .accessibility_label(translate!("search-clear"))
                            .tooltip(translate!("search-clear"))
                            .on_click(on_clear),
                    ),
            )
            .when(self.has_error, |input| input.border_color(theme.danger))
    }
}

#[must_use]
pub fn regex_toggle(scope: SearchScope, on: Toggle, cx: &App) -> Button {
    toggle_button(Button::new(scope.id("toggle-regex")), on.is_on(), cx)
        .label(translate!("toggle-regex-label"))
        // `.*` in the mono font matches the weight of the `Aa` icon beside it.
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(12.0))
        .accessibility_label(translate!("search-regex-tooltip"))
        .tooltip(translate!("search-regex-tooltip"))
}

#[must_use]
pub fn case_toggle(scope: SearchScope, on: Toggle, cx: &App) -> Button {
    toggle_button(Button::new(scope.id("toggle-case")), on.is_on(), cx)
        .icon(IconName::CaseSensitive)
        .accessibility_label(translate!("search-case-tooltip"))
        .tooltip(translate!("search-case-tooltip"))
}

/// Turns the search across files on and off. Both bars have it in the same
/// place, so it can be turned off where it was turned on.
#[must_use]
pub fn all_files_toggle(scope: SearchScope, on: Toggle, window: &Window, cx: &App) -> Button {
    let button = toggle_button(Button::new(scope.id("search-all-files")), on.is_on(), cx)
        .label(if window.viewport_size().width < NARROW_WINDOW_WIDTH {
            translate!("search-all-files-narrow")
        } else {
            translate!("search-all-files")
        })
        .accessibility_label(translate!("search-all-files-label"));
    if on.is_on() {
        button.tooltip(translate!("search-all-files-off-tooltip"))
    } else {
        button.tooltip_with_action(
            translate!("search-all-files-tooltip"),
            &SearchAllFiles,
            None,
        )
    }
}

#[must_use]
pub fn previous_button(scope: SearchScope, can_step: bool) -> Button {
    toolbar_button(Button::new(scope.id("search-previous")))
        .icon(IconName::ChevronUp)
        .disabled(!can_step)
        .accessibility_label(translate!("search-previous-tooltip"))
        .tooltip_with_action(translate!("search-previous-tooltip"), &PreviousMatch, None)
}

#[must_use]
pub fn next_button(scope: SearchScope, can_step: bool) -> Button {
    toolbar_button(Button::new(scope.id("search-next")))
        .icon(IconName::ChevronDown)
        .disabled(!can_step)
        .accessibility_label(translate!("search-next-tooltip"))
        .tooltip_with_action(translate!("search-next-tooltip"), &NextMatch, None)
}

#[must_use]
pub fn live_toggle(scope: SearchScope, on: Toggle, cx: &App) -> Button {
    toggle_button(Button::new(scope.id("toggle-live-search")), on.is_on(), cx)
        .icon(IconName::RefreshCw)
        .accessibility_label(translate!("search-live-label"))
        .tooltip(match scope {
            SearchScope::File => translate!("search-live-tooltip"),
            SearchScope::AllFiles => translate!("search-live-tooltip-files"),
        })
}

#[must_use]
pub fn copy_all_button(scope: SearchScope, has_matches: bool) -> Button {
    Button::new(scope.id("copy-all-results"))
        .xsmall()
        .ghost()
        .icon(IconName::Copy)
        .label(translate!("search-copy-all"))
        .disabled(!has_matches)
        .tooltip(translate!("search-copy-all-tooltip"))
}

/// The line under the search bar, always shown so messages move nothing.
pub fn status_row(scope: SearchScope, text: String, color: Hsla, copy_all: Button, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .h(SEARCH_STATUS_HEIGHT)
        .flex_shrink_0()
        .px_2()
        .gap_2()
        .items_center()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.tab_bar)
        .text_xs()
        .child(
            div()
                .id(scope.id("search-status"))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(color)
                .tooltip({
                    let text = text.clone();
                    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
                })
                .child(text),
        )
        .child(copy_all)
}
