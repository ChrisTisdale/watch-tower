/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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
use crate::notice::Notice;
use crate::rule_color::HighlightPalette;
use crate::theme;
use crate::theme::level_colors::LevelColors;
use bitflags::bitflags;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Global, Task};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, error, trace};
use watch_tower_config::error_field;
use watch_tower_config::{
    AppConfig, Config, ConfigError, ConfigLoadProblem, LogViewConfig, LoggingConfig, LoggingError, SearchConfig,
};
use watch_tower_directories::AppDirectories;
use watch_tower_localization::translate;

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

const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub struct AppState {
    config: AppConfig,
    highlight_rules: Arc<[CompiledHighlightRule]>,
    system_is_dark: Option<bool>,
    level_colors: LevelColors,
    save_pending: bool,
    save_task: Option<Task<()>>,
    save_dirs: Option<AppDirectories>,
    load_problem_reported: bool,
    save_problem_reported: bool,
}

impl AppState {
    #[must_use]
    pub fn new(config: AppConfig) -> Self {
        trace!("Initializing the application state");
        let highlight_rules: Arc<[CompiledHighlightRule]> =
            recompile_highlight_rules(&[], &config.config().highlight_rules).into();

        debug!(
            appearance = %config.appearance(),
            rules = highlight_rules.len(),
            "Application state ready"
        );

        Self {
            config,
            highlight_rules,
            system_is_dark: None,
            level_colors: LevelColors::default(),
            save_pending: false,
            save_task: None,
            save_dirs: None,
            load_problem_reported: false,
            save_problem_reported: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn saving_in(config: AppConfig, dirs: AppDirectories) -> Self {
        Self {
            save_dirs: Some(dirs),
            ..Self::new(config)
        }
    }

    #[must_use]
    pub fn config(cx: &App) -> &Config {
        cx.global::<Self>().config.config()
    }

    #[must_use]
    pub fn log_folder(cx: &App) -> Option<std::path::PathBuf> {
        let state = cx.global::<Self>();
        let dirs = state
            .save_dirs
            .as_ref()
            .or_else(|| watch_tower_directories::app_dirs().ok())?;

        Some(state.config.config().logging.log_directory(dirs))
    }

    #[must_use]
    pub fn log_view(cx: &App) -> &LogViewConfig {
        &cx.global::<Self>().config.config().log_view
    }

    #[must_use]
    pub fn search(cx: &App) -> &SearchConfig {
        &cx.global::<Self>().config.config().search
    }

    #[must_use]
    pub fn highlight_rules(cx: &App) -> Arc<[CompiledHighlightRule]> {
        Arc::clone(&cx.global::<Self>().highlight_rules)
    }

    #[must_use]
    pub fn level_colors(cx: &App) -> &LevelColors {
        &cx.global::<Self>().level_colors
    }

    #[must_use]
    pub fn highlight_palette(cx: &App) -> HighlightPalette {
        HighlightPalette::new(cx.theme(), Self::level_colors(cx).clone())
    }

    #[must_use]
    pub fn system_is_dark(cx: &App) -> Option<bool> {
        cx.global::<Self>().system_is_dark
    }

    /// The problem with the configuration file, if there is one to report.
    /// Only the first call returns it, so only one window reports it.
    pub fn take_load_problem(cx: &mut App) -> Option<ConfigLoadProblem> {
        let state = cx.global_mut::<Self>();
        if std::mem::replace(&mut state.load_problem_reported, true) {
            return None;
        }

        state.config.load_problem().cloned()
    }

    pub fn set_system_is_dark(is_dark: bool, cx: &mut App) {
        cx.global_mut::<Self>().system_is_dark = Some(is_dark);
    }

    pub fn set_level_colors(level_colors: LevelColors, cx: &mut App) {
        cx.global_mut::<Self>().level_colors = level_colors;
    }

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
            debug!(%locale, "Applying the locale settings");
            crate::locale::apply(locale);
        }

        Self::schedule_save(cx);
        if changed.contains(Changed::THEME) {
            theme::apply_configured_theme(cx);
        }

        if changed.contains(Changed::SHORTCUTS) {
            let shortcuts = &Self::config(cx).shortcuts;
            debug!(
                changed = shortcuts.iter().count(),
                "Binding the changed keyboard shortcuts"
            );

            trace!(%shortcuts, "Keyboard shortcuts");
            shortcuts::apply(cx);
        } else if changed.contains(Changed::LOCALE) {
            crate::commands::menus::rebuild(cx);
        }

        cx.refresh_windows();
    }

