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

//! Highlighting: applying highlight rules to log lines, and the color math
//! that keeps drawn text readable.
//!
//! [`recompile_highlight_rules`] turns the configured rules into
//! [`CompiledHighlightRule`]s, and [`resolve_row_style`] finds the first rule
//! that matches a line and returns its [`RowStyle`]. Rule colors are resolved
//! in [`crate::rule_color`].
//!
//! The color math comes from three published sources:
//!
//! - Contrast: WCAG 2.2 [contrast ratio] and [relative luminance].
//! - sRGB encoding: the IEC 61966-2-1 transfer function, as written in
//!   CSS Color 4's [sample conversion code].
//! - Perceptual color: Björn Ottosson's [Oklab] color space, used in its polar
//!   form, OKLCH, the space CSS `oklch()` uses.
//!
//! [contrast ratio]: https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio
//! [relative luminance]: https://www.w3.org/TR/WCAG22/#dfn-relative-luminance
//! [sample conversion code]: https://www.w3.org/TR/css-color-4/#color-conversion-code
//! [Oklab]: https://bottosson.github.io/posts/oklab/

use crate::rule_color::{HighlightPalette, RuleColor, parse_rule_color};
use gpui_kit::{Hsla, Rgba};
use regex::{Regex, RegexBuilder};
use snafu::{ResultExt as _, Snafu};
use std::ops::Range;
use tracing::{debug, trace, warn};
use watch_tower_config::{HighlightRuleConfig, HighlightScope, MatchOptions};

/// Minimum contrast ratio for highlighted text, the WCAG AA level for normal
/// text ([Success Criterion 1.4.3]).
///
/// [Success Criterion 1.4.3]: https://www.w3.org/TR/WCAG22/#contrast-minimum
pub const MIN_TEXT_CONTRAST: f32 = 4.5;

/// Weight of linear red in relative luminance (ITU-R BT.709 primaries).
const LUMINANCE_RED: f32 = 0.2126;
/// Weight of linear green in relative luminance; the eye is most sensitive to
/// green.
const LUMINANCE_GREEN: f32 = 0.7152;
/// Weight of linear blue in relative luminance.
const LUMINANCE_BLUE: f32 = 0.0722;
/// Added to both luminances in the contrast ratio to model ambient flare; it
/// also keeps the ratio finite against pure black.
const CONTRAST_FLARE: f32 = 0.05;

/// Encoded values at or below this are on the linear segment when decoding.
/// WCAG 2.0 printed 0.03928 here; WCAG 2.2 uses the sRGB standard's value, and
/// the two agree for every 8-bit channel value.
const SRGB_DECODE_THRESHOLD: f32 = 0.040_45;
/// Linear values at or below this are on the linear segment when encoding.
const SRGB_ENCODE_THRESHOLD: f32 = 0.003_130_8;
/// Slope of the linear segment near black.
const SRGB_LINEAR_SLOPE: f32 = 12.92;
/// Offset of the power segment.
const SRGB_OFFSET: f32 = 0.055;
/// Scale of the power segment, `1 + SRGB_OFFSET`.
const SRGB_SCALE: f32 = 1.055;
/// Exponent of the power segment.
const SRGB_GAMMA: f32 = 2.4;

// Oklab matrices are applied to column vectors; the values are Ottosson's,
// rounded to f32.

