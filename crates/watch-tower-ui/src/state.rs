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

use crate::commands::shortcuts;
use crate::highlight_engine::{CompiledHighlightRule, recompile_highlight_rules};
use crate::rule_color::HighlightPalette;
use crate::theme;
use crate::theme::level_colors::LevelColors;
use bitflags::bitflags;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Global, Task};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, error, info, trace};
use watch_tower_config::{
    AppConfig, AppDirectories, Config, ConfigLoadProblem, LogViewConfig, LoggingConfig, LoggingError,
};

bitflags! {
    /// What a settings change touches beyond saving and redrawing, so
    /// [`AppState::update`] applies just that.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Changed: u8 {
        /// The theme choice: apply the theme again.
        const THEME = 1;
        /// The highlight rules: recompile the rules that changed. The redraw
        /// then styles every open view with them.
        const HIGHLIGHT = 1 << 1;
        /// The language, number format or line number grouping: configure
        /// localization again and rebuild the menus in the new language.
        const LOCALE = 1 << 2;
        /// The keyboard shortcuts: bind the keys again.
        const SHORTCUTS = 1 << 3;
    }
}

/// How long after the last settings change the configuration is saved.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

/// The configuration and what is derived from it, shared as a GPUI global.
/// Settings change through [`Self::update`] (or [`Self::set_logging`]), which
/// also saves and redraws.
#[derive(Debug)]
pub struct AppState {
    config: AppConfig,
    /// The configured highlight rules, compiled. Shared with the views, which
    /// take a cheap clone each frame.
    highlight_rules: Arc<[CompiledHighlightRule]>,
    system_is_dark: Option<bool>,
    /// Log level text colors of the applied theme.
    level_colors: LevelColors,
    /// A change hasn't been written to the configuration file yet.
    save_pending: bool,
    /// The debounced save; replacing it cancels the earlier one.
    save_task: Option<Task<()>>,
    /// Where the configuration is saved; the user's directories when `None`.
    save_dirs: Option<AppDirectories>,
}

impl AppState {
    #[must_use]
    pub fn new(config: AppConfig) -> Self {
        info!("Initializing AppState");
        let highlight_rules: Arc<[CompiledHighlightRule]> =
            recompile_highlight_rules(&[], &config.config().highlight_rules).into();
        debug!(
            appearance = ?config.appearance(),
            rules = highlight_rules.len(),
            "AppState initialized"
        );
        Self {
            config,
            highlight_rules,
            system_is_dark: None,
            level_colors: LevelColors::default(),
            save_pending: false,
            save_task: None,
            save_dirs: None,
        }
    }

    /// The state for `config`, saved in `dirs` instead of the user's directories.
    #[cfg(test)]
    fn saving_in(config: AppConfig, dirs: AppDirectories) -> Self {
        Self {
            save_dirs: Some(dirs),
            ..Self::new(config)
        }
    }

    /// The current settings.
    #[must_use]
    pub fn config(cx: &App) -> &Config {
        cx.global::<Self>().config.config()
    }

    /// The log view settings.
    #[must_use]
    pub fn log_view(cx: &App) -> &LogViewConfig {
        &cx.global::<Self>().config.config().log_view
    }

    /// The compiled highlight rules, in order. Rules with an invalid pattern
    /// are left out.
    #[must_use]
    pub fn highlight_rules(cx: &App) -> Arc<[CompiledHighlightRule]> {
        Arc::clone(&cx.global::<Self>().highlight_rules)
    }

    /// Log level text colors of the applied theme.
    #[must_use]
    pub fn level_colors(cx: &App) -> LevelColors {
        cx.global::<Self>().level_colors
    }

    /// The colors highlight rules resolve against: the current theme's, with
    /// its log level colors.
    #[must_use]
    pub fn highlight_palette(cx: &App) -> HighlightPalette {
        HighlightPalette::new(cx.theme(), Self::level_colors(cx))
    }

    /// Whether the system appearance was dark when the theme was last applied.
    #[must_use]
    pub fn system_is_dark(cx: &App) -> Option<bool> {
        cx.global::<Self>().system_is_dark
    }

    /// Why the configuration file couldn't be used at startup, if it couldn't.
    #[must_use]
    pub fn load_problem(cx: &App) -> Option<ConfigLoadProblem> {
        cx.global::<Self>().config.load_problem().cloned()
    }

    /// Records the system appearance the theme is chosen for.
    pub fn set_system_is_dark(is_dark: bool, cx: &mut App) {
        cx.global_mut::<Self>().system_is_dark = Some(is_dark);
    }

