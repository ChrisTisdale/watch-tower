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

//! The theme that follows the desktop: on KDE Plasma, the color scheme and
//! fonts set in System Settings, with the shapes of its Breeze style.

use crate::state::AppState;
use crate::style::{installed_font_families, match_installed_font};
use crate::theme::mono_font::MONO_FONT_FAMILY;
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode};
use gpui_kit::{App, Hsla};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tracing::{debug, error, info};
use watch_tower_config::ThemeSource;
use watch_tower_config::error_field;
use watch_tower_platform::plasma::{self, PlasmaLook};
use watch_tower_tail::watcher::start_watcher;

const THEME_NAME: &str = "KDE Plasma";

const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// How much of the text color Breeze mixes into a surface to draw a line on it.
const FRAME_CONTRAST: u8 = 20;

#[must_use]
pub fn is_available() -> bool {
    plasma::is_plasma()
}

#[must_use]
pub fn theme_source(cx: &App) -> ThemeSource {
    AppState::config(cx)
        .appearance
        .theme
        .mode
        .resolve(is_available())
}

#[must_use]
pub fn is_followed(cx: &App) -> bool {
    theme_source(cx) == ThemeSource::Desktop
}

pub fn load(cx: &App) -> Option<ThemeConfig> {
    let look = plasma::look()?;
    let installed = installed_font_families(cx);
    let theme = theme_config(&look, installed)
        .inspect_err(|err| {
            error!(
                error = error_field(err),
                "Couldn't make a theme of the Plasma color scheme"
            );
        })
        .ok()?;

    debug!(%look, "Read the Plasma look");
    Some(theme)
}

fn is_applied(cx: &App) -> bool {
    Theme::global(cx).theme_name() == THEME_NAME
}

/// The background of the bars around the content. Plasma sets them apart from
/// it; the other themes draw both alike.
#[must_use]
pub fn bar_background(cx: &App) -> Hsla {
    let theme = Theme::global(cx);
    if is_applied(cx) {
        theme.status_bar
    } else {
        theme.background
    }
}

/// Undoes what only the desktop's theme sets, before another theme is
/// applied: a theme that doesn't name a font or radius keeps the current one.
pub fn reset_shared_settings(cx: &mut App) {
    if !is_applied(cx) {
        return;
    }

    let theme = Theme::global_mut(cx);
    let defaults = Theme::default();
    theme.font_family = defaults.font_family;
    theme.mono_font_family = MONO_FONT_FAMILY.into();
    theme.radius = defaults.radius;
    theme.radius_lg = defaults.radius_lg;
    theme.shadow = defaults.shadow;
}

/// Applies the theme again whenever the desktop's settings change.
pub fn watch(cx: &App) {
    let changed = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let watchers: Vec<_> = plasma::settings_files()
        .iter()
        .filter_map(|file| start_watcher(file, &changed, &failed, false))
        .collect();

    if watchers.is_empty() {
        return;
    }

    cx.spawn(async move |cx| {
        // The watches last as long as their watchers.
        let _watchers = watchers;
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            if changed.swap(false, Ordering::AcqRel) {
                cx.update(|cx| {
                    if is_followed(cx) {
                        info!("The desktop's settings changed");
                        super::apply_configured_theme(cx);
                    }
                });
            }
        }
    })
    .detach();
}

