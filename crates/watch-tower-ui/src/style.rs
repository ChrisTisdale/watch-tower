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

use crate::state::AppState;
use crate::theme::mono_font;
use fontique::{Blob, Collection, CollectionOptions, FontInfo};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, DisplayId, Pixels, Point, SharedString, Size, Task, Window, font, point, px, size};
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::raw::TableProvider as _;
use skrifa::raw::tables::meta::{Metadata, SLNG};
use skrifa::{FontRef, MetadataProvider as _};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tracing::{debug, trace};
use watch_tower_config::LogViewConfig;
use watch_tower_localization::WrittenLanguage;
use watch_tower_text::LineOptions;

#[cfg(test)]
const ROW_HEIGHT: Pixels = px(22.0);
pub const TOOLBAR_HEIGHT: Pixels = px(32.0);
pub const TOOLBAR_CONTROL_HEIGHT: Pixels = px(24.0);
pub const NARROW_WINDOW_WIDTH: Pixels = px(900.0);
pub const VERY_NARROW_WINDOW_WIDTH: Pixels = px(640.0);
pub const CONTROL_WIDTH: Pixels = px(280.0);
pub const STATUS_BAR_HEIGHT: Pixels = px(26.0);
pub const EMPTY_STATE_WIDTH: Pixels = px(420.0);
pub const NOTICE_WIDTH: Pixels = px(360.0);
pub const TAB_BAR_HEIGHT: Pixels = px(36.0);
pub const WINDOW_MIN_SIZE: Size<Pixels> = size(px(640.0), px(400.0));
pub const DEFAULT_WINDOW_SIZE: Size<Pixels> = size(px(1200.0), px(800.0));

#[must_use]
pub fn default_window_bounds(display: Option<DisplayId>, cx: &App) -> Bounds<Pixels> {
    Bounds::centered(display, DEFAULT_WINDOW_SIZE, cx)
}

/// Whether the tab strip stands in for the system title bar. Only macOS hides
/// it: it keeps drawing the window buttons over the strip. Windows and Linux
/// would leave the window with no buttons and nothing to move it by.
pub const TAB_STRIP_IS_TITLE_BAR: bool = cfg!(target_os = "macos");
pub const WINDOW_HAS_MENU_BAR: bool = !cfg!(target_os = "macos");
pub const MENU_BAR_HEIGHT: Pixels = px(32.0);
/// Where the macOS window buttons sit, from the window's top-left corner.
/// `TRAFFIC_LIGHT_INSET` must leave room for them, so change the two together.
pub const TRAFFIC_LIGHT_POSITION: Point<Pixels> = point(px(12.0), px(11.0));
pub const TRAFFIC_LIGHT_INSET: Pixels = px(78.0);
pub const TAB_MIN_WIDTH: Pixels = px(96.0);
pub const TAB_MAX_WIDTH: Pixels = px(220.0);
pub const LEVEL_STRIPE_WIDTH: Pixels = px(3.0);
pub const MATCH_COUNT_WIDTH: Pixels = px(104.0);
pub const NARROW_MATCH_COUNT_WIDTH: Pixels = px(72.0);
pub const SEARCH_STATUS_HEIGHT: Pixels = px(22.0);
pub const LOG_PANE_MIN_HEIGHT: Pixels = px(120.0);
/// Room for the tabs, a toolbar and a few lines of the log.
pub const FILES_MIN_HEIGHT: Pixels = px(190.0);
pub const SEARCH_PANE_HEIGHT: Pixels = px(220.0);
pub const SEARCH_PANE_MIN_HEIGHT: Pixels = px(100.0);
pub const SEARCH_PANE_MAX_HEIGHT: Pixels = px(700.0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentMetrics {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub row_height: Pixels,
    pub char_advance: Pixels,
    pub gutter_font_size: Pixels,
    pub digit_advance: Pixels,
    pub line_options: LineOptions,
}

#[must_use]
pub fn whole_rows(extent: Pixels, row_height: Pixels) -> usize {
    usize::from(px((extent / row_height).floor()))
}

pub fn installed_font_families(cx: &App) -> &'static [String] {
    static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();
    INSTALLED.get_or_init(|| cx.text_system().all_font_names())
}

static FONT_TRAITS: OnceLock<FontTraits> = OnceLock::new();

/// What the installed fonts' files say about them, by family.
#[derive(Default)]
pub struct FontTraits {
    pub monospace: HashSet<String>,
    /// The language tags of the fonts that list the languages they support.
    /// Many don't.
    pub languages: HashMap<String, Vec<String>>,
}

impl FontTraits {
    /// Whether the font lists one of `languages`, or doesn't say what it
    /// supports.
    pub fn may_support(&self, font: &str, languages: &[WrittenLanguage]) -> bool {
        self.languages.get(font).is_none_or(|tags| {
            tags.iter()
                .any(|tag| languages.iter().any(|language| language.is_covered_by(tag)))
        })
    }
}

/// The traits of the installed fonts, once [`read_font_traits`] has read them.
pub fn font_traits() -> Option<&'static FontTraits> {
    FONT_TRAITS.get()
}

/// Reads the traits of every installed font, in the background because it
/// opens each font file. GPUI does not offer them.
pub fn read_font_traits(cx: &App) -> Task<()> {
    cx.background_spawn(async {
        FONT_TRAITS.get_or_init(read_all_fonts);
    })
}