/// Linear sRGB to approximate cone responses (long, medium, short).
const LINEAR_SRGB_TO_LMS: [[f32; 3]; 3] = [
    [0.412_221_46, 0.536_332_55, 0.051_445_995],
    [0.211_903_5, 0.680_699_5, 0.107_396_96],
    [0.088_302_46, 0.281_718_85, 0.629_978_7],
];
/// Cube-rooted cone responses to Oklab lightness, a and b.
const LMS_TO_OKLAB: [[f32; 3]; 3] = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];
/// Oklab lightness, a and b to cube-rooted cone responses.
const OKLAB_TO_LMS: [[f32; 3]; 3] = [
    [1.0, 0.396_337_78, 0.215_803_76],
    [1.0, -0.105_561_346, -0.063_854_17],
    [1.0, -0.089_484_18, -1.291_485_5],
];
/// Cone responses to linear sRGB.
const LMS_TO_LINEAR_SRGB: [[f32; 3]; 3] = [
    [4.076_741_7, -3.307_711_6, 0.230_969_93],
    [-1.268_438, 2.609_757_4, -0.341_319_4],
    [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
];

// Tuning for this module, not taken from a standard.

/// How far outside 0..=1 a linear channel may fall and still count as in the
/// sRGB gamut, to absorb float rounding in the Oklab round trip.
const GAMUT_TOLERANCE: f32 = 0.000_1;
/// Factor applied to chroma on each step of gamut mapping. This is a simple
/// chroma reduction at fixed lightness and hue, in the spirit of
/// <https://www.w3.org/TR/css-color-4/#gamut-mapping>.
const CHROMA_REDUCTION: f32 = 0.9;
/// Below this chroma, gamut mapping gives up and returns a gray.
const MIN_CHROMA: f32 = 0.001;
/// Backgrounds brighter than this relative luminance count as light, so text
/// on them is darkened. Black and white text have equal contrast on a
/// background of luminance `sqrt(1.05 * 0.05) - 0.05`, about 0.179.
const LIGHT_BACKGROUND_LUMINANCE: f32 = 0.18;
/// Relative luminance above which a surface counts as light for tinting.
const LIGHT_SURFACE_LUMINANCE: f32 = 0.4;
/// OKLCH lightness change per step when searching for a readable color.
const LIGHTNESS_STEP: f32 = 0.01;
/// Most lightness steps to try; with `LIGHTNESS_STEP` this spans 0..=1.
const MAX_LIGHTNESS_STEPS: u8 = 100;

fn mat_mul(matrix: &[[f32; 3]; 3], vector: [f32; 3]) -> [f32; 3] {
    matrix.map(|row| row[2].mul_add(vector[2], row[0].mul_add(vector[0], row[1] * vector[1])))
}

fn relative_luminance(color: Hsla) -> f32 {
    let rgb = color.to_rgb();
    LUMINANCE_BLUE.mul_add(
        linear(rgb.b),
        LUMINANCE_RED.mul_add(linear(rgb.r), LUMINANCE_GREEN * linear(rgb.g)),
    )
}

/// Whether `background` is light, so a tint over it should be darker.
#[must_use]
pub fn is_light(background: Hsla) -> bool {
    relative_luminance(Hsla {
        a: 1.0,
        ..background
    }) > LIGHT_SURFACE_LUMINANCE
}

/// Returns the WCAG contrast ratio between two opaque colors.
#[must_use]
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (light, dark) = if la > lb { (la, lb) } else { (lb, la) };
    (light + CONTRAST_FLARE) / (dark + CONTRAST_FLARE)
}

/// Decodes an sRGB channel to linear light.
fn linear(c: f32) -> f32 {
    if c <= SRGB_DECODE_THRESHOLD {
        c / SRGB_LINEAR_SLOPE
    } else {
        ((c + SRGB_OFFSET) / SRGB_SCALE).powf(SRGB_GAMMA)
    }
}

/// Encodes a linear channel to sRGB.
fn gamma(c: f32) -> f32 {
    if c <= SRGB_ENCODE_THRESHOLD {
        c * SRGB_LINEAR_SLOPE
    } else {
        SRGB_SCALE.mul_add(c.powf(SRGB_GAMMA.recip()), -SRGB_OFFSET)
    }
}

/// Converts an opaque color to OKLCH: lightness, chroma and hue in radians.
#[must_use]
pub fn to_oklch(color: Hsla) -> (f32, f32, f32) {
    let rgb = color.to_rgb();
    let lms = mat_mul(
        &LINEAR_SRGB_TO_LMS,
        [linear(rgb.r), linear(rgb.g), linear(rgb.b)],
    )
    .map(f32::cbrt);
    let [lightness, a, b] = mat_mul(&LMS_TO_OKLAB, lms);
    (lightness, a.hypot(b), b.atan2(a))
}

/// Converts OKLCH to sRGB, or `None` if the color is outside the sRGB gamut.
fn from_oklch(lightness: f32, chroma: f32, hue: f32) -> Option<Rgba> {
    let lab = [lightness, chroma * hue.cos(), chroma * hue.sin()];
    let lms = mat_mul(&OKLAB_TO_LMS, lab).map(|c| c.powi(3));
    let [red, green, blue] = mat_mul(&LMS_TO_LINEAR_SRGB, lms);
    let in_gamut = |c: f32| (-GAMUT_TOLERANCE..=1.0 + GAMUT_TOLERANCE).contains(&c);
    (in_gamut(red) && in_gamut(green) && in_gamut(blue)).then(|| Rgba {
        r: gamma(red.clamp(0.0, 1.0)),
        g: gamma(green.clamp(0.0, 1.0)),
        b: gamma(blue.clamp(0.0, 1.0)),
        a: 1.0,
    })
}

