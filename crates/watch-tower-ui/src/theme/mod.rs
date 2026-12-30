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

pub mod desktop;
pub mod level_colors;
pub mod mono_font;

use crate::state::AppState;
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString};
use level_colors::LevelColors;
use mono_font::MONO_FONT_FAMILY;
use std::path::PathBuf;
use std::rc::Rc;
use tracing::{debug, error, info, trace, warn};
use watch_tower_config::error_field;
use watch_tower_directories::app_dirs;
use watch_tower_localization::translate;

fn source_custom_themes_dir() -> Option<PathBuf> {
    match app_dirs() {
        Ok(dirs) => {
            let custom_themes = dirs.config_dir.join("themes");
            if custom_themes.exists() {
                Some(custom_themes)
            } else {
                trace!("No custom themes folder");
                None
            }
        }
        Err(err) => {
            debug!(
                error = error_field(&err),
                "No configuration folder to find custom themes in"
            );

            None
        }
    }
}

/// Sets the bundled font wherever GPUI's default may not be installed: for
/// monospace text, and on Linux for the rest of the interface too.
fn use_bundled_font(theme: &mut Theme) {
    theme.mono_font_family = MONO_FONT_FAMILY.into();
    if cfg!(target_os = "linux") {
        theme.font_family = MONO_FONT_FAMILY.into();
    }
}

/// Starts GPUI Kit with Watch Tower's own font.
///
/// The font is set first because GPUI Kit checks, as it starts, whether its
/// default font is installed, by looking up one that can't exist. GPUI logs
/// that as a warning. It doesn't check a font the application chose.
pub fn init_gpui_kit(cx: &mut App) {
    if let Err(err) = mono_font::register(cx) {
        error!(error = %err, "Couldn't load the bundled font");
        gpui_kit::init(cx);
        return;
    }

    let mut theme = Theme::default();
    use_bundled_font(&mut theme);
    cx.set_global(theme);
    gpui_kit::init(cx);

    // GPUI Kit only sets its default themes on a theme it made itself.
    let registry = ThemeRegistry::global(cx);
    let light = Rc::clone(registry.default_light_theme());
    let dark = Rc::clone(registry.default_dark_theme());
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(ThemeMode::Light, None, cx);
}

pub fn init_and_watch(cx: &mut App) {
    desktop::watch(cx);
    if let Some(dir) = source_custom_themes_dir() {
        info!(path = %dir.display(), "Watching the custom themes folder");
        let watched = dir.clone();
        let path = dir.clone();
        if let Err(err) = ThemeRegistry::watch_dir(dir, cx, move |cx| {
            load_bundled_themes(cx);
            debug!(
                path = %watched.display(),
                themes = ThemeRegistry::global(cx).themes().len(),
                "Reloaded the themes after the custom themes folder changed"
            );

            apply_configured_theme(cx);
        }) {
            load_bundled_themes(cx);
            error!(path = %path.display(), error = error_field(&*err), "Couldn't watch the custom themes folder");
        }
    } else {
        debug!("No custom themes directory found, using only bundled themes");
        load_bundled_themes(cx);
    }
}

pub fn load_bundled_themes(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for &(file, json) in crate::resources::THEMES {
        match registry.load_themes_from_str(json) {
            Ok(()) => trace!(file, "Loaded bundled theme file"),
            Err(err) => error!(
                file,
                error = error_field(&*err),
                "Couldn't parse a bundled theme file"
            ),
        }
    }
}

pub fn apply_configured_theme(cx: &mut App) {
    let is_dark = AppState::system_is_dark(cx).unwrap_or_else(|| ThemeMode::from(cx.window_appearance()).is_dark());
    apply_for_appearance(is_dark, cx);
}

pub fn apply_for_appearance(is_dark: bool, cx: &mut App) {
    AppState::set_system_is_dark(is_dark, cx);
    if desktop::is_followed(cx)
        && let Some(theme) = desktop::load(cx)
    {
        debug!(mode = ?theme.mode, "Applying the desktop's theme");
        AppState::set_level_colors(LevelColors::default(), cx);
        install(Rc::new(theme), cx);
        return;
    }

    let name = AppState::config(cx)
        .appearance
        .effective_theme(is_dark)
        .to_string();

    apply_theme_by_name(&name, cx);
}

