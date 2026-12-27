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

use crate::style::CONTROL_WIDTH;
use gpui_kit::base::{Button, NumberInput};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Focusable as _, Pixels, SharedString, Subscription, Window, div, px};
use std::ops::RangeInclusive;

const STEP_BUTTON_WIDTH: Pixels = px(24.0);
const COMPACT_WIDTH: Pixels = px(72.0);

type ApplyNumber = Box<dyn Fn(u8, &mut Window, &mut App)>;

struct NumberHolder {
    input: Entity<InputState>,
    /// The number in use, which the text may differ from while it is edited.
    value: u8,
    range: RangeInclusive<u8>,
    apply: ApplyNumber,
    _subscription: Subscription,
}

impl NumberHolder {
    /// Applies a number once it is in range, as the `1` of `15` may not be
    /// yet. When the editing ends, a number out of range becomes the nearest
    /// one in it, and any other text the number in use.
    fn edited(&mut self, input: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ended = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
        let (min, max) = (*self.range.start(), *self.range.end());
        let typed = input.read(cx).value().parse::<u32>().ok();
        let number = typed.and_then(|typed| {
            let nearest = u8::try_from(typed).unwrap_or(u8::MAX).clamp(min, max);
            (ended || u32::from(nearest) == typed).then_some(nearest)
        });

        if let Some(number) = number
            && number != self.value
        {
            self.value = number;
            (self.apply)(number, window, cx);
        }

        if ended {
            self.show(window, cx);
        }
    }

    fn show(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.value.to_string();
        self.input.update(cx, |input, cx| {
            if input.value() != text.as_str() {
                input.set_value(text, window, cx);
            }
        });
    }
}

/// A number field that looks like the dropdowns around it, with a small up and
/// down button at its end.
#[derive(IntoElement)]
pub(super) struct NumberStepper {
    id: SharedString,
    title: SharedString,
    value: u8,
    range: RangeInclusive<u8>,
    apply: ApplyNumber,
    increase: SharedString,
    decrease: SharedString,
    compact: bool,
}

impl NumberStepper {
    /// The first `apply` given for an `id` stays in use, so it must not
    /// capture anything that changes.
    pub(super) fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        value: u8,
        range: RangeInclusive<u8>,
        apply: impl Fn(u8, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            value,
            range,
            apply: Box::new(apply),
            increase: SharedString::default(),
            decrease: SharedString::default(),
            compact: false,
        }
    }

    /// Names the up and down buttons for screen readers.
    pub(super) fn with_button_names(
        mut self,
        increase: impl Into<SharedString>,
        decrease: impl Into<SharedString>,
    ) -> Self {
        self.increase = increase.into();
        self.decrease = decrease.into();
        self
    }

    /// Fits the field in a row of small buttons.
    pub(super) const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

fn step_button(button: Button, name: SharedString, icon: IconName, cx: &App) -> Button {
    let theme = cx.theme();
    let (hover, active) = (theme.input.opacity(0.4), theme.input.opacity(0.6));
    let disabled = theme.muted_foreground.opacity(0.4);
    button
        .accessibility_label(name)
        .w(STEP_BUTTON_WIDTH)
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme.muted_foreground)
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(active))
        .styles(move |styles| styles.disabled(move |style| style.text_color(disabled)))
        .child(Icon::new(icon).xsmall())
}

impl RenderOnce for NumberStepper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (value, range, apply) = (self.value, self.range, self.apply);
        let holder = window.use_keyed_state(self.id, cx, |window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .validate(|text, _| text.chars().all(|c| c.is_ascii_digit()))
                    .step(1.0)
                    .min(f64::from(*range.start()))
                    .max(f64::from(*range.end()))
            });

            let subscription = cx.subscribe_in(&input, window, NumberHolder::edited);
            NumberHolder {
                input,
                value,
                range,
                apply,
                _subscription: subscription,
            }
        });

        holder.update(cx, |holder, cx| {
            if holder.value != value {
                holder.value = value;
                holder.show(window, cx);
            }
        });

        let input = holder.read(cx).input.clone();
        let compact = self.compact;
        let focused = input.focus_handle(cx).is_focused(window);
        let increase = step_button(
            Button::new("increment"),
            self.increase,
            IconName::ChevronUp,
            cx,
        );

        let decrease = step_button(
            Button::new("decrement"),
            self.decrease,
            IconName::ChevronDown,
            cx,
        );

        // Inside the border, so a pixel tighter than the field's own corners.
        let corner = (cx.theme().radius - px(1.0)).max(px(0.0));
        div()
            .map(|field| {
                if compact {
                    field.w(COMPACT_WIDTH).h_6()
                } else {
                    field.w(CONTROL_WIDTH).h_8()
                }
            })
            .rounded(cx.theme().radius)
            .bg(cx.theme().input_background())
            .border_1()
            .border_color(cx.theme().input)
            .when(focused, |field| {
                field
                    .border_color(cx.theme().ring)
                    .focus_ring_style(window, cx)
            })
            .child(
                NumberInput::new(&input)
                    .controls_right()
                    .accessibility_label(self.title.clone())
                    .size_full()
                    .input(
                        Input::new(&input)
                            .when(compact, Sizable::small)
                            .appearance(false)
                            .aria_label(self.title),
                    )
                    .increment_button(move |_| increase.rounded_tr(corner))
                    .decrement_button(move |_| decrease.rounded_br(corner)),
            )
    }
}