/// The sRGB color with this lightness and hue, keeping as much chroma as fits.
fn oklch_in_gamut(lightness: f32, chroma: f32, hue: f32) -> Hsla {
    let mut chroma = chroma;
    loop {
        if let Some(rgb) = from_oklch(lightness, chroma, hue) {
            return rgb.into();
        }
        if chroma < MIN_CHROMA {
            // With no chroma, every cone response is lightness cubed.
            let gray = gamma(lightness.clamp(0.0, 1.0).powi(3));
            return Rgba {
                r: gray,
                g: gray,
                b: gray,
                a: 1.0,
            }
            .into();
        }
        chroma *= CHROMA_REDUCTION;
    }
}

/// Returns `foreground`, darkened on light backgrounds or lightened on dark
/// ones just enough to reach `min_ratio` against `background`.
///
/// Lightness changes in OKLCH with chroma and hue kept, so an orange warning
/// stays orange rather than turning olive or brown.
#[must_use]
pub fn ensure_contrast(foreground: Hsla, background: Hsla, min_ratio: f32) -> Hsla {
    let background = Hsla {
        a: 1.0,
        ..background
    };
    let color = background.blend(foreground);
    if contrast_ratio(color, background) >= min_ratio {
        return foreground;
    }
    let step = if relative_luminance(background) > LIGHT_BACKGROUND_LUMINANCE {
        -LIGHTNESS_STEP
    } else {
        LIGHTNESS_STEP
    };
    let (lightness, chroma, hue) = to_oklch(color);
    let mut candidate = color;
    for n in 1..=MAX_LIGHTNESS_STEPS {
        let target = f32::from(n).mul_add(step, lightness);
        if !(0.0..=1.0).contains(&target) {
            break;
        }
        candidate = oklch_in_gamut(target, chroma, hue);
        if contrast_ratio(candidate, background) >= min_ratio {
            return candidate;
        }
    }
    candidate
}

/// The most matches of one rule styled in a line, so a pattern that matches
/// every character of a long line can't slow drawing down.
const MAX_TOKENS_PER_LINE: usize = 256;

/// How a highlight rule styles a row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowStyle {
    /// Color of the row's text.
    pub foreground: Option<Hsla>,
    /// Tint behind the row.
    pub background: Option<Hsla>,
    /// Solid color of the level stripe at the row's left edge.
    pub stripe: Option<Hsla>,
    /// Whether the matched text is bold.
    pub bold: bool,
    /// Byte ranges of the text the rule matched.
    pub tokens: Vec<Range<usize>>,
    /// Style only the matched text: `foreground` and `background` apply to
    /// the tokens, and the row gets no tint, stripe or text color.
    pub matched_only: bool,
}

/// Why a highlight rule's pattern can't be used.
#[derive(Debug, Snafu)]
#[snafu(display("invalid highlight rule pattern: {}", short_message(source)))]
pub struct PatternError {
    source: regex::Error,
}

impl PatternError {
    /// What is wrong with the pattern, in one line, as the regex crate puts it.
    #[must_use]
    pub fn message(&self) -> String {
        short_message(&self.source)
    }
}

/// The `error: ` line of a regex error, which also shows the pattern with a
/// caret under the problem; or the whole message when it has no such line.
fn short_message(err: &regex::Error) -> String {
    let raw = err.to_string();
    raw.lines()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .map_or_else(
            || raw.lines().last().unwrap_or_default().trim().to_owned(),
            str::to_owned,
        )
}

