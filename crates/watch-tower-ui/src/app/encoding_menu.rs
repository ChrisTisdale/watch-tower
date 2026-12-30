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

//! The status bar's button that shows a log's encoding and changes it.

use crate::menu_button::{MenuButton, choice_item};
use crate::session::file_buffer::FileBufferModel;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Entity, FocusHandle, Hsla, Keystroke, Window, px};
use watch_tower_localization::translate;
use watch_tower_tail::{EncodingChoice, LegacyEncoding, TextEncoding};

const MAX_MENU_HEIGHT: f32 = 420.0;

/// The name of `encoding` as people write it.
fn display_name(encoding: TextEncoding) -> String {
    match encoding.name() {
        "UTF-16LE" => "UTF-16 LE".to_owned(),
        "UTF-16BE" => "UTF-16 BE".to_owned(),
        "UTF-32LE" => "UTF-32 LE".to_owned(),
        "UTF-32BE" => "UTF-32 BE".to_owned(),
        "Shift_JIS" => "Shift JIS".to_owned(),
        "gb18030" => "GB18030".to_owned(),
        name => name.replace("windows", "Windows"),
    }
}

/// What text `encoding` is for, if that isn't all of Unicode.
fn script(encoding: TextEncoding) -> Option<String> {
    match encoding.name() {
        "windows-1250" => Some(translate!("encoding-central-european")),
        "windows-1251" | "KOI8-R" | "IBM866" => Some(translate!("encoding-cyrillic")),
        "windows-1252" => Some(translate!("encoding-western")),
        "windows-1253" => Some(translate!("encoding-greek")),
        "windows-1254" => Some(translate!("encoding-turkish")),
        "windows-1255" => Some(translate!("encoding-hebrew")),
        "windows-1256" => Some(translate!("encoding-arabic")),
        "windows-1257" => Some(translate!("encoding-baltic")),
        "windows-1258" => Some(translate!("encoding-vietnamese")),
        "windows-874" => Some(translate!("encoding-thai")),
        "Shift_JIS" | "EUC-JP" => Some(translate!("encoding-japanese")),
        "GBK" | "gb18030" => Some(translate!("encoding-simplified-chinese")),
        "Big5" => Some(translate!("encoding-traditional-chinese")),
        "EUC-KR" => Some(translate!("encoding-korean")),
        _ => None,
    }
}

fn item_label(encoding: TextEncoding) -> String {
    let name = display_name(encoding);
    match script(encoding) {
        Some(script) => translate!("encoding-with-script", { "script" => script, "name" => name }),
        None => name,
    }
}

pub fn encoding_button(buffer: &Entity<FileBufferModel>, focus: FocusHandle, color: Hsla, cx: &App) -> MenuButton {
    let choice = buffer.read(cx).encoding_choice();
    let name = display_name(match choice {
        EncodingChoice::Detect => buffer.read(cx).encoding(),
        EncodingChoice::Use(encoding) => encoding,
    });

    let buffer = buffer.clone();
    MenuButton::new(
        Button::new("status-encoding")
            .xsmall()
            .ghost()
            .text_color(color)
            .accessibility_label(translate!("status-encoding", { "name" => name.clone() }))
            .tooltip(translate!("status-encoding-tooltip"))
            .label(name),
        Anchor::BottomLeft,
        move |menu, _, _| {
            let item = |label: String, value: EncodingChoice| -> PopupMenuItem {
                let buffer = buffer.clone();
                choice_item(label, value == choice)
                    .on_click(move |_, _, cx| buffer.update(cx, |buffer, cx| buffer.set_encoding(value, cx)))
            };

            let encoding_item = |encoding| item(item_label(encoding), EncodingChoice::Use(encoding));
            let menu = menu
                .max_h(px(MAX_MENU_HEIGHT))
                .scrollable(true)
                .item(item(translate!("encoding-detect"), EncodingChoice::Detect))
                .separator();

            let menu = TextEncoding::UNICODE
                .into_iter()
                .fold(menu, |menu, encoding| menu.item(encoding_item(encoding)))
                .separator();

            LegacyEncoding::ALL
                .into_iter()
                .map(TextEncoding::Legacy)
                .fold(menu, |menu, encoding| menu.item(encoding_item(encoding)))
        },
    )
    .with_focus(focus)
}

/// Opens the button's menu as pressing Enter on the button does.
pub fn open_encoding_menu(focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    focus.focus(window, cx);
    window.defer(cx, |window, cx| {
        if let Ok(enter) = Keystroke::parse("enter") {
            window.dispatch_keystroke(enter, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_older_encoding_says_what_it_is_for() {
        let mut labels = HashSet::new();
        for encoding in TextEncoding::all() {
            assert_eq!(
                script(encoding).is_some(),
                matches!(encoding, TextEncoding::Legacy(_)),
                "{encoding:?}"
            );
            assert!(labels.insert(item_label(encoding)), "{encoding:?}");
        }
    }
}