    /// Records the log level colors of the applied theme.
    pub fn set_level_colors(level_colors: LevelColors, cx: &mut App) {
        cx.global_mut::<Self>().level_colors = level_colors;
    }

    /// Changes the settings with `update`, applies what `changed` names,
    /// schedules a save and redraws every window.
    pub fn update(cx: &mut App, changed: Changed, update: impl FnOnce(&mut Config)) {
        let state = cx.global_mut::<Self>();
        update(state.config.config_mut());
        if changed.contains(Changed::HIGHLIGHT) {
            state.highlight_rules = recompile_highlight_rules(
                &state.highlight_rules,
                &state.config.config().highlight_rules,
            )
            .into();
            debug!(
                compiled = state.highlight_rules.len(),
                configured = state.config.config().highlight_rules.len(),
                "Highlight rules recompiled"
            );
        }
        if changed.contains(Changed::LOCALE) {
            let locale = &state.config.config().locale;
            info!(?locale, "Applying locale settings");
            watch_tower_localization::configure(
                locale.locale.as_deref(),
                locale.number_format(),
                locale.group_line_numbers,
            );
        }
        Self::schedule_save(cx);
        if changed.contains(Changed::THEME) {
            theme::apply_configured_theme(cx);
        }
        if changed.contains(Changed::SHORTCUTS) {
            info!(shortcuts = ?Self::config(cx).shortcuts, "Binding changed keyboard shortcuts");
            shortcuts::apply(cx);
        } else if changed.contains(Changed::LOCALE) {
            // The menus are built with the display language.
            crate::commands::menus::rebuild(cx);
        }
        cx.refresh_windows();
    }

    /// Applies and saves the logging settings. If they can't be applied, the
    /// previous settings stay in effect.
    ///
    /// # Errors
    /// Returns [`LoggingError`] if the logger can't be reconfigured.
    pub fn set_logging(logging: LoggingConfig, cx: &mut App) -> Result<(), LoggingError> {
        let state = cx.global_mut::<Self>();
        let previous = std::mem::replace(&mut state.config.config_mut().logging, logging);
        let result = state.config.reconfigure_logging();
        if let Err(err) = &result {
            state.config.config_mut().logging = previous;
            error!(error = %err, "Failed to update the logging settings");
        } else {
            Self::schedule_save(cx);
        }
        cx.refresh_windows();
        result
    }

    /// Saves the configuration [`SAVE_DEBOUNCE`] after the last change, so a
    /// burst of changes, such as repeated zoom steps, writes the file once.
    /// [`Self::flush_save`] writes a pending change at once, on quit.
    fn schedule_save(cx: &mut App) {
        trace!("Scheduling a configuration save");
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            cx.update(Self::flush_save);
        });
        let state = cx.global_mut::<Self>();
        state.save_pending = true;
        // Replacing the task cancels the save scheduled before it.
        state.save_task = Some(task);
    }

    /// Writes the configuration now if a change hasn't been saved yet.
    pub fn flush_save(cx: &mut App) {
        let state = cx.global_mut::<Self>();
        if !std::mem::take(&mut state.save_pending) {
            return;
        }
        trace!("Saving the configuration");
        let saved = state.save_dirs.as_ref().map_or_else(
            || state.config.save_config(),
            |dirs| state.config.save_config_in(dirs),
        );
        if let Err(err) = saved {
            error!(error = %err, "Failed to save the configuration");
        } else {
            debug!("Configuration saved");
        }
    }

    /// Saves a pending configuration change when the application quits.
    pub fn flush_on_quit(cx: &App) {
        cx.on_app_quit(|cx| {
            Self::flush_save(cx);
            std::future::ready(())
        })
        .detach();
    }
}