    pub fn set_logging(logging: LoggingConfig, cx: &mut App) -> Result<(), LoggingError> {
        let state = cx.global_mut::<Self>();
        let previous = std::mem::replace(&mut state.config.config_mut().logging, logging);
        let result = state.config.reconfigure_logging();
        if let Err(err) = &result {
            state.config.config_mut().logging = previous;
            error!(
                error = error_field(err),
                "Couldn't apply the logging settings; keeping the previous ones"
            );
        } else {
            Self::schedule_save(cx);
        }

        cx.refresh_windows();
        result
    }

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

    pub fn flush_save(cx: &mut App) {
        let state = cx.global_mut::<Self>();
        if !std::mem::take(&mut state.save_pending) {
            return;
        }

        trace!("Saving the configuration");
        let saved = match &state.save_dirs {
            Some(dirs) => state.config.save_config_in(dirs),
            None => state.config.save_config(),
        };

        match saved {
            Ok(()) => state.save_problem_reported = false,
            Err(err) => {
                error!(error = error_field(&err), "Couldn't save the configuration");
                if !state.save_problem_reported {
                    let shown = Self::show_save_problem(&err, cx);
                    cx.global_mut::<Self>().save_problem_reported = shown;
                }
            }
        }
    }

    fn show_save_problem(err: &ConfigError, cx: &mut App) -> bool {
        let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
            return false;
        };

        window
            .update(cx, |_, window, cx| {
                Notice::error(translate!("config-save-error"))
                    .with_title(translate!("config-save-error-title"))
                    .with_details(snafu::Report::from_error(err).to_string())
                    .show(window, cx);
            })
            .is_ok()
    }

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
    use watch_tower_config::Toggle;

    #[gpui_kit::test]
    fn records_the_system_appearance_and_load_problem(cx: &gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| cx.set_global(crate::test_support::app_state(tmp.path())));
        assert_eq!(cx.update(AppState::take_load_problem), None);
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
    fn a_failed_save_is_reported_once_until_one_succeeds(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::{Root, WindowExt as _};
        use gpui_kit::prelude::*;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let blocker = tmp.path().join("config");
        std::fs::write(&blocker, "not a folder").expect("write the file");
        let dirs = AppDirectories {
            config_dir: blocker.clone(),
            log_dir: tmp.path().join("logs"),
            state_dir: tmp.path().join("state"),
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AppState::saving_in(AppConfig::default(), dirs));
        });

        let (_, cx) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui_kit::Empty);
            Root::new(content, window, cx)
        });

        let notices_after_change = |cx: &mut gpui_kit::VisualTestContext, size: u8| {
            cx.cx.update(|cx| {
                AppState::update(cx, Changed::empty(), |config| {
                    config.log_view.font_size = size;
                });

                AppState::flush_save(cx);
            });

            cx.update(|window, cx| window.notifications(cx).len())
        };

        assert_eq!(notices_after_change(cx, 14), 1);
        assert_eq!(notices_after_change(cx, 15), 1, "reported already");
        std::fs::remove_file(&blocker).expect("remove the file");
        assert_eq!(notices_after_change(cx, 16), 1, "saved");
        std::fs::remove_dir_all(&blocker).expect("remove the folder");
        std::fs::write(&blocker, "not a folder").expect("write the file");
        assert_eq!(notices_after_change(cx, 17), 2);
    }

    #[gpui_kit::test]
    fn component_text_follows_the_display_language(cx: &gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::test_support::app_state(tmp.path()));
        });

        gpui_kit::component::set_locale("fr");

        cx.update(|cx| {
            AppState::update(cx, Changed::LOCALE, |config| {
                config.locale.locale = Some("xx-XX".to_owned());
            });
        });

        assert_eq!(
            &*gpui_kit::component::locale(),
            "en",
            "a language without a catalog is shown in English"
        );
    }

    #[gpui_kit::test]
    fn highlight_changes_recompile_the_rules(cx: &gpui_kit::TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        cx.update(|cx| cx.set_global(crate::test_support::app_state(tmp.path())));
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
                        enabled: Toggle::On,
                        ..rules[0].clone()
                    });
                });
            });
        }

        let rules = cx.update(|cx| AppState::highlight_rules(cx));
        assert_eq!(rules.len(), rules_before + 1);
        assert_eq!(rules[2].config.pattern, "WARN");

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
                is_regex: Toggle::Off,
                case_sensitive: Toggle::Off,
            },
            enabled: Toggle::On,
            foreground: Some("#FF0000".to_owned()),
            background: None,
            bold: Toggle::On,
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
                config.log_view.follow_tail = Toggle::Off;
                config.highlight_rules[0].pattern = "FAILED".to_owned();
            });
        });

        cx.update(AppState::flush_save);
        let text = std::fs::read_to_string(&saved).expect("saved");
        assert!(text.contains("follow_tail = false"), "{text}");
        assert!(text.contains("pattern = \"FAILED\""), "{text}");
    }
}
