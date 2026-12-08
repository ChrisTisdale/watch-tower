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

//! Renders `resources/icons/watch-tower.svg` into the checked-in
//! `watch-tower.png` (256 px), `watch-tower.ico` and `watch-tower.icns`.

use resvg::{tiny_skia, usvg};
use snafu::{OptionExt, ResultExt, Snafu};
use std::fs;
use std::num::TryFromIntError;
use std::path::{Path, PathBuf};

/// Why the icons couldn't be rendered.
#[derive(Debug, Snafu)]
pub enum IconError {
    /// The workspace root couldn't be found from the xtask crate's folder.
    #[snafu(display("The xtask crate's folder has no parent"))]
    WorkspaceRoot,
    /// The SVG couldn't be read.
    #[snafu(display("Failed to read {}", path.display()))]
    ReadSvg {
        /// The SVG file.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The SVG couldn't be parsed.
    #[snafu(display("Failed to parse {}", path.display()))]
    ParseSvg {
        /// The SVG file.
        path: PathBuf,
        /// The parser's error.
        source: usvg::Error,
    },
    /// An image of this size couldn't be allocated.
    #[snafu(display("Failed to create a {size} px image"))]
    CreateImage {
        /// The width and height.
        size: u16,
    },
    /// A rendered image couldn't be encoded as PNG.
    #[snafu(display("Failed to encode a {size} px image as PNG"))]
    EncodePng {
        /// The width and height.
        size: u32,
        /// The encoder's error.
        source: png::EncodingError,
    },
    /// A size or offset doesn't fit the field the file format gives it.
    #[snafu(display("The {field} is too large for its file format"))]
    TooLarge {
        /// What was being written.
        field: &'static str,
        /// The conversion error.
        source: TryFromIntError,
    },
    /// An icon file couldn't be written.
    #[snafu(display("Failed to write {}", path.display()))]
    WriteIcon {
        /// The icon file.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
}

type Result<T, E = IconError> = std::result::Result<T, E>;

const PNG_SIZE: u16 = 256;
const ICO_SIZES: [u16; 6] = [16, 32, 48, 64, 128, 256];

/// ICNS element types and their pixel sizes, as `iconutil` writes them: the
/// 16 and 32 px images use the ARGB types, the rest hold PNG data.
/// <https://en.wikipedia.org/wiki/Apple_Icon_Image_format#Icon_types>
const ICNS_ELEMENTS: [(&[u8; 4], u16, IcnsData); 10] = [
    (b"ic12", 64, IcnsData::Png),
    (b"ic07", 128, IcnsData::Png),
    (b"ic13", 256, IcnsData::Png),
    (b"ic08", 256, IcnsData::Png),
    (b"ic04", 16, IcnsData::Argb),
    (b"ic14", 512, IcnsData::Png),
    (b"ic09", 512, IcnsData::Png),
    (b"ic05", 32, IcnsData::Argb),
    (b"ic10", 1024, IcnsData::Png),
    (b"ic11", 32, IcnsData::Png),
];

#[derive(Clone, Copy)]
enum IcnsData {
    Png,
    Argb,
}

/// Renders the icons into `resources/icons`.
///
/// # Errors
/// Fails when the SVG can't be read or parsed, or an icon can't be written.
pub fn run() -> Result<()> {
    let dir = workspace_root()?.join("resources/icons");
    let path = dir.join("watch-tower.svg");
    let svg = fs::read(&path).with_context(|_| ReadSvgSnafu { path: &path })?;
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .with_context(|_| ParseSvgSnafu { path: &path })?;

    write(
        &dir.join("watch-tower.png"),
        &png(&render(&tree, PNG_SIZE)?)?,
    )?;
    write(&dir.join("watch-tower.ico"), &ico(&tree)?)?;
    write(&dir.join("watch-tower.icns"), &icns(&tree)?)
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    fs::write(path, data).with_context(|_| WriteIconSnafu { path })
}

fn workspace_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context(WorkspaceRootSnafu)
}

fn render(tree: &usvg::Tree, size: u16) -> Result<tiny_skia::Pixmap> {
    let mut pixmap = tiny_skia::Pixmap::new(u32::from(size), u32::from(size)).context(CreateImageSnafu { size })?;
    let transform = tiny_skia::Transform::from_scale(
        f32::from(size) / tree.size().width(),
        f32::from(size) / tree.size().height(),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    Ok(pixmap)
}

fn png(pixmap: &tiny_skia::Pixmap) -> Result<Vec<u8>> {
    pixmap.encode_png().context(EncodePngSnafu {
        size: pixmap.width(),
    })
}

fn to_u32(n: usize, field: &'static str) -> Result<u32> {
    u32::try_from(n).context(TooLargeSnafu { field })
}

/// A Windows icon holding PNG images.
/// <https://learn.microsoft.com/en-us/previous-versions/ms997538(v=msdn.10)>
fn ico(tree: &usvg::Tree) -> Result<Vec<u8>> {
    let images = ICO_SIZES
        .iter()
        .map(|&size| png(&render(tree, size)?))
        .collect::<Result<Vec<_>>>()?;
    let count = u16::try_from(images.len()).context(TooLargeSnafu {
        field: "ICO image count",
    })?;

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (&size, data) in ICO_SIZES.iter().zip(&images) {
        // A width or height of 0 means 256 px.
        let dim = u8::try_from(size).unwrap_or(0);
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&to_u32(data.len(), "ICO image size")?.to_le_bytes());
        out.extend_from_slice(&to_u32(offset, "ICO image offset")?.to_le_bytes());
        offset += data.len();
    }
    for data in images {
        out.extend_from_slice(&data);
    }
    Ok(out)
}

/// A macOS icon: a big-endian `icns` header, then one element per image.
fn icns(tree: &usvg::Tree) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    for (kind, size, data) in ICNS_ELEMENTS {
        let pixmap = render(tree, size)?;
        let data = match data {
            IcnsData::Png => png(&pixmap)?,
            IcnsData::Argb => argb(&pixmap)?,
        };
        body.extend_from_slice(kind);
        body.extend_from_slice(&to_u32(data.len() + 8, "ICNS element size")?.to_be_bytes());
        body.extend_from_slice(&data);
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&to_u32(body.len() + 8, "ICNS file size")?.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// `ARGB` followed by the unpremultiplied alpha, red, green and blue planes,
/// each compressed with [`icns_rle`].
fn argb(pixmap: &tiny_skia::Pixmap) -> Result<Vec<u8>> {
    let pixels: Vec<_> = pixmap
        .pixels()
        .iter()
        .map(tiny_skia::PremultipliedColorU8::demultiply)
        .collect();
    let mut out = b"ARGB".to_vec();
    let channels: [fn(tiny_skia::ColorU8) -> u8; 4] = [
        tiny_skia::ColorU8::alpha,
        tiny_skia::ColorU8::red,
        tiny_skia::ColorU8::green,
        tiny_skia::ColorU8::blue,
    ];
    for channel in channels {
        let plane: Vec<u8> = pixels.iter().copied().map(channel).collect();
        icns_rle(&plane, &mut out)?;
    }
    Ok(out)
}

/// The run-length encoding of ICNS image planes, a `PackBits` variant: a
/// control byte below 0x80 is followed by that many plus one literal bytes,
/// and a control byte `n` from 0x80 repeats the next byte `n - 0x80 + 3` times.
fn icns_rle(data: &[u8], out: &mut Vec<u8>) -> Result<()> {
    const MIN_RUN: usize = 3;
    const MAX_RUN: usize = 130;
    const MAX_LITERAL: usize = 128;
    let byte = |n: usize| {
        u8::try_from(n).context(TooLargeSnafu {
            field: "ICNS run length",
        })
    };
    let run_at = |i: usize| {
        data[i..]
            .iter()
            .take(MAX_RUN)
            .take_while(|&&b| b == data[i])
            .count()
    };

    let mut i = 0;
    while i < data.len() {
        let run = run_at(i);
        if run >= MIN_RUN {
            out.push(byte(0x80 + run - MIN_RUN)?);
            out.push(data[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < data.len() && i - start < MAX_LITERAL && run_at(i) < MIN_RUN {
            i += 1;
        }
        out.push(byte(i - start - 1)?);
        out.extend_from_slice(&data[start..i]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(mut data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let [control, rest @ ..] = data {
            if *control < 0x80 {
                let n = usize::from(*control) + 1;
                out.extend_from_slice(&rest[..n]);
                data = &rest[n..];
            } else {
                out.extend(std::iter::repeat_n(
                    rest[0],
                    usize::from(*control) - 0x80 + 3,
                ));
                data = &rest[1..];
            }
        }
        out
    }

    #[test]
    fn icns_rle_round_trips() {
        let mut input = vec![7u8; 300];
        input.extend((0..=255u8).cycle().take(400));
        input.extend([1, 1, 2, 2, 2, 3]);
        let mut encoded = Vec::new();
        icns_rle(&input, &mut encoded).unwrap();
        assert_eq!(decode(&encoded), input);
        assert!(encoded.len() < input.len());
    }
}