/// Compiles `pattern` as `options` say: plain text is matched literally, and
/// letter case is ignored unless the options make it significant.
///
/// # Errors
/// Returns [`PatternError`] if `pattern` isn't a valid regular expression.
pub fn build_regex(options: MatchOptions, pattern: &str) -> Result<Regex, PatternError> {
    let pattern = if options.is_regex {
        std::borrow::Cow::Borrowed(pattern)
    } else {
        std::borrow::Cow::Owned(regex::escape(pattern))
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .context(PatternSnafu)
}

/// A highlight rule ready to apply: its settings, its compiled pattern and
/// its parsed colors.
#[derive(Debug, Clone)]
pub struct CompiledHighlightRule {
    pub config: HighlightRuleConfig,
    /// `None` when the rule is off or its pattern is empty: it matches nothing.
    regex: Option<Regex>,
    foreground: Option<RuleColor>,
    background: Option<RuleColor>,
}

impl CompiledHighlightRule {
    /// Compiles a rule's pattern and parses its colors. A color that can't be
    /// parsed is left out.
    ///
    /// # Errors
    /// Returns [`PatternError`] if the pattern isn't a valid regular expression.
    pub fn compile(config: HighlightRuleConfig) -> Result<Self, PatternError> {
        trace!(
            rule = %config.name,
            pattern = %config.pattern,
            is_regex = config.match_options.is_regex,
            "Compiling highlight rule"
        );
        let regex = if config.enabled && !config.pattern.is_empty() {
            Some(build_regex(config.match_options, &config.pattern)?)
        } else {
            None
        };
        let foreground = config.foreground.as_deref().and_then(parse_rule_color);
        let background = config.background.as_deref().and_then(parse_rule_color);
        Ok(Self {
            config,
            regex,
            foreground,
            background,
        })
    }

    /// Whether the rule matches somewhere in `line`.
    #[must_use]
    pub fn matches(&self, line: &str) -> bool {
        self.regex
            .as_ref()
            .is_some_and(|regex| regex.is_match(line))
    }

    /// Byte ranges of `line` the rule's pattern matches, without empty
    /// matches, and at most [`MAX_TOKENS_PER_LINE`] of them.
    #[must_use]
    pub fn match_ranges(&self, line: &str) -> Vec<Range<usize>> {
        self.regex.as_ref().map_or_else(Vec::new, |regex| {
            regex
                .find_iter(line)
                .filter(|found| !found.is_empty())
                .take(MAX_TOKENS_PER_LINE)
                .map(|found| found.range())
                .collect()
        })
    }

    /// The rule's style in `palette`, without the matched ranges.
    #[must_use]
    pub fn row_style(&self, palette: &HighlightPalette) -> RowStyle {
        let mut style = palette.row_style(self.foreground, self.background, self.config.bold);
        if self.config.scope == HighlightScope::Match {
            style.matched_only = true;
            style.stripe = None;
        }
        style
    }
}

/// Compiles `rules`, reusing a rule from `previous` whose settings are
/// unchanged, so editing one rule recompiles only that rule. Rules with an
/// invalid pattern are left out.
#[must_use]
pub fn recompile_highlight_rules(
    previous: &[CompiledHighlightRule],
    rules: &[HighlightRuleConfig],
) -> Vec<CompiledHighlightRule> {
    let mut compiled_count = 0_usize;
    let compiled: Vec<CompiledHighlightRule> = rules
        .iter()
        .filter_map(|rule| {
            if let Some(unchanged) = previous.iter().find(|compiled| compiled.config == *rule) {
                return Some(unchanged.clone());
            }
            compiled_count += 1;
            CompiledHighlightRule::compile(rule.clone())
                .inspect_err(|err| warn!(rule = %rule.name, error = %err, "Ignoring a highlight rule"))
                .ok()
        })
        .collect();
    debug!(
        total = compiled.len(),
        compiled = compiled_count,
        "Highlight rules compiled"
    );
    compiled
}

/// The style of the first rule that matches `line`, with the ranges it
/// matched; the default style when no rule matches.
#[must_use]
pub fn resolve_row_style(line: &str, rules: &[CompiledHighlightRule], palette: &HighlightPalette) -> RowStyle {
    rules
        .iter()
        .find(|rule| rule.matches(line))
        .map_or_else(RowStyle::default, |rule| RowStyle {
            tokens: rule.match_ranges(line),
            ..rule.row_style(palette)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    use crate::rule_color::ThemeColorToken;
    use crate::theme::level_colors::LevelColors;
    use watch_tower_config::default_highlight_rules;

    /// Catppuccin Latte-like light palette with a pale warning color.
    fn light_palette() -> HighlightPalette {
        HighlightPalette {
            is_light: true,
            background: hex("#E5E9EF"),
            foreground: hex("#4C4F69"),
            danger: hex("#F38BA8"),
            warning: hex("#F9E2AF"),
            info: hex("#89B4FA"),
            success: hex("#A6E3A1"),
            primary: hex("#7287FD"),
            muted: hex("#9A9DB2"),
            levels: LevelColors::default(),
        }
    }

    fn rule(pattern: &str, match_options: MatchOptions) -> HighlightRuleConfig {
        HighlightRuleConfig {
            id: "rule-1".to_owned(),
            name: "Rule".to_owned(),
            name_key: None,
            pattern: pattern.to_owned(),
            match_options,
            enabled: true,
            foreground: Some("#FF0000".to_owned()),
            background: None,
            bold: false,
            scope: HighlightScope::Row,
        }
    }

    fn enabled_default_rules() -> Vec<HighlightRuleConfig> {
        default_highlight_rules()
            .into_iter()
            .map(|rule| HighlightRuleConfig {
                enabled: true,
                ..rule
            })
            .collect()
    }

    const LITERAL: MatchOptions = MatchOptions {
        is_regex: false,
        case_sensitive: true,
    };
    const REGEX: MatchOptions = MatchOptions {
        is_regex: true,
        case_sensitive: false,
    };

    #[test]
    fn a_rule_can_style_only_its_matched_text() {
        let palette = light_palette();
        let mut rule = enabled_default_rules().remove(0);
        let row = CompiledHighlightRule::compile(rule.clone())
            .unwrap()
            .row_style(&palette);
        assert!(!row.matched_only);
        assert!(row.stripe.is_some());
        rule.scope = HighlightScope::Match;
        let compiled = CompiledHighlightRule::compile(rule).unwrap();
        let matched = compiled.row_style(&palette);
        assert!(matched.matched_only);
        assert!(matched.stripe.is_none());
        // The colors are kept, to be drawn on the matched text only.
        assert_eq!(matched.foreground, row.foreground);
        assert_eq!(matched.background, row.background);
        let style = resolve_row_style("x ERROR y", std::slice::from_ref(&compiled), &palette);
        assert_eq!(style.tokens, vec![2..7]);
        assert!(style.matched_only);
    }

    #[test]
    fn highlighted_text_meets_minimum_contrast_on_light_themes() {
        let palette = light_palette();
        for rule in default_highlight_rules() {
            let compiled = CompiledHighlightRule::compile(rule).unwrap();
            let style = compiled.row_style(&palette);
            let row_bg = palette.background.blend(style.background.unwrap());
            let ratio = contrast_ratio(style.foreground.unwrap(), row_bg);
            assert!(
                ratio >= MIN_TEXT_CONTRAST,
                "{} has contrast {ratio}",
                compiled.config.name
            );
        }
    }

    #[test]
    fn default_rules_ship_off() {
        let palette = light_palette();
        let compiled = recompile_highlight_rules(&[], &default_highlight_rules());
        assert_eq!(compiled.len(), 2);
        let style = resolve_row_style("2026-12-01 ERROR failed to open", &compiled, &palette);
        assert_eq!(style, RowStyle::default());
    }

    #[test]
    fn resolves_default_error_and_warn_rules() {
        let palette = light_palette();
        let compiled = recompile_highlight_rules(&[], &enabled_default_rules());
        let err_style = resolve_row_style("2026-12-01 ERROR failed to open", &compiled, &palette);
        assert!(!err_style.bold);
        assert!(err_style.foreground.is_some());
        assert!(err_style.stripe.is_some());
        assert_eq!(err_style.tokens, vec![11..16]);

        let warn_style = resolve_row_style("2026-12-01 warn: slow response", &compiled, &palette);
        assert!(!warn_style.bold);
        assert!(warn_style.foreground.is_some());

        let info_style = resolve_row_style("2026-12-01 INFO healthy", &compiled, &palette);
        assert_eq!(info_style, RowStyle::default());
    }

    #[test]
    fn the_first_matching_rule_wins() {
        let palette = light_palette();
        let mut second = rule("failed", REGEX);
        second.id = "rule-2".to_owned();
        second.bold = true;
        let rules = recompile_highlight_rules(&[], &[rule("ERROR", LITERAL), second]);
        assert!(!resolve_row_style("ERROR failed", &rules, &palette).bold);
        assert!(resolve_row_style("it failed", &rules, &palette).bold);
    }

    #[test]
    fn literal_rule_treats_regex_metacharacters_as_text() {
        let compiled = CompiledHighlightRule::compile(rule("[ERROR]", LITERAL)).expect("compile literal");
        assert!(compiled.matches("line with [ERROR] tag"));
        assert!(!compiled.matches("line with E only"));
        assert!(!compiled.matches("line with [error] tag"), "case matters");
    }

    #[rstest]
    #[case::disabled(false, "ERROR")]
    #[case::empty(true, "")]
    fn rules_that_are_off_or_empty_match_nothing(#[case] enabled: bool, #[case] pattern: &str) {
        let compiled = CompiledHighlightRule::compile(HighlightRuleConfig {
            enabled,
            ..rule(pattern, LITERAL)
        })
        .unwrap();
        assert!(!compiled.matches("ERROR"));
        assert_eq!(compiled.match_ranges("ERROR"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn empty_matches_are_skipped_and_matches_are_capped() {
        let compiled = CompiledHighlightRule::compile(rule("x*", REGEX)).unwrap();
        assert_eq!(compiled.match_ranges("ab xx c"), vec![3..5]);
        let compiled = CompiledHighlightRule::compile(rule(".", REGEX)).unwrap();
        assert_eq!(
            compiled.match_ranges(&"a".repeat(1000)).len(),
            MAX_TOKENS_PER_LINE
        );
    }

    #[test]
    fn invalid_patterns_are_reported_and_left_out() {
        let err = CompiledHighlightRule::compile(rule("level=(ERROR", REGEX)).unwrap_err();
        assert!(
            err.message().contains("unclosed group"),
            "{}",
            err.message()
        );
        assert!(!err.message().contains('\n'));
        let rules = recompile_highlight_rules(&[], &[rule("level=(ERROR", REGEX), rule("(ERROR", LITERAL)]);
        assert_eq!(rules.len(), 1);
        assert!(rules[0].matches("x (ERROR y"));
    }

    #[test]
    fn unchanged_rules_are_reused() {
        let first = recompile_highlight_rules(&[], &enabled_default_rules());
        let mut edited = enabled_default_rules();
        edited[1].pattern = "NOTICE".to_owned();
        let second = recompile_highlight_rules(&first, &edited);
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].config, first[0].config);
        assert!(second[1].matches("a NOTICE"));
        assert!(!second[1].matches("a WARN"));
    }

    #[test]
    fn rule_colors_are_parsed_once() {
        let mut config = rule("ERROR", LITERAL);
        config.foreground = Some("theme:danger".to_owned());
        config.background = Some("not a color".to_owned());
        let compiled = CompiledHighlightRule::compile(config).unwrap();
        assert_eq!(
            compiled.foreground,
            Some(RuleColor::Theme {
                token: ThemeColorToken::Danger,
                percent: 100
            })
        );
        assert_eq!(compiled.background, None);
    }

    fn hex(raw: &str) -> Hsla {
        let value = u32::from_str_radix(raw.trim_start_matches('#'), 16).unwrap();
        gpui_kit::rgb(value).into()
    }

    #[test]
    fn readable_colors_are_left_unchanged() {
        let dark = hex("#181825");
        let text = hex("#CDD6F4");
        assert_eq!(ensure_contrast(text, dark, MIN_TEXT_CONTRAST), text);
        let adjusted = ensure_contrast(hex("#F9E2AF"), hex("#E5E9EF"), MIN_TEXT_CONTRAST);
        assert!(contrast_ratio(adjusted, hex("#E5E9EF")) >= MIN_TEXT_CONTRAST);
    }

    #[test]
    fn contrast_adjustment_keeps_the_hue() {
        // Catppuccin Latte's orange warning on its base.
        let warning = hex("#DF8E1D");
        let base = hex("#EFF1F5");
        let adjusted = ensure_contrast(warning, base, MIN_TEXT_CONTRAST);
        assert!(contrast_ratio(adjusted, base) >= MIN_TEXT_CONTRAST);
        let (_, chroma_before, hue_before) = to_oklch(warning);
        let (_, chroma_after, hue_after) = to_oklch(adjusted);
        assert!(
            (hue_before - hue_after).abs() < 0.2,
            "hue moved from {hue_before} to {hue_after}"
        );
        assert!(
            chroma_after > chroma_before * 0.6,
            "chroma fell from {chroma_before} to {chroma_after}"
        );
        // Dark backgrounds lighten instead.
        let dark = hex("#1A1B26");
        let lifted = ensure_contrast(hex("#7D2F0D"), dark, MIN_TEXT_CONTRAST);
        assert!(contrast_ratio(lifted, dark) >= MIN_TEXT_CONTRAST);
    }

    #[rstest]
    fn oklch_round_trips(#[values("#FF0000", "#DF8E1D", "#1E66F5", "#808080")] raw: &str) {
        let color = hex(raw);
        let (l, c, h) = to_oklch(color);
        let back: Rgba = from_oklch(l, c, h).unwrap();
        let original = color.to_rgb();
        assert!((back.r - original.r).abs() < 0.01, "{raw}");
        assert!((back.g - original.g).abs() < 0.01, "{raw}");
        assert!((back.b - original.b).abs() < 0.01, "{raw}");
    }
}
