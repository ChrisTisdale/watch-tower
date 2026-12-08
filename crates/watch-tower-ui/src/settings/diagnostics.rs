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

//! The Diagnostics page: settings for the application's own log.

use super::choice::Choice;
use super::widgets::{SettingDef, choice_row, setting_row};
use super::{SettingsView, page_header_style};
use crate::state::AppState;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Window};
use tracing::debug;
use watch_tower_config::{LoggingFormat, LoggingLevel, RotationType, TracingSpan};
use watch_tower_localization::translate;

const LOG_LEVEL: SettingDef = SettingDef::new("settings-log-level", "settings-log-level-description");
const LOG_ROTATION: SettingDef = SettingDef::new("settings-log-rotation", "settings-log-rotation-description");
const LOG_RETENTION: SettingDef = SettingDef::new(
    "settings-log-retention",
    "settings-log-retention-description",
);
const LOG_FORMAT: SettingDef = SettingDef::new("settings-log-format", "settings-log-format-description");
const LOG_SPANS: SettingDef = SettingDef::new("settings-log-spans", "settings-log-spans-description");

impl SettingsView {
    pub(super) fn diagnostics_page(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingPage {
        let logging = Self::logging_group(keywords);
        let advanced = Self::advanced_logging_group(keywords);
        SettingPage::new(translate!("settings-diagnostics"))
            .header_style(&page_header_style())
            .group(logging)
            .group(advanced)
    }

    /// The common logging settings: level, rotation and retention.
    fn logging_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingGroup {
        SettingGroup::new()
            .title(translate!("settings-logging"))
            .item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        cx,
                        "logging-level",
                        LOG_LEVEL,
                        AppState::config(cx).logging.level,
                        vec![
                            LoggingLevel::Off,
                            LoggingLevel::Error,
                            LoggingLevel::Warn,
                            LoggingLevel::Info,
                            LoggingLevel::Debug,
                            LoggingLevel::Trace,
                        ],
                        |config, value| config.level = value,
                    )
                })
                .keywords(keywords(
                    LOG_LEVEL.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        cx,
                        "logging-rotation",
                        LOG_ROTATION,
                        AppState::config(cx).logging.rotation,
                        RotationType::ALL.to_vec(),
                        |config, value| config.rotation = value,
                    )
                })
                .keywords(keywords(
                    LOG_ROTATION.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .item(
                SettingItem::render(|_, _, cx| {
                    let current = AppState::config(cx).logging.max_log_files;
                    let mut options = vec![1, 3, 5, 10, 20, 50];
                    if !options.contains(&current) {
                        options.push(current);
                        options.sort_unstable();
                    }
                    Self::render_logging_choice(
                        cx,
                        "logging-retention",
                        LOG_RETENTION,
                        current,
                        options,
                        |config, value| config.max_log_files = value,
                    )
                })
                .keywords(keywords(
                    LOG_RETENTION.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
    }

    /// Rarely needed logging options, kept apart so they don't crowd the common ones.
    fn advanced_logging_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> SettingGroup {
        SettingGroup::new()
            .title(translate!("settings-advanced"))
            .description(translate!("settings-advanced-description"))
            .item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        cx,
                        "logging-format",
                        LOG_FORMAT,
                        AppState::config(cx).logging.format,
                        LoggingFormat::ALL.to_vec(),
                        |config, value| config.format = value,
                    )
                })
                .keywords(keywords(
                    LOG_FORMAT.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .item(
                SettingItem::render(|_, _, cx| Self::render_span_events_item(cx)).keywords(keywords({
                    let mut terms =
                        LOG_SPANS.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]);
                    terms.extend([
                        translate!("settings-log-spans-new"),
                        translate!("settings-log-spans-enter"),
                        translate!("settings-log-spans-exit"),
                        translate!("settings-log-spans-close"),
                    ]);
                    terms
                })),
            )
    }

    /// One checkbox per span event, so each can be turned on or off on its own.
    fn render_span_events_item(cx: &App) -> AnyElement {
        let current = AppState::config(cx).logging.tracing_span;
        let events = [
            (
                "logging-span-new",
                TracingSpan::NEW,
                translate!("settings-log-spans-new"),
            ),
            (
                "logging-span-enter",
                TracingSpan::ENTER,
                translate!("settings-log-spans-enter"),
            ),
            (
                "logging-span-exit",
                TracingSpan::EXIT,
                translate!("settings-log-spans-exit"),
            ),
            (
                "logging-span-close",
                TracingSpan::CLOSE,
                translate!("settings-log-spans-close"),
            ),
        ];
        let checkboxes = events
            .into_iter()
            .fold(h_flex().gap_3(), |row, (id, event, label)| {
                row.child(
                    Checkbox::new(id)
                        .label(label)
                        .checked(current.contains(event))
                        .on_click(move |checked, window, cx| {
                            let mut logging = AppState::config(cx).logging.clone();
                            if *checked {
                                logging.tracing_span |= event;
                            } else {
                                logging.tracing_span &= !event;
                            }
                            debug!(span_events = %logging.tracing_span, "Updating span events");
                            Self::apply_logging(logging, window, cx);
                        }),
                )
            });
        setting_row(cx, LOG_SPANS.title(), LOG_SPANS.description(), checkboxes)
    }

    fn render_logging_choice<T>(
        cx: &App,
        id: &'static str,
        def: SettingDef,
        current: T,
        options: Vec<T>,
        update: fn(&mut watch_tower_config::LoggingConfig, T),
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
            move |value, window, cx| {
                let mut logging = AppState::config(cx).logging.clone();
                update(&mut logging, value);
                Self::apply_logging(logging, window, cx);
            },
        )
    }

    /// Applies new logging settings, telling the user if the logger couldn't restart.
    fn apply_logging(logging: watch_tower_config::LoggingConfig, window: &mut Window, cx: &mut App) {
        if let Err(err) = AppState::set_logging(logging, cx) {
            let error = snafu::Report::from_error(err).to_string();
            let message = translate!("settings-logging-failed", { "error" => error });
            window.push_notification(Notification::error(message), cx);
        }
    }
}
