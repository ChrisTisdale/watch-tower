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
use super::widgets::{SettingDef, TitledGroup, choice_row, setting_row};
use super::{SettingsView, page_header_style};
use crate::controls::readable;
use crate::notice::Notice;
use crate::state::AppState;
use crate::style::CONTROL_WIDTH;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::setting::{SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Window, div, text};
use tracing::debug;
use watch_tower_config::{
    LogSizeLimit, LoggingConfig, LoggingFormat, LoggingLevel, RotationType, TimestampFormat, TracingSpan,
};
use watch_tower_localization::translate;

const LOG_LEVEL: SettingDef = SettingDef::titled("settings-log-level");
const LOG_ROTATION: SettingDef = SettingDef::titled("settings-log-rotation");
const LOG_SIZE_LIMIT: SettingDef = SettingDef::titled("settings-log-size-limit");
const LOG_RETENTION: SettingDef = SettingDef::titled("settings-log-retention");
const LOG_FORMAT: SettingDef = SettingDef::titled("settings-log-format");
const TIMESTAMP_FORMAT: SettingDef = SettingDef::new(
    "settings-log-timestamp-format",
    "settings-log-timestamp-format-description",
);
const LOG_SPANS: SettingDef = SettingDef::new("settings-log-spans", "settings-log-spans-description");
const LOG_FOLDER: SettingDef = SettingDef::new("settings-log-folder", "settings-log-folder-description");

const TIMESTAMP_CODES_URL: &str = "https://docs.rs/jiff/1/jiff/fmt/strtime/index.html#conversion-specifications";

struct TimestampInputHolder {
    input: Entity<InputState>,
    _subscription: gpui_kit::Subscription,
}

impl SettingsView {
    pub(super) fn diagnostics_page(
        keywords: &impl Fn(Vec<String>) -> Vec<&'static str>,
        flat: bool,
        cx: &App,
    ) -> SettingPage {
        let logging = Self::logging_group(keywords, cx);
        let advanced = Self::advanced_logging_group(keywords);
        SettingPage::new(translate!("settings-diagnostics"))
            .header_style(&page_header_style())
            .group(logging.build(flat))
            .group(advanced.build(flat))
    }

