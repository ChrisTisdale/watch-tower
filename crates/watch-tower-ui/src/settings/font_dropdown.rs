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

//! The dropdown of installed fonts. Its search field has a choice between
//! monospace and all fonts below it, which GPUI Kit's `Select` has no room for.

use crate::state::{AppState, Changed};
use crate::style::{
    CONTROL_WIDTH, FontTraits, font_traits, installed_font_families, match_installed_font, read_font_traits,
};
use gpui_kit::base::actions::{Confirm, SelectDown, SelectUp};
use gpui_kit::base::{Align, DeferredPopover, POPUP_PRIORITY, Positioner, Select as SelectRoot};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListState};
use gpui_kit::component::searchable_list::SearchableListItemElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, ElementExt as _, GlobalState, Icon, IconName, IndexPath, Placement, Sizable as _,
    ThemeStyled as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Entity, FocusHandle, Focusable as _, MouseDownEvent, Pixels, Role, ScrollStrategy, SharedString,
    Subscription, Window, deferred, div, px,
};
use tracing::{debug, trace};
use watch_tower_localization::{WrittenLanguage, translate};

const MENU_WIDTH: Pixels = px(360.0);
const LIST_MAX_HEIGHT: Pixels = px(320.0);
const LIST_MIN_HEIGHT: Pixels = px(64.0);
const LIST_PADDING: Pixels = px(4.0);
const MENU_OFFSET: Pixels = px(6.0);
const WINDOW_MARGIN: Pixels = px(8.0);
/// The search field and the filter.
const MENU_HEADER_HEIGHT: Pixels = px(62.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FontFilter {
    #[default]
    Monospace,
    All,
}

impl FontFilter {
    const CHOICES: [Self; 2] = [Self::Monospace, Self::All];

    fn label(self) -> String {
        match self {
            Self::Monospace => translate!("settings-content-font-filter-monospace"),
            Self::All => translate!("settings-content-font-filter-all"),
        }
    }
}

#[derive(Clone)]
struct FontOption {
    font: Option<String>,
    label: SharedString,
}

impl FontOption {
    fn named(font: &str) -> Self {
        Self {
            font: Some(font.to_owned()),
            label: font.to_owned().into(),
        }
    }

    fn theme_default(cx: &App) -> Self {
        let font = cx.theme().mono_font_family.to_string();
        Self {
            font: None,
            label: translate!("settings-content-font-default", { "font" => font }).into(),
        }
    }
}

struct FontList {
    options: Vec<FontOption>,
    current: Option<String>,
}

impl ListDelegate for FontList {
    type Item = SearchableListItemElement;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.options.len()
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, _: &mut Context<ListState<Self>>) -> Option<Self::Item> {
        let option = self.options.get(ix.row)?;
        Some(
            SearchableListItemElement::new(ix.row)
                .checked(option.font == self.current)
                .child(div().min_w_0().truncate().child(option.label.clone())),
        )
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.options.get(ix.row).map(|option| option.label.clone())
    }

    fn set_selected_index(&mut self, _: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {}
}

pub(super) struct FontDropdown {
    focus_handle: FocusHandle,
    search: Entity<InputState>,
    list: Entity<ListState<FontList>>,
    filter: FontFilter,
    open: bool,
    popover: Option<DeferredPopover>,
    bounds: Bounds<Pixels>,
    _subscriptions: [Subscription; 3],
}

impl FontDropdown {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let search = cx.new(|cx| InputState::new(window, cx));
        let list = cx.new(|cx| {
            let fonts = FontList {
                options: Vec::new(),
                current: None,
            };

            ListState::new(fonts, window, cx)
        });

        let subscriptions = [
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.update_options(window, cx);
                    }
                },
            ),
            cx.subscribe_in(&list, window, |this, _, event: &ListEvent, window, cx| {
                if let ListEvent::Confirm(ix) = event {
                    this.choose(*ix, window, cx);
                }
            }),
            cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
                this.close(cx);
            }),
        ];

        Self::read_font_traits(window, cx);
        Self {
            focus_handle,
            search,
            list,
            filter: FontFilter::default(),
            open: false,
            popover: None,
            bounds: Bounds::default(),
            _subscriptions: subscriptions,
        }
    }

    fn read_font_traits(window: &Window, cx: &Context<Self>) {
        if font_traits().is_some() {
            return;
        }

        let reading = read_font_traits(cx);
        cx.spawn_in(window, async move |this, cx| {
            reading.await;
            this.update_in(cx, |this, window, cx| {
                if this.open {
                    this.update_options(window, cx);
                }
            })
        })
        .detach_and_log_err(cx);
    }

    /// The chosen font, or `None` for the default, even if the settings name it.
    fn current(cx: &App) -> Option<String> {
        let configured = AppState::log_view(cx).font_family.as_deref()?.trim();
        if configured.is_empty() || configured.eq_ignore_ascii_case(&cx.theme().mono_font_family) {
            return None;
        }

        let installed = match_installed_font(configured, installed_font_families(cx));
        Some(installed.unwrap_or(configured).to_owned())
    }

    fn options(&self, cx: &App) -> Vec<FontOption> {
        let installed = installed_font_families(cx);
        let missing = Self::current(cx).filter(|font| match_installed_font(font, installed).is_none());
        let query = self.search.read(cx).value().trim().to_lowercase();
        // Logs are often in English, whatever the display language.
        let languages = [WrittenLanguage::current(), WrittenLanguage::new("en")];
        let default = &cx.theme().mono_font_family;
        let fonts = selectable_fonts(installed, default, self.filter, &languages, font_traits());
        missing
            .as_deref()
            .map(FontOption::named)
            .into_iter()
            .chain([FontOption::theme_default(cx)])
            .chain(fonts.map(FontOption::named))
            .filter(|option| option.label.to_lowercase().contains(&query))
            .collect()
    }

    fn update_options(&self, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.options(cx);
        let current = Self::current(cx);
        let searching = !self.search.read(cx).value().trim().is_empty();
        let row = options
            .iter()
            .position(|option| !searching && option.font == current)
            .unwrap_or(0);

        trace!(
            fonts = options.len(),
            filter = ?self.filter,
            searching,
            "Listing the fonts"
        );

        let selected = (!options.is_empty()).then(|| IndexPath::new(row));
        self.list.update(cx, |list, cx| {
            *list.delegate_mut() = FontList { options, current };
            list.set_selected_index(selected, window, cx);
            list.scroll_to_item(IndexPath::new(row), ScrollStrategy::Top, window, cx);
            cx.notify();
        });

        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        trace!("Opening the font menu");
        self.filter = FontFilter::default();
        self.open = true;
        self.popover = Some(GlobalState::register_deferred_popover(cx));
        self.search.update(cx, |search, cx| {
            search.set_placeholder(translate!("settings-content-font-search"), window, cx);
            search.set_value("", window, cx);
            search.focus(window, cx);
        });

        self.update_options(window, cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            trace!("Closing the font menu");
        }

        self.open = false;
        self.popover = None;
        cx.notify();
    }

    fn choose(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let Some(option) = self.list.read(cx).delegate().options.get(ix.row).cloned() else {
            return;
        };

        debug!(font = %option.label, "Updating the log text font");
        self.close(cx);
        self.focus_handle.focus(window, cx);
        AppState::update(cx, Changed::empty(), |config| {
            config.log_view.font_family = option.font;
        });
    }

    fn move_selection(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            let Some(last) = list.delegate().options.len().checked_sub(1) else {
                return;
            };

            let row = match list.selected_index().map(|ix| ix.row) {
                Some(row) if forward => {
                    if row >= last {
                        0
                    } else {
                        row + 1
                    }
                }
                Some(row) => row.checked_sub(1).unwrap_or(last),
                None => 0,
            };

            let ix = IndexPath::new(row);
            list.set_selected_index(Some(ix), window, cx);
            list.scroll_to_item(ix, ScrollStrategy::Nearest, window, cx);
            cx.notify();
        });
    }

    fn set_filter(&mut self, filter: FontFilter, window: &mut Window, cx: &mut Context<Self>) {
        debug!(?filter, "Updating which fonts are listed");
        self.filter = filter;
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
        self.update_options(window, cx);
    }

    fn render_filter(&self, cx: &Context<Self>) -> impl IntoElement {
        let choice = |filter: FontFilter| {
            // Enter and Space are bound to confirming the selected font.
            Tab::new()
                .label(filter.label())
                .flex_1()
                .on_action(cx.listener(move |this, _: &Confirm, window, cx| {
                    this.set_filter(filter, window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_filter(filter, window, cx);
                }))
        };

        let selected = FontFilter::CHOICES
            .iter()
            .position(|filter| *filter == self.filter);

        div()
            .id("font-filter-group")
            .role(Role::Group)
            .aria_label(translate!("settings-content-font-filter"))
            .px_2()
            .pb_1()
            .child(
                TabBar::new("font-filter")
                    .segmented()
                    .small()
                    .w_full()
                    .when_some(selected, TabBar::selected_index)
                    .children(FontFilter::CHOICES.map(choice)),
            )
    }

    /// The same for any number of fonts, so that the search field of a menu
    /// above its control stays in place.
    fn list_height(&self, window: &Window) -> Pixels {
        let below = window.viewport_size().height - self.bounds.bottom();
        let room = below.max(self.bounds.top()) - MENU_OFFSET - WINDOW_MARGIN - MENU_HEADER_HEIGHT;
        room.clamp(LIST_MIN_HEIGHT, LIST_MAX_HEIGHT)
    }

    fn render_menu(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let search = Input::new(&self.search)
            .prefix(Icon::new(IconName::Search).text_color(cx.theme().muted_foreground))
            .cleanable(true)
            .p_0()
            .appearance(false);

        v_flex()
            .occlude()
            .w(MENU_WIDTH)
            .popover_style(cx)
            .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
                this.move_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
                this.move_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(ix) = this.list.read(cx).selected_index() {
                    this.choose(ix, window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                // A press on the control closes the menu when it is released.
                if !this.bounds.contains(&event.position) {
                    this.close(cx);
                }
            }))
            .child(div().px_2().child(search))
            .child(self.render_filter(cx))
            .child(
                List::new(&self.list)
                    .h(self.list_height(window))
                    .p(LIST_PADDING),
            )
    }

    fn render_control(&self, name: SharedString, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .id("control")
            .h_8()
            .w_full()
            .px(px(10.0))
            .gap_1()
            .justify_between()
            .text_sm()
            .border_1()
            .border_color(if self.open { theme.ring } else { theme.input })
            .rounded(theme.radius)
            .bg(theme.input_background())
            .text_color(theme.foreground)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.open {
                    this.close(cx);
                } else {
                    this.open(window, cx);
                }
            }))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(Icon::new(IconName::ChevronDown).text_color(theme.muted_foreground))
    }
}

