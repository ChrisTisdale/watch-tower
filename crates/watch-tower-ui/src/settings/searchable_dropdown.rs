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
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Pixels, SharedString, Subscription, Window, div, px};

const MENU_WIDTH: Pixels = px(360.0);

#[derive(Clone, PartialEq)]
struct SelectOption {
    value: Option<String>,
    label: SharedString,
    closed_label: Option<SharedString>,
}

impl SearchableListItem for SelectOption {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        self.closed_label.clone().map(IntoElement::into_any_element)
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

type Options = SearchableVec<SelectOption>;
type SelectHandler = Box<dyn Fn(Option<String>, &mut Window, &mut App)>;

struct SelectHolder {
    select: Entity<SelectState<Options>>,
    options: Vec<SelectOption>,
    _subscription: Subscription,
}

/// A dropdown with a search field, for lists too long to scan.
///
/// A current value that the options lack is offered first, under its own name.
#[derive(IntoElement)]
pub(super) struct SearchableDropdown {
    id: &'static str,
    title: String,
    search_placeholder: String,
    current: Option<String>,
    options: Vec<SelectOption>,
    select: SelectHandler,
}

impl SearchableDropdown {
    pub(super) fn new(
        id: &'static str,
        title: String,
        select: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            title,
            search_placeholder: String::new(),
            current: None,
            options: Vec::new(),
            select: Box::new(select),
        }
    }

    pub(super) fn with_search_placeholder(mut self, placeholder: String) -> Self {
        self.search_placeholder = placeholder;
        self
    }

    pub(super) fn with_options(
        mut self,
        current: Option<String>,
        options: impl IntoIterator<Item = (Option<String>, String)>,
    ) -> Self {
        self.options = options
            .into_iter()
            .map(|(value, label)| SelectOption {
                value,
                label: label.into(),
                closed_label: None,
            })
            .collect();

        self.current = current;
        self
    }

    /// Offers no value first, as `label` in the list and as the shorter `name`
    /// in the closed control.
    pub(super) fn with_default(mut self, name: String, label: String) -> Self {
        self.options.insert(
            0,
            SelectOption {
                value: None,
                label: label.into(),
                closed_label: Some(name.into()),
            },
        );

        self
    }
}

impl RenderOnce for SearchableDropdown {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self
            .options
            .iter()
            .any(|option| option.value == self.current)
        {
            self.options.insert(
                0,
                SelectOption {
                    value: self.current.clone(),
                    label: self.current.clone().unwrap_or_default().into(),
                    closed_label: None,
                },
            );
        }

        let select = self.select;
        let holder = window.use_keyed_state(self.id, cx, |window, cx| {
            let state = cx.new(|cx| SelectState::new(Options::new(Vec::new()), None, window, cx).searchable(true));
            let subscription = cx.subscribe_in(
                &state,
                window,
                move |_, _, event: &SelectEvent<Options>, window, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        select(value.clone(), window, cx);
                    }
                },
            );

            SelectHolder {
                select: state,
                options: Vec::new(),
                _subscription: subscription,
            }
        });

        let state = holder.read(cx).select.clone();
        let options_changed = holder.read(cx).options != self.options;
        if options_changed || state.read(cx).selected_value() != Some(&self.current) {
            state.update(cx, |state, cx| {
                if options_changed {
                    state.set_items(Options::new(self.options.clone()), window, cx);
                }

                state.set_selected_value(&self.current, window, cx);
            });

            holder.update(cx, |holder, _| holder.options = self.options);
        }

        div().w(CONTROL_WIDTH).flex_shrink_0().child(
            Select::new(&state)
                .id(self.id)
                .menu_width(MENU_WIDTH)
                .accessibility_label(self.title)
                .search_placeholder(self.search_placeholder),
        )
    }
}
