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

use crate::app::license_dialog;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, FontWeight, Image, ImageFormat, IntoElement, ParentElement as _, Styled as _, Window, div, img, px,
};
use std::sync::Arc;
use tracing::debug;
use watch_tower_localization::translate;

const ICON_SIZE: f32 = 96.0;
const COPYRIGHT_YEAR: &str = "2026";
const DIALOG_WIDTH: f32 = 360.0;
const BUG_REPORT_URL: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/issues/new?template=bug_report.yml"
);

pub fn open(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        dialog.w(px(DIALOG_WIDTH)).centered().child(content(cx))
    });
}

fn content(cx: &App) -> impl IntoElement {
    const PNG: &[u8] = include_bytes!("../../../../resources/icons/watch-tower.png");
    let icon = Arc::new(Image::from_bytes(ImageFormat::Png, PNG.to_vec()));
    let muted = cx.theme().muted_foreground;

    v_flex()
        .w_full()
        .items_center()
        .gap_1()
        .pb_2()
        // Drawn here, not as the dialog's title, which can't be centered.
        .child(
            div()
                .mb_2()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(translate!("about-title")),
        )
        .child(img(icon).size(px(ICON_SIZE)).mb_2())
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(translate!("app-name")),
        )
        .child(
            div()
                .text_sm()
                .text_color(muted)
                .child(translate!("about-version", { "version" => env!("CARGO_PKG_VERSION") })),
        )
        .child(div().text_xs().text_color(muted).child(translate!(
            "about-copyright",
            { "year" => COPYRIGHT_YEAR, "author" => env!("CARGO_PKG_AUTHORS") }
        )))
        .child(
            div()
                .pt_2()
                .text_center()
                .text_sm()
                .child(translate!("about-description")),
        )
        .child(
            h_flex()
                .pt_2()
                .gap_2()
                .child(
                    Button::new("about-report-bug")
                        .small()
                        .outline()
                        .label(translate!("about-report-bug"))
                        .on_click(|_, _, cx| {
                            debug!(url = BUG_REPORT_URL, "Opening the bug report form");
                            cx.open_url(BUG_REPORT_URL);
                        }),
                )
                .child(
                    Button::new("about-license")
                        .small()
                        .outline()
                        .label(translate!("about-license"))
                        .on_click(|_, window, cx| license_dialog::open(window, cx)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::Root;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt};
    use gpui_kit::{AppContext as _, Context, Render, Role, TestAppContext, VisualTestContext};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    fn open_about(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            Root::new(host, window, cx)
        });
        cx.update(open);
        settle(cx);
        cx
    }

    /// Lets the dialog's animation finish and draws the result.
    fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(TestWindowExt::render_frame);
    }

    fn dialogs(cx: &mut VisualTestContext) -> Vec<Option<String>> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::Dialog)
                .iter()
                .map(|dialog| dialog.label().map(str::to_owned))
                .collect()
        })
    }

    fn is_open(cx: &mut VisualTestContext) -> bool {
        cx.update(gpui_kit::component::WindowExt::has_active_dialog)
    }

    #[gpui_kit::test]
    fn about_opens_with_named_buttons_and_closes(cx: &mut TestAppContext) {
        let cx = open_about(cx);
        assert!(is_open(cx));
        assert_eq!(dialogs(cx).len(), 1);
        assert!(cx.update(crate::test_support::assert_controls_are_named) >= 3);
        for label in [translate!("about-report-bug"), translate!("about-license")] {
            let button = cx.update(|window, _| window.find_by_label(&label));
            assert_eq!(button.role(), Some(Role::Button), "{label}");
        }

        cx.update(|window, cx| window.click("close", cx));
        settle(cx);
        assert!(!is_open(cx));
        assert_eq!(dialogs(cx), Vec::<Option<String>>::new());
    }

    #[gpui_kit::test]
    fn escape_closes_about(cx: &mut TestAppContext) {
        let cx = open_about(cx);
        cx.update(|window, cx| window.press("escape", cx));
        settle(cx);
        assert!(!is_open(cx));
    }

    #[gpui_kit::test]
    fn report_a_bug_opens_the_bug_report_form(cx: &mut TestAppContext) {
        let cx = open_about(cx);
        cx.update(|window, cx| window.click("about-report-bug", cx));
        cx.run_until_parked();
        let url = cx.opened_url().expect("a page opened");
        assert!(
            url.ends_with("/issues/new?template=bug_report.yml"),
            "{url}"
        );
        assert!(url.starts_with(env!("CARGO_PKG_REPOSITORY")), "{url}");
    }

    #[gpui_kit::test]
    fn licenses_opens_the_license_list_over_about(cx: &mut TestAppContext) {
        let cx = open_about(cx);
        cx.update(|window, cx| window.click("about-license", cx));
        settle(cx);
        let dialogs = dialogs(cx);
        assert_eq!(dialogs.len(), 2, "{dialogs:?}");
        assert!(
            dialogs.contains(&Some(translate!("license-title"))),
            "{dialogs:?}"
        );
        cx.update(crate::test_support::assert_controls_are_named);
    }
}