impl Render for FontDropdown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, spoken) = Self::current(cx).map_or_else(
            || {
                (
                    cx.theme().mono_font_family.clone(),
                    FontOption::theme_default(cx).label,
                )
            },
            |font| (font.clone().into(), font.into()),
        );

        let dropdown = cx.entity();
        let measured = cx.entity();
        SelectRoot::new("content-font")
            .w(CONTROL_WIDTH)
            .flex_shrink_0()
            .open(self.open)
            .focus_handle(&self.focus_handle)
            .content_focus_handle(&self.search.focus_handle(cx))
            .accessibility_label(translate!("settings-content-font"))
            .accessibility_value(spoken)
            .on_open_change(move |open, window, cx| {
                dropdown.update(cx, |this, cx| {
                    if open {
                        this.open(window, cx);
                    } else {
                        this.close(cx);
                    }
                });
            })
            .child(
                div()
                    .on_prepaint(move |bounds, _, cx| measured.update(cx, |this, _| this.bounds = bounds))
                    .child(self.render_control(name, cx)),
            )
            .when(self.open, |root| {
                root.child(
                    deferred(
                        Positioner::side(self.bounds)
                            .placement(Placement::Bottom)
                            .align(Align::Start)
                            .offset(MENU_OFFSET)
                            .margin(WINDOW_MARGIN)
                            .child(self.render_menu(window, cx)),
                    )
                    .with_priority(POPUP_PRIORITY),
                )
            })
    }
}