fn theme_config(look: &PlasmaLook, installed: &[String]) -> serde_json::Result<ThemeConfig> {
    let PlasmaLook {
        window,
        view,
        button,
        header,
        selection,
        ..
    } = look;

    let mode = if view.background.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };

    let color = |color: plasma::Rgb| color.to_string();
    let line = window.background.mix(window.foreground, FRAME_CONTRAST);
    let hovered = |surface: plasma::Rgb| color(surface.mix(look.hover, 25));
    let pressed = |surface: plasma::Rgb| color(surface.mix(look.hover, 40));

    let colors: HashMap<&str, String> = [
        ("background", color(view.background)),
        ("foreground", color(view.foreground)),
        ("border", color(line)),
        (
            "input.border",
            color(button.background.mix(button.foreground, 30)),
        ),
        ("ring", color(look.focus)),
        ("caret", color(view.foreground)),
        ("link", color(look.link)),
        (
            "selection.background",
            color(view.background.mix(selection.background, 45)),
        ),
        ("muted.background", color(look.view_alternate)),
        ("muted.foreground", color(look.inactive)),
        ("accent.background", hovered(window.background)),
        ("accent.foreground", color(window.foreground)),
        ("popover.background", color(window.background)),
        ("popover.foreground", color(window.foreground)),
        ("primary.background", color(selection.background)),
        ("primary.foreground", color(selection.foreground)),
        ("secondary.background", color(button.background)),
        ("secondary.foreground", color(button.foreground)),
        ("secondary.hover.background", hovered(button.background)),
        ("secondary.active.background", pressed(button.background)),
        ("button.background", color(button.background)),
        ("button.foreground", color(button.foreground)),
        ("button.hover.background", hovered(button.background)),
        ("button.active.background", pressed(button.background)),
        ("danger.background", color(look.negative)),
        ("warning.background", color(look.neutral)),
        ("success.background", color(look.positive)),
        ("info.background", color(look.link)),
        ("base.red", color(look.negative)),
        ("base.yellow", color(look.neutral)),
        ("base.green", color(look.positive)),
        ("base.blue", color(look.link)),
        ("title_bar.background", color(header.background)),
        ("title_bar.border", color(line)),
        ("tab_bar.background", color(window.background)),
        ("tab.active.background", color(window.background)),
        ("tab.active.foreground", color(window.foreground)),
        ("tab.foreground", color(look.inactive)),
        ("status_bar.background", color(window.background)),
        ("sidebar.background", color(window.background)),
        ("sidebar.foreground", color(window.foreground)),
        ("group_box.background", color(window.background)),
        ("list.even.background", color(look.view_alternate)),
        ("list.hover.background", hovered(view.background)),
        (
            "switch.background",
            color(button.background.mix(button.foreground, 30)),
        ),
        ("switch.thumb.background", color(selection.foreground)),
        ("scrollbar.background", format!("{}00", view.background)),
        (
            "scrollbar.thumb.background",
            color(view.background.mix(view.foreground, 35)),
        ),
        ("scrollbar.thumb.hover.background", color(look.hover)),
    ]
    .into();

    serde_json::from_value(json!({
        "name": THEME_NAME,
        "mode": mode,
        "font.family": match_installed_font(&look.font, installed),
        "mono_font.family": match_installed_font(&look.fixed_font, installed),
        "radius": 5,
        "radius.lg": 5,
        "shadow": false,
        "colors": colors,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use plasma::{Rgb, Surface};

    fn look(view: u8, text: u8) -> PlasmaLook {
        let grey = |level| Rgb {
            red: level,
            green: level,
            blue: level,
        };

        let surface = Surface {
            background: grey(view),
            foreground: grey(text),
        };

        let blue = Rgb {
            red: 61,
            green: 174,
            blue: 233,
        };

        PlasmaLook {
            window: surface,
            view: surface,
            view_alternate: grey(view),
            button: surface,
            header: surface,
            selection: Surface {
                background: blue,
                foreground: grey(252),
            },
            inactive: grey(128),
            link: blue,
            negative: blue,
            neutral: blue,
            positive: blue,
            focus: blue,
            hover: blue,
            font: "noto sans".to_owned(),
            fixed_font: "Hack".to_owned(),
        }
    }

    #[test]
    fn the_theme_takes_the_schemes_colors_and_brightness() {
        let dark = theme_config(&look(20, 252), &[]).unwrap();
        assert_eq!(dark.mode, ThemeMode::Dark);
        assert_eq!(dark.colors.background.as_deref(), Some("#141414"));
        assert_eq!(dark.colors.primary.as_deref(), Some("#3daee9"));
        let light = theme_config(&look(255, 30), &[]).unwrap();
        assert_eq!(light.mode, ThemeMode::Light);
    }

    #[test]
    fn only_installed_fonts_are_named() {
        let theme = theme_config(&look(20, 252), &["Noto Sans".to_owned()]).unwrap();
        assert_eq!(theme.font_family.as_deref(), Some("Noto Sans"));
        assert_eq!(theme.mono_font_family, None);
    }
}
