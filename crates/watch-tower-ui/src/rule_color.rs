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

//! The colors a highlight rule can name: a fixed hex value, or a theme color
//! with an opacity, such as `theme:danger/10`, and the palette they resolve
//! against: the theme's colors and its log level colors.

use crate::highlight_engine::{MIN_TEXT_CONTRAST, RowStyle, ensure_contrast, is_light};
use crate::theme::level_colors::LevelColors;
use gpui_kit::component::ThemeColor;
use gpui_kit::{Hsla, Rgba};

/// Row tints on light backgrounds are this much more opaque than on dark
/// ones: the same opacity that reads on a dark theme is invisible on a light one.
pub const LIGHT_TINT_FACTOR: f32 = 1.8;

/// A theme color a highlight rule can name instead of a fixed hex value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeColorToken {
    Danger,
    Warning,
    Info,
    Success,
    Primary,
    Foreground,
    Muted,
}

impl ThemeColorToken {
    /// The theme colors offered in the rule editor, in order.
    pub const CHOICES: [Self; 6] = [
        Self::Danger,
        Self::Warning,
        Self::Info,
        Self::Success,
        Self::Primary,
        Self::Muted,
    ];

    /// The name used in `theme:<name>` rule colors.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Danger => "danger",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Success => "success",
            Self::Primary => "primary",
            Self::Foreground => "foreground",
            Self::Muted => "muted",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "danger" => Self::Danger,
            "warning" => Self::Warning,
            "info" => Self::Info,
            "success" => Self::Success,
            "primary" => Self::Primary,
            "foreground" => Self::Foreground,
            "muted" => Self::Muted,
            _ => return None,
        })
    }
}

/// A highlight rule color: a fixed hex value, or a theme color with an opacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleColor {
    Fixed(Hsla),
    /// A theme color with its opacity in percent, from 0 to 100.
    Theme {
        token: ThemeColorToken,
        percent: u8,
    },
}

/// The opacity, from 0.0 to 1.0, of a theme color's opacity percent.
fn opacity_of(percent: u8) -> f32 {
    f32::from(percent.min(100)) / 100.0
}

/// Parses a rule color: `#RRGGBB`, `#RRGGBBAA`, `theme:<name>`, or
/// `theme:<name>/<opacity percent>`, for example `theme:danger/10`.
#[must_use]
pub fn parse_rule_color(raw: &str) -> Option<RuleColor> {
    let raw = raw.trim();
    let Some(theme) = raw.strip_prefix("theme:") else {
        return parse_hex_hsla(raw).map(RuleColor::Fixed);
    };
    let (name, percent) = match theme.split_once('/') {
        Some((name, percent)) => (name, percent.trim().parse().ok().filter(|p| *p <= 100)?),
        None => (theme, 100),
    };
    let token = ThemeColorToken::parse(name.trim())?;
    Some(RuleColor::Theme { token, percent })
}

/// The theme colors highlight rules resolve against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightPalette {
    /// Whether the background is light, so tints need more opacity.
    pub is_light: bool,
    pub background: Hsla,
    pub foreground: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub primary: Hsla,
    pub muted: Hsla,
    /// Text colors the theme sets for log levels, used instead of the
    /// matching theme colors for rule text.
    pub levels: LevelColors,
}

impl HighlightPalette {
    /// The palette of `theme`, with the log level colors `levels`.
    #[must_use]
    pub fn new(theme: &ThemeColor, levels: LevelColors) -> Self {
        Self {
            is_light: is_light(theme.background),
            background: theme.background,
            foreground: theme.foreground,
            danger: theme.danger,
            warning: theme.warning,
            info: theme.info,
            success: theme.success,
            primary: theme.primary,
            muted: theme.muted_foreground,
            levels,
        }
    }

    /// The palette of `theme`, without level colors.
    #[must_use]
    pub fn from_theme(theme: &ThemeColor) -> Self {
        Self::new(theme, LevelColors::default())
    }