    fn logging_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>, cx: &App) -> TitledGroup {
        let group = TitledGroup::new(translate!("settings-logging"))
            .with_item(
                SettingItem::render(|_, _, cx| Self::render_log_level_item(cx)).keywords(keywords(
                    LOG_LEVEL.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .with_item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        "logging-rotation",
                        &LOG_ROTATION,
                        AppState::config(cx).logging.rotation,
                        RotationType::ALL.to_vec(),
                        |config, value| config.rotation = value,
                    )
                })
                .keywords(keywords(
                    LOG_ROTATION.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            );
        let group = if AppState::config(cx).logging.rotation.uses_size() {
            group.with_item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        "logging-size-limit",
                        &LOG_SIZE_LIMIT,
                        AppState::config(cx).logging.max_log_size,
                        LogSizeLimit::ALL.to_vec(),
                        |config, value| config.max_log_size = value,
                    )
                })
                .keywords(keywords(
                    LOG_SIZE_LIMIT.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
        } else {
            group
        };
        group
            .with_item(
                SettingItem::render(|_, _, cx| {
                    let current = AppState::config(cx).logging.max_log_files;
                    let mut options = vec![1, 3, 5, 10, 20, 50];
                    if !options.contains(&current) {
                        options.push(current);
                        options.sort_unstable();
                    }
                    Self::render_logging_choice(
                        "logging-retention",
                        &LOG_RETENTION,
                        current,
                        options,
                        |config, value| config.max_log_files = value,
                    )
                })
                .keywords(keywords(
                    LOG_RETENTION.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .with_item(
                SettingItem::render(|_, _, cx| Self::render_log_folder_item(cx)).keywords(keywords(
                    LOG_FOLDER.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
    }

    fn render_log_level_item(cx: &App) -> AnyElement {
        let description = LoggingConfig::level_is_overridden().then(|| translate!("settings-log-level-overridden"));
        choice_row(
            "logging-level",
            LOG_LEVEL.title(),
            description,
            AppState::config(cx).logging.level,
            vec![
                LoggingLevel::Off,
                LoggingLevel::Error,
                LoggingLevel::Warn,
                LoggingLevel::Info,
                LoggingLevel::Debug,
                LoggingLevel::Trace,
            ],
            |level, window, cx| {
                let mut logging = AppState::config(cx).logging.clone();
                logging.level = level;
                let ignored = LoggingConfig::ignore_level_override(true);
                if !Self::apply_logging(logging, window, cx) {
                    LoggingConfig::ignore_level_override(ignored);
                }
            },
        )
    }

    fn render_log_folder_item(cx: &App) -> AnyElement {
        let folder = AppState::log_folder(cx);
        let muted = readable(cx.theme().muted_foreground, cx);
        let shown = folder.as_ref().map_or_else(
            || translate!("settings-log-folder-unknown"),
            |folder| folder.display().to_string(),
        );
        setting_row(
            LOG_FOLDER.title(),
            LOG_FOLDER.description(),
            v_flex()
                .w(CONTROL_WIDTH)
                .gap_1()
                .child(div().text_xs().text_color(muted).child(text!(shown)))
                .when_some(folder, |column, folder| {
                    column.child(
                        h_flex().child(
                            Button::new("logging-open-folder")
                                .small()
                                .outline()
                                .label(translate!("settings-log-folder-open"))
                                .on_click(move |_, _, cx| {
                                    debug!(path = %folder.display(), "Opening the log folder");
                                    cx.open_with_system(&folder);
                                }),
                        ),
                    )
                }),
        )
    }

    fn advanced_logging_group(keywords: &impl Fn(Vec<String>) -> Vec<&'static str>) -> TitledGroup {
        TitledGroup::new(translate!("settings-advanced"))
            .with_description(translate!("settings-advanced-description"))
            .with_item(
                SettingItem::render(|_, _, cx| {
                    Self::render_logging_choice(
                        "logging-format",
                        &LOG_FORMAT,
                        AppState::config(cx).logging.format,
                        LoggingFormat::ALL.to_vec(),
                        |config, value| config.format = value,
                    )
                })
                .keywords(keywords(
                    LOG_FORMAT.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .with_item(
                SettingItem::render(|_, window, cx| Self::render_timestamp_format_item(window, cx)).keywords(keywords(
                    TIMESTAMP_FORMAT.terms(&[translate!("settings-diagnostics"), translate!("settings-logging")]),
                )),
            )
            .with_item(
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
        setting_row(LOG_SPANS.title(), LOG_SPANS.description(), checkboxes)
    }

    fn render_logging_choice<T>(
        id: &'static str,
        def: &SettingDef,
        current: T,
        options: Vec<T>,
        update: fn(&mut LoggingConfig, T),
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
            move |value, window, cx| {
                let mut logging = AppState::config(cx).logging.clone();
                update(&mut logging, value);
                Self::apply_logging(logging, window, cx);
            },
        )
    }

    fn render_timestamp_format_item(window: &mut Window, cx: &mut App) -> AnyElement {
        let configured = AppState::config(cx).logging.timestamp_format.clone();
        let holder = window.use_keyed_state("logging-timestamp-format", cx, move |window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(configured.as_str().to_owned())
                    .placeholder(TimestampFormat::DEFAULT)
            });
            let subscription = cx.subscribe_in(
                &input,
                window,
                |_, input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        if let Ok(format) = input.read(cx).value().parse::<TimestampFormat>() {
                            let mut logging = AppState::config(cx).logging.clone();
                            if logging.timestamp_format != format {
                                debug!(
                                    format = format.as_str(),
                                    "Updating the log timestamp format"
                                );
                                logging.timestamp_format = format;
                                Self::apply_logging(logging, window, cx);
                            }
                        }
                        cx.refresh_windows();
                    }
                },
            );
            TimestampInputHolder {
                input,
                _subscription: subscription,
            }
        });
        let input = holder.read(cx).input.clone();
        let invalid = input.read(cx).value().parse::<TimestampFormat>().is_err();
        let danger = cx.theme().danger;
        setting_row(
            TIMESTAMP_FORMAT.title(),
            TIMESTAMP_FORMAT.description(),
            v_flex()
                .w(CONTROL_WIDTH)
                .gap_1()
                .child(
                    Input::new(&input)
                        .aria_label(TIMESTAMP_FORMAT.title())
                        .when(invalid, |input| input.border_color(danger)),
                )
                .when(invalid, |column| {
                    column.child(
                        div()
                            .text_xs()
                            .text_color(readable(danger, cx))
                            .child(LiveRegion::new(
                                "logging-timestamp-invalid",
                                translate!("settings-log-timestamp-format-invalid"),
                            )),
                    )
                })
                .child(
                    h_flex().child(
                        Button::new("logging-timestamp-codes")
                            .link()
                            .xsmall()
                            .label(translate!("settings-log-timestamp-format-codes"))
                            .on_click(|_, _, cx| {
                                debug!(
                                    url = TIMESTAMP_CODES_URL,
                                    "Opening the list of timestamp format codes"
                                );
                                cx.open_url(TIMESTAMP_CODES_URL);
                            }),
                    ),
                ),
        )
    }

    fn apply_logging(logging: LoggingConfig, window: &mut Window, cx: &mut App) -> bool {
        let result = AppState::set_logging(logging, cx);
        let applied = result.is_ok();
        if let Err(err) = result {
            let error = snafu::Report::from_error(err).to_string();
            let message = translate!("settings-logging-failed", { "error" => error });
            Notice::error(message).show(window, cx);
        }
        applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{KeyUpEvent, Keystroke, TestAppContext};

    #[gpui_kit::test]
    fn the_size_limit_shows_only_when_size_is_used(cx: &TestAppContext) {
        for &rotation in RotationType::ALL {
            let mut config = watch_tower_config::AppConfig::default();
            config.config_mut().logging.rotation = rotation;
            let titles = std::cell::RefCell::new(Vec::new());
            cx.update(|cx| {
                cx.set_global(AppState::new(config));
                let _page = SettingsView::diagnostics_page(
                    &|terms| {
                        titles.borrow_mut().extend(terms);
                        Vec::new()
                    },
                    false,
                    cx,
                );
            });
            assert!(titles.borrow().contains(&LOG_ROTATION.title()));
            assert_eq!(
                titles.borrow().contains(&LOG_SIZE_LIMIT.title()),
                rotation != RotationType::Daily
            );
        }
    }

    struct TestView;

    impl Render for TestView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(SettingsView::render_timestamp_format_item(window, cx))
        }
    }

    #[gpui_kit::test]
    fn the_timestamp_codes_link_opens_with_the_keyboard(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_global(crate::test_support::app_state(tmp.path())));
        let (_, cx) = cx.add_window_view(|_, _| TestView);
        cx.simulate_accessibility_activation();
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // The info button, the field, then the link.
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.focus_next(cx);
            window.focus_next(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").expect("a valid key"),
        });

        assert_eq!(cx.opened_url().as_deref(), Some(TIMESTAMP_CODES_URL));
    }
}