impl Global for AppState {}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn records_the_system_appearance_and_load_problem(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| cx.set_global(AppState::new(AppConfig::default())));
        assert_eq!(cx.update(|cx| AppState::load_problem(cx)), None);
        assert_eq!(cx.update(|cx| AppState::system_is_dark(cx)), None);
        cx.update(|cx| AppState::set_system_is_dark(true, cx));
        assert_eq!(cx.update(|cx| AppState::system_is_dark(cx)), Some(true));
        assert_eq!(
            cx.update(|cx| AppState::config(cx)
                .appearance
                .effective_theme(true)
                .to_owned()),
            "Catppuccin Macchiato"
        );
    }

    #[gpui_kit::test]
    fn updates_are_saved_once_after_a_pause(cx: &gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let dirs = AppDirectories {
            config_dir: tmp.path().join("config"),
            log_dir: tmp.path().join("logs"),
            state_dir: tmp.path().join("state"),
        };
        let saved = dirs.config_dir.join(watch_tower_config::GLOBAL_CONFIG_FILE);
        cx.update(|cx| cx.set_global(AppState::saving_in(AppConfig::default(), dirs)));

        for size in [14, 15, 16] {
            cx.update(|cx| {
                AppState::update(cx, Changed::empty(), |config| {
                    config.log_view.font_size = size;
                });
            });
        }
        assert_eq!(
            cx.update(|cx| AppState::log_view(cx).clamped_font_size()),
            16
        );
        assert!(!saved.exists(), "the save waits for changes to pause");

        cx.executor().advance_clock(SAVE_DEBOUNCE);
        cx.run_until_parked();
        let text = std::fs::read_to_string(&saved).expect("saved");
        assert!(text.contains("font_size = 16"), "{text}");
    }

    #[gpui_kit::test]
    fn highlight_changes_recompile_the_rules(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| cx.set_global(AppState::new(AppConfig::default())));
        let rules_before = cx.update(|cx| AppState::highlight_rules(cx).len());
        assert_eq!(rules_before, 2, "the default rules are compiled");

        for pattern in ["W", "WA", "WARN"] {
            cx.update(|cx| {
                AppState::update(cx, Changed::HIGHLIGHT, |config| {
                    let rules = &mut config.highlight_rules;
                    rules.retain(|rule| rule.id != "typed");
                    rules.push(watch_tower_config::HighlightRuleConfig {
                        id: "typed".to_owned(),
                        name: "Typed".to_owned(),
                        pattern: pattern.to_owned(),
                        enabled: true,
                        ..rules[0].clone()
                    });
                });
            });
        }
        let rules = cx.update(|cx| AppState::highlight_rules(cx));
        assert_eq!(rules.len(), rules_before + 1);
        assert_eq!(rules[2].config.pattern, "WARN");

        // An invalid pattern is kept in the settings but left out of the rules.
        cx.update(|cx| {
            AppState::update(cx, Changed::HIGHLIGHT, |config| {
                config.highlight_rules[2].pattern = "(WARN".to_owned();
            });
        });
        assert_eq!(
            cx.update(|cx| AppState::highlight_rules(cx).len()),
            rules_before
        );
        assert_eq!(
            cx.update(|cx| AppState::config(cx).highlight_rules.len()),
            rules_before + 1
        );
    }

    #[test]
    fn app_state_initializes_and_compiles_rules() {
        let mut config = AppConfig::default();
        config.config_mut().highlight_rules = vec![watch_tower_config::HighlightRuleConfig {
            id: "test-err".to_owned(),
            name: "Errors".to_owned(),
            name_key: None,
            pattern: "ERR".to_owned(),
            match_options: watch_tower_config::MatchOptions {
                is_regex: false,
                case_sensitive: false,
            },
            enabled: true,
            foreground: Some("#FF0000".to_owned()),
            background: None,
            bold: true,
            scope: watch_tower_config::HighlightScope::Row,
        }];

        let state = AppState::new(config);
        assert_eq!(state.highlight_rules.len(), 1);
        let palette = HighlightPalette::from_theme(&gpui_kit::component::ThemeColor::default());
        let style =
            crate::highlight_engine::resolve_row_style("An error occurred: ERR", &state.highlight_rules, &palette);
        assert!(style.bold);
        assert!(style.foreground.is_some());
    }

    #[gpui_kit::test]
    fn a_pending_save_is_written_when_flushed(cx: &gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let dirs = AppDirectories {
            config_dir: tmp.path().join("config"),
            log_dir: tmp.path().join("logs"),
            state_dir: tmp.path().join("state"),
        };
        let saved = dirs.config_dir.join(watch_tower_config::GLOBAL_CONFIG_FILE);
        cx.update(|cx| cx.set_global(AppState::saving_in(AppConfig::default(), dirs)));
        cx.update(AppState::flush_save);
        assert!(!saved.exists(), "nothing changed, so nothing is written");

        cx.update(|cx| {
            AppState::update(cx, Changed::HIGHLIGHT, |config| {
                config.log_view.follow_tail = false;
                config.highlight_rules[0].pattern = "FAILED".to_owned();
            });
        });
        cx.update(AppState::flush_save);
        let text = std::fs::read_to_string(&saved).expect("saved");
        assert!(text.contains("follow_tail = false"), "{text}");
        assert!(text.contains("pattern = \"FAILED\""), "{text}");
    }
}