    /// The color `color` stands for in this palette.
    #[must_use]
    pub fn resolve(&self, color: RuleColor) -> Hsla {
        match color {
            RuleColor::Fixed(color) => color,
            RuleColor::Theme { token, percent } => {
                let base = match token {
                    ThemeColorToken::Danger => self.danger,
                    ThemeColorToken::Warning => self.warning,
                    ThemeColorToken::Info => self.info,
                    ThemeColorToken::Success => self.success,
                    ThemeColorToken::Primary => self.primary,
                    ThemeColorToken::Foreground => self.foreground,
                    ThemeColorToken::Muted => self.muted,
                };
                Hsla {
                    a: base.a * opacity_of(percent),
                    ..base
                }
            }
        }
    }

    /// Resolves a rule's text color: the theme's own level color when it sets
    /// one for a fully opaque theme color, otherwise the color itself.
    #[must_use]
    pub fn resolve_text(&self, color: RuleColor) -> Hsla {
        match color {
            RuleColor::Theme { token, percent } if percent >= 100 => self
                .levels
                .for_token(token)
                .unwrap_or_else(|| self.resolve(color)),
            _ => self.resolve(color),
        }
    }

    /// Resolves a row tint. Theme tints are made more opaque on light
    /// backgrounds, where the opacity tuned for dark themes is invisible.
    #[must_use]
    pub fn resolve_background(&self, color: RuleColor) -> Hsla {
        let resolved = self.resolve(color);
        match color {
            RuleColor::Theme { percent, .. } if self.is_light && percent < 100 => Hsla {
                a: (resolved.a * LIGHT_TINT_FACTOR).min(1.0),
                ..resolved
            },
            _ => resolved,
        }
    }

