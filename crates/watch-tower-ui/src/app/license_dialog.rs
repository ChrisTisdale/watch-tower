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

use crate::app::licenses::{License, licenses};
use crate::controls::readable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, FocusHandle, FontWeight, Window, div, px, text};
use tracing::debug;
use watch_tower_localization::translate;

pub fn open(window: &mut Window, cx: &mut App) {
    debug!("Opening the license dialog");
    let view = cx.new(|cx| LicenseView::new(cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let height = (window.viewport_size().height * WINDOW_HEIGHT_SHARE).min(px(MAX_HEIGHT));
        dialog
            .w(px(DIALOG_WIDTH))
            .centered()
            .title(translate!("license-title"))
            // A scrollable text view only lays out what is visible, but needs
            // a fixed height.
            .child(div().w_full().h(height).text_sm().child(view.clone()))
    });
}

const DIALOG_WIDTH: f32 = 780.0;
const MAX_HEIGHT: f32 = 560.0;
const WINDOW_HEIGHT_SHARE: f32 = 0.65;
const NAME_COLUMN_WIDTH: f32 = 330.0;
/// How many of the fonts and crates under a license the table names.
const USERS_SHOWN: usize = 6;

/// A table of the licenses, or the one chosen in it.
struct LicenseView {
    licenses: Vec<License>,
    /// The index of the license shown; none for the table.
    shown: Option<usize>,
    last_shown: Option<usize>,
    focus: FocusHandle,
}

impl LicenseView {
    fn new(cx: &Context<Self>) -> Self {
        Self {
            licenses: licenses(),
            shown: None,
            last_shown: None,
            focus: cx.focus_handle(),
        }
    }

    fn show(&mut self, shown: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.last_shown = shown.or(self.shown);
        self.shown = shown;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn render_table(&self, cx: &Context<Self>) -> impl IntoElement {
        let rows = self.licenses.iter().enumerate().map(|(index, license)| {
            TableRow::new()
                .child(
                    TableCell::new()
                        .w(px(NAME_COLUMN_WIDTH))
                        .flex_shrink_0()
                        .items_start()
                        .child(
                            div().debug_selector(|| format!("license-{index}")).child(
                                Button::new(("license", index))
                                    .link()
                                    .small()
                                    .px_0()
                                    .label(license.name.clone())
                                    .when(self.last_shown == Some(index), |link| {
                                        link.track_focus(&self.focus)
                                    })
                                    .on_click(
                                        cx.listener(move |view, _, window, cx| view.show(Some(index), window, cx)),
                                    ),
                            ),
                        ),
                )
                .child(TableCell::new().flex_1().child(div().min_w_0().child(text!(
                    id = ("license-users", index),
                    users_summary(&license.users)
                ))))
        });

        v_flex()
            .size_full()
            .gap_3()
            .child(
                div()
                    .text_color(readable(cx.theme().muted_foreground, cx))
                    .child(text!(translate!("license-description"))),
            )
            .child(
                div().flex_1().min_h_0().overflow_y_scrollbar().child(
                    Table::new()
                        .child(
                            TableHeader::new().child(
                                TableRow::new()
                                    .child(
                                        TableHead::new()
                                            .w(px(NAME_COLUMN_WIDTH))
                                            .flex_shrink_0()
                                            .child(translate!("license-column-name")),
                                    )
                                    .child(
                                        TableHead::new()
                                            .flex_1()
                                            .child(translate!("license-column-users")),
                                    ),
                            ),
                        )
                        .child(TableBody::new().children(rows)),
                ),
            )
    }
}

impl Render for LicenseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self
            .shown
            .and_then(|index| Some((index, self.licenses.get(index)?)));

        let Some((index, license)) = shown else {
            return self.render_table(cx).into_any_element();
        };

        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("license-back")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .label(translate!("license-back"))
                            .track_focus(&self.focus)
                            .on_click(cx.listener(|view, _, window, cx| view.show(None, window, cx))),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text!(license.name.clone())),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(TextView::markdown(("license-text", index), license.text.clone()).scrollable(true)),
            )
            .into_any_element()
    }
}

/// The first few of the fonts and crates under a license, and how many more
/// there are.
fn users_summary(users: &[&str]) -> String {
    let (shown, rest) = users.split_at(users.len().min(USERS_SHOWN));
    let names = shown.join(", ");
    if rest.is_empty() {
        return names;
    }

    translate!("license-users-more", { "names" => names, "count" => rest.len() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, TestAppContext, point};

    #[gpui_kit::test]
    fn clicking_a_license_shows_it_and_back_returns_to_the_table(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, cx| LicenseView::new(cx));
        cx.simulate_accessibility_activation();
        assert_eq!(view.read_with(cx, |view, _| view.shown), None);

        let link = cx.debug_bounds("license-2").unwrap();
        cx.simulate_click(link.center(), Modifiers::default());
        assert_eq!(view.read_with(cx, |view, _| view.shown), Some(2));

        cx.simulate_click(point(px(20.0), px(10.0)), Modifiers::default());
        assert_eq!(view.read_with(cx, |view, _| view.shown), None);
    }

    #[gpui_kit::test]
    fn every_license_opens_from_its_named_link_and_the_keyboard_works(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, cx| LicenseView::new(cx));
        cx.simulate_accessibility_activation();
        cx.update(|window, _| window.activate_window());
        let count = view.read_with(cx, |view, _| view.licenses.len());
        let links = cx.update(|window, cx| {
            crate::test_support::assert_controls_are_named(window, cx);
            window.find_all_by_role(gpui_kit::Role::Link).len()
        });

        assert_eq!(links, count, "a link for each license");

        for index in 0..count {
            cx.update(|window, cx| window.click(("license", index), cx));
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |view, _| view.shown), Some(index));
            cx.update(crate::test_support::assert_controls_are_named);
            cx.update(|window, cx| window.click("license-back", cx));
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |view, _| view.shown), None);
        }

        cx.update(|window, cx| {
            window.focus_next(cx);
            window.press("enter", cx);
        });

        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view.shown),
            Some(0),
            "Enter opens the focused link"
        );
    }

    #[test]
    fn a_short_list_of_users_is_shown_whole() {
        assert_eq!(users_summary(&["one", "two"]), "one, two");
    }
}