fn read_all_fonts() -> FontTraits {
    trace!("Reading the traits of the installed fonts");
    let started = Instant::now();
    let mut fonts = Collection::new(CollectionOptions::default());
    for file in mono_font::FILES {
        fonts.register_fonts(Blob::new(Arc::new(file)), None);
    }

    let families: Vec<String> = fonts.family_names().map(str::to_owned).collect();
    let names = families.len();
    let mut traits = FontTraits::default();
    for name in families {
        let Some(family) = fonts.family_by_name(&name) else {
            continue;
        };

        let monospace = family
            .default_font()
            .and_then(|font| read_font(&name, font, is_monospace))
            .unwrap_or(false);

        if monospace {
            traits.monospace.insert(name.clone());
        }

        let languages: Vec<_> = family
            .fonts()
            .iter()
            .filter_map(|font| read_font(&name, font, supported_languages))
            .collect();

        trace!(font = name, monospace, ?languages, "Read a font's traits");
        if !languages.is_empty() && !languages.iter().any(Vec::is_empty) {
            traits.languages.insert(name, languages.concat());
        }
    }

    debug!(
        names,
        monospace = traits.monospace.len(),
        with_languages = traits.languages.len(),
        elapsed = ?started.elapsed(),
        "Read the traits of the installed fonts"
    );

    traits
}

fn read_font<T>(family: &str, font: &FontInfo, read: impl FnOnce(&FontRef) -> T) -> Option<T> {
    let Some(file) = font.load(None) else {
        debug!(font = family, "Couldn't open a font's file");
        return None;
    };

    let font = FontRef::from_index(file.as_ref(), font.index())
        .inspect_err(|err| debug!(font = family, error = %err, "Couldn't read a font's file"))
        .ok()?;

    Some(read(&font))
}

fn is_monospace(font: &FontRef) -> bool {
    font.metrics(FontSize::unscaled(), LocationRef::default())
        .is_monospace
}

fn supported_languages(font: &FontRef) -> Vec<String> {
    let Ok(meta) = font.meta() else {
        return Vec::new();
    };

    meta.data_maps()
        .iter()
        .filter(|record| record.tag() == SLNG)
        .filter_map(|record| record.data(meta.offset_data()).ok())
        .filter_map(|data| match data {
            Metadata::ScriptLangTags(tags) => Some(tags),
            Metadata::Other(_) => None,
        })
        .flat_map(|tags| {
            tags.iter()
                .filter_map(Result::ok)
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .filter(|tag| !tag.is_empty())
        .collect()
}

#[must_use]
pub fn match_installed_font<'a>(configured: &str, installed: &'a [String]) -> Option<&'a str> {
    let wanted = configured.trim();
    if wanted.is_empty() {
        return None;
    }

    installed
        .iter()
        .find(|name| name.eq_ignore_ascii_case(wanted))
        .map(String::as_str)
}

#[must_use]
fn content_font_family(configured: Option<&str>, cx: &App) -> SharedString {
    configured
        .and_then(|name| match_installed_font(name, installed_font_families(cx)))
        .map_or_else(
            || cx.theme().mono_font_family.clone(),
            |name| SharedString::from(name.to_string()),
        )
}

#[must_use]
fn row_height_for(log_view: &LogViewConfig) -> Pixels {
    let size = f32::from(log_view.clamped_font_size());
    px((size * log_view.row_density.line_height_factor()).round())
}

impl ContentMetrics {
    #[must_use]
    pub fn current(window: &Window, cx: &App) -> Self {
        let log_view = AppState::log_view(cx);
        let font_family = content_font_family(log_view.font_family.as_deref(), cx);
        let font_size = px(f32::from(log_view.clamped_font_size()));
        let gutter_font_size = font_size - px(1.0);
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font(font_family.clone()));
        let advance = |size: Pixels, ch: char| {
            text_system
                .advance(font_id, size, ch)
                .map_or(size * 0.6, |advance| advance.width)
        };

        Self {
            char_advance: advance(font_size, 'm'),
            digit_advance: advance(gutter_font_size, '0'),
            row_height: row_height_for(log_view),
            font_family,
            font_size,
            gutter_font_size,
            line_options: LineOptions {
                ansi: log_view.ansi,
                tab_width: log_view.tab_stop(),
                show_whitespace: log_view.show_whitespace.is_on(),
                escape_controls: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use watch_tower_config::RowDensity;

    #[test]
    fn matches_installed_fonts_and_rejects_unknown_ones() {
        let installed = vec!["Menlo".to_string(), "JetBrains Mono".to_string()];
        assert_eq!(match_installed_font("Menlo", &installed), Some("Menlo"));
        assert_eq!(
            match_installed_font("  jetbrains mono ", &installed),
            Some("JetBrains Mono")
        );
        assert_eq!(match_installed_font("Not A Font", &installed), None);
        assert_eq!(match_installed_font("Men", &installed), None);
        assert_eq!(match_installed_font("   ", &installed), None);
    }

    #[test]
    fn the_bundled_font_is_monospace() {
        let traits = read_all_fonts();
        let font = mono_font::MONO_FONT_FAMILY;
        assert!(traits.monospace.contains(font));
        assert!(traits.may_support(font, &[WrittenLanguage::new("en")]));
    }

    #[test]
    fn row_height_follows_font_size_and_density() {
        let mut log_view = LogViewConfig::default();
        assert_eq!(row_height_for(&log_view), ROW_HEIGHT);
        log_view.row_density = RowDensity::Compact;
        assert_eq!(row_height_for(&log_view), px(18.0));
        log_view.font_size = 20;
        log_view.row_density = RowDensity::Relaxed;
        assert_eq!(row_height_for(&log_view), px(40.0));
    }

    #[test]
    fn whole_rows_rounds_down_and_ignores_negative_extents() {
        assert_eq!(whole_rows(px(100.0), px(22.0)), 4);
        assert_eq!(whole_rows(px(88.0), px(22.0)), 4);
        assert_eq!(whole_rows(px(-10.0), px(22.0)), 0);
    }
}