pub fn apply_theme_by_name(name: &str, cx: &mut App) {
    let Some(theme_cfg) = ThemeRegistry::global(cx).themes().get(name).cloned() else {
        warn!(
            theme = name,
            "The configured theme isn't installed; keeping the current one"
        );

        return;
    };

    debug!(theme = name, mode = ?theme_cfg.mode, "Applying the theme");
    let level_colors = source_custom_themes_dir()
        .and_then(|dir| LevelColors::load(&dir, name))
        .unwrap_or_else(|| LevelColors::bundled(name));

    AppState::set_level_colors(level_colors, cx);
    desktop::reset_shared_settings(cx);
    install(theme_cfg, cx);
}

fn install(theme: Rc<ThemeConfig>, cx: &mut App) {
    let mode = theme.mode;
    let global_theme = Theme::global_mut(cx);
    match mode {
        ThemeMode::Light => global_theme.light_theme = theme,
        ThemeMode::Dark => global_theme.dark_theme = theme,
    }

    trace!("Theme global state updated; notifying theme change");
    Theme::change(mode, None, cx);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeOption {
    pub name: SharedString,
    pub label: SharedString,
}

#[must_use]
pub fn available_themes(cx: &App) -> Vec<ThemeOption> {
    ThemeRegistry::global(cx)
        .sorted_themes()
        .into_iter()
        .map(|cfg| {
            let mode_tag = if cfg.mode.is_dark() {
                translate!("theme-dark")
            } else {
                translate!("theme-light")
            };

            let label: SharedString =
                translate!("theme-option", { "name" => cfg.name.clone(), "mode" => mode_tag }).into();

            ThemeOption {
                name: cfg.name.clone(),
                label,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight_engine::{MIN_TEXT_CONTRAST, contrast_ratio, ensure_contrast};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{Hsla, TestAppContext};

    /// Text the app draws as each theme gives it, and on what.
    fn plain_text(theme: &Theme) -> [(&'static str, Hsla, Hsla); 2] {
        [
            (
                "foreground on background",
                theme.foreground,
                theme.background,
            ),
            ("active tab text", theme.foreground, theme.tab_active),
        ]
    }

    /// Text the app passes through `ensure_contrast` first.
    fn adjusted_text(theme: &Theme) -> [(&'static str, Hsla, Hsla); 7] {
        [
            (
                "muted on background",
                theme.muted_foreground,
                theme.background,
            ),
            (
                "muted on the tab bar",
                theme.muted_foreground,
                theme.tab_bar,
            ),
            (
                "muted on the title bar",
                theme.muted_foreground,
                theme.title_bar,
            ),
            ("warning on background", theme.warning, theme.background),
            ("danger on background", theme.danger, theme.background),
            (
                "the new matches tag",
                theme.primary_foreground,
                theme.primary,
            ),
            (
                "primary button text",
                theme.button_primary_foreground,
                theme.button_primary,
            ),
        ]
    }

    #[gpui_kit::test]
    fn every_bundled_theme_keeps_its_text_readable(cx: &TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| {
            init_gpui_kit(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
            load_bundled_themes(cx);
            let themes: Vec<_> = ThemeRegistry::global(cx)
                .sorted_themes()
                .into_iter()
                .cloned()
                .collect();

            assert!(themes.len() > 20, "the bundled themes loaded");
            let mut unreadable = Vec::new();
            for theme in themes {
                let name = theme.name.clone();
                install(theme, cx);
                let theme = cx.theme();
                for (role, text, background) in plain_text(theme) {
                    let ratio = contrast_ratio(text, background.opacity(1.0));
                    if ratio < MIN_TEXT_CONTRAST {
                        unreadable.push(format!("{name}: {role} is {ratio:.2}"));
                    }
                }

                for (role, text, background) in adjusted_text(theme) {
                    let shown = ensure_contrast(text, background, MIN_TEXT_CONTRAST);
                    let ratio = contrast_ratio(shown, background.opacity(1.0));
                    if ratio < MIN_TEXT_CONTRAST {
                        unreadable.push(format!("{name}: {role} is {ratio:.2} even adjusted"));
                    }
                }
            }

            assert!(
                unreadable.is_empty(),
                "text below {MIN_TEXT_CONTRAST}:1: {unreadable:#?}"
            );
        });
    }

    #[gpui_kit::test]
    fn gpui_kit_starts_with_the_bundled_font_and_its_default_themes(cx: &TestAppContext) {
        cx.update(|cx| {
            init_gpui_kit(cx);
            let registry = ThemeRegistry::global(cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.mono_font_family, MONO_FONT_FAMILY);
            #[cfg(target_os = "linux")]
            assert_eq!(theme.font_family, MONO_FONT_FAMILY);
            assert!(Rc::ptr_eq(
                &theme.light_theme,
                registry.default_light_theme()
            ));
            assert!(Rc::ptr_eq(&theme.dark_theme, registry.default_dark_theme()));
        });
    }
}
