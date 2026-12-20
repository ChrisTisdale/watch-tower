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
use tracing::info;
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
                            info!(url = BUG_REPORT_URL, "Opening the bug report form");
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