    /// Resolves a rule's colors. The text color is adjusted, if needed, to be
    /// readable on the row background over the theme background. The stripe
    /// uses the text color, or the tint at full opacity.
    #[must_use]
    pub fn row_style(&self, foreground: Option<RuleColor>, background: Option<RuleColor>, bold: bool) -> RowStyle {
        let background = background.map(|color| self.resolve_background(color));
        let row_background = background.map_or(self.background, |bg| self.background.blend(bg));
        let foreground =
            foreground.map(|color| ensure_contrast(self.resolve_text(color), row_background, MIN_TEXT_CONTRAST));
        let stripe = foreground.or_else(|| background.map(|bg| Hsla { a: 1.0, ..bg }));
        RowStyle {
            foreground,
            background,
            stripe,
            bold,
            tokens: Vec::new(),
            matched_only: false,
        }
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` hex color strings into [`Hsla`].
#[must_use]
pub fn parse_hex_hsla(raw: &str) -> Option<Hsla> {
    let hex = raw.trim().strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    let (r, g, b, a) = match hex.len() {
        6 => (channel(0..2)?, channel(2..4)?, channel(4..6)?, u8::MAX),
        8 => (
            channel(0..2)?,
            channel(2..4)?,
            channel(4..6)?,
            channel(6..8)?,
        ),
        _ => return None,
    };
    let rgba = Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    };
    Some(rgba.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::Colorize as _;
    use rstest::rstest;

    fn hex(raw: &str) -> Hsla {
        parse_hex_hsla(raw).unwrap()
    }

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

    #[test]
    fn a_theme_level_color_replaces_the_rule_text_color() {
        let mut palette = light_palette();
        let danger = parse_rule_color("theme:danger").unwrap();
        let tint = parse_rule_color("theme:danger/10").unwrap();
        let adjusted = palette.row_style(Some(danger), None, false).foreground;
        palette.levels.error = Some(hex("#C4203A"));
        // The theme's own color already passes on a plain row, so it is used as is.
        let plain = palette.row_style(Some(danger), None, false).foreground;
        assert_eq!(plain, Some(hex("#C4203A")));
        assert_ne!(plain, adjusted);
        let style = palette.row_style(Some(danger), Some(tint), false);
        // Tints and other colors are unaffected.
        assert_eq!(
            style.background,
            palette.row_style(None, Some(tint), false).background
        );
        let info = parse_rule_color("theme:info").unwrap();
        assert_eq!(palette.resolve_text(info), palette.resolve(info));
    }

    #[test]
    fn light_themes_get_stronger_tints() {
        let mut palette = light_palette();
        let tint = RuleColor::Theme {
            token: ThemeColorToken::Danger,
            percent: 10,
        };
        assert!((palette.resolve_background(tint).a - 0.18).abs() < 0.001);
        palette.is_light = false;
        assert!((palette.resolve_background(tint).a - 0.1).abs() < 0.001);
        // Solid colors and fixed hex colors are not scaled.
        palette.is_light = true;
        let solid = RuleColor::Theme {
            token: ThemeColorToken::Danger,
            percent: 100,
        };
        assert!((palette.resolve_background(solid).a - 1.0).abs() < 0.001);
        let fixed = RuleColor::Fixed(hex("#FF000020"));
        assert_eq!(palette.resolve_background(fixed), hex("#FF000020"));
        assert!(is_light(hex("#EFF1F5")));
        assert!(!is_light(hex("#24273A")));
    }

    #[test]
    fn the_stripe_takes_the_text_color_or_the_solid_tint() {
        let palette = light_palette();
        let danger = parse_rule_color("theme:danger").unwrap();
        let tint = parse_rule_color("theme:info/10").unwrap();
        let both = palette.row_style(Some(danger), Some(tint), true);
        assert_eq!(both.stripe, both.foreground);
        assert!(both.bold);
        let tint_only = palette.row_style(None, Some(tint), false);
        assert_eq!(tint_only.foreground, None);
        assert_eq!(tint_only.stripe.map(|stripe| stripe.a), Some(1.0));
        assert_eq!(palette.row_style(None, None, false).stripe, None);
    }

    #[rstest]
    #[case("#FF0000", true)]
    #[case("#FF000080", true)]
    #[case("invalid", false)]
    #[case("#123", false)]
    #[case("#é0000", false)]
    fn parses_hex_rgb_and_rgba(#[case] raw: &str, #[case] valid: bool) {
        assert_eq!(parse_hex_hsla(raw).is_some(), valid);
    }

    #[rstest]
    #[case("#FF0000")]
    #[case("#123456")]
    #[case("#12345680")]
    #[case("#FFFFFF00")]
    fn picker_colors_round_trip_as_rgb_and_rgba(#[case] hex: &str) {
        assert_eq!(parse_hex_hsla(hex).unwrap().to_hex(), hex);
    }

    #[test]
    fn parses_theme_color_tokens() {
        assert_eq!(
            parse_rule_color("theme:danger"),
            Some(RuleColor::Theme {
                token: ThemeColorToken::Danger,
                percent: 100
            })
        );
        assert_eq!(
            parse_rule_color(" theme:warning/10 "),
            Some(RuleColor::Theme {
                token: ThemeColorToken::Warning,
                percent: 10
            })
        );
        assert_eq!(parse_rule_color("theme:unknown"), None);
        assert_eq!(parse_rule_color("theme:danger/101"), None);
        assert!(matches!(
            parse_rule_color("#FF0000"),
            Some(RuleColor::Fixed(_))
        ));
    }

    #[test]
    fn theme_colors_resolve_with_their_opacity() {
        let palette = HighlightPalette::from_theme(&ThemeColor::default());
        let full = palette.resolve(parse_rule_color("theme:info").unwrap());
        let tint = palette.resolve(parse_rule_color("theme:info/10").unwrap());
        assert_eq!(full, palette.info);
        assert_eq!(
            tint,
            Hsla {
                a: palette.info.a * opacity_of(10),
                ..palette.info
            }
        );
        let fixed = parse_hex_hsla("#123456").unwrap();
        assert_eq!(palette.resolve(RuleColor::Fixed(fixed)), fixed);
    }
}
