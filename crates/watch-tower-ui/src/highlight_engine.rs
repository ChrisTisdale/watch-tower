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

//! Colors for drawn text: WCAG contrast and adjusting text to stay readable.
//!
//! The math comes from three published sources:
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

use gpui_kit::{Hsla, Rgba};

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

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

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