/// The installed fonts to offer below the default one. macOS starts the names
/// of its private ones with a dot.
fn selectable_fonts<'a>(
    installed: &'a [String],
    default: &str,
    filter: FontFilter,
    languages: &[WrittenLanguage],
    traits: Option<&FontTraits>,
) -> impl Iterator<Item = &'a str> {
    installed
        .iter()
        .filter(move |font| !font.starts_with('.') && !font.eq_ignore_ascii_case(default))
        .filter(move |font| traits.is_none_or(|traits| traits.may_support(font, languages)))
        .filter(move |font| filter == FontFilter::All || traits.is_some_and(|traits| traits.monospace.contains(*font)))
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::{FontFilter, selectable_fonts};
    use crate::style::FontTraits;
    use std::collections::{HashMap, HashSet};
    use watch_tower_localization::WrittenLanguage;

    #[test]
    fn only_public_fonts_for_the_languages_that_pass_the_filter_are_offered() {
        let installed = [
            ".SF NS Mono",
            "Courier New",
            "Default Mono",
            "GB18030 Bitmap",
            "Helvetica",
            "Menlo",
        ]
        .map(str::to_owned);

        let tags = |tags: &[&str]| tags.iter().map(|tag| (*tag).to_owned()).collect::<Vec<_>>();
        let traits = FontTraits {
            monospace: HashSet::from(
                [".SF NS Mono", "Courier New", "Default Mono", "GB18030 Bitmap", "Menlo"].map(str::to_owned),
            ),
            languages: HashMap::from([
                ("GB18030 Bitmap".to_owned(), tags(&["zh", "zh-Hans"])),
                ("Helvetica".to_owned(), tags(&["Cyrl", "Latn"])),
                ("Menlo".to_owned(), tags(&["Cyrl", "Latn"])),
            ]),
        };

        let english = [WrittenLanguage::new("en")];
        let chinese = [WrittenLanguage::new("zh-CN"), WrittenLanguage::new("en")];
        let offered = |filter, languages, traits| {
            selectable_fonts(&installed, "Default Mono", filter, languages, traits).collect::<Vec<_>>()
        };

        assert_eq!(
            offered(FontFilter::Monospace, &english, Some(&traits)),
            ["Courier New", "Menlo"]
        );

        assert_eq!(
            offered(FontFilter::All, &english, Some(&traits)),
            ["Courier New", "Helvetica", "Menlo"]
        );

        assert_eq!(
            offered(FontFilter::Monospace, &chinese, Some(&traits)),
            ["Courier New", "GB18030 Bitmap", "Menlo"]
        );

        assert_eq!(
            offered(FontFilter::All, &english, None),
            ["Courier New", "GB18030 Bitmap", "Helvetica", "Menlo"]
        );

        assert_eq!(offered(FontFilter::Monospace, &english, None), [""; 0]);
    }
}
