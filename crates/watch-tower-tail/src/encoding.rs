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

//! The text encodings a log can be read in, and detecting them.

use encoding_rs::Encoding;
use std::io::{self, Read, Seek};

/// The most bytes of the start of a log that [`TextEncoding::detect`] needs.
pub const DETECTION_BYTES: usize = 4;

/// Reads the first [`DETECTION_BYTES`] of `log`, or all of it if it is
/// shorter, and leaves it positioned after them.
///
/// # Errors
/// Returns [`io::Error`] if positioning or reading fails.
pub fn read_start(log: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    log.rewind()?;
    let mut start = Vec::with_capacity(DETECTION_BYTES);
    log.take(crate::to_offset(DETECTION_BYTES))
        .read_to_end(&mut start)?;

    Ok(start)
}

/// An encoding from before Unicode. It can't be detected, only chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LegacyEncoding(&'static Encoding);

impl LegacyEncoding {
    /// Every older encoding that can be chosen.
    ///
    /// ISO-2022-JP must stay out: its state carries over from one line to the
    /// next, so its lines can't be read from the middle of a file.
    pub const ALL: [Self; 18] = [
        Self(&encoding_rs::WINDOWS_1250_INIT),
        Self(&encoding_rs::WINDOWS_1251_INIT),
        Self(&encoding_rs::WINDOWS_1252_INIT),
        Self(&encoding_rs::WINDOWS_1253_INIT),
        Self(&encoding_rs::WINDOWS_1254_INIT),
        Self(&encoding_rs::WINDOWS_1257_INIT),
        Self(&encoding_rs::KOI8_R_INIT),
        Self(&encoding_rs::IBM866_INIT),
        Self(&encoding_rs::WINDOWS_1255_INIT),
        Self(&encoding_rs::WINDOWS_1256_INIT),
        Self(&encoding_rs::SHIFT_JIS_INIT),
        Self(&encoding_rs::EUC_JP_INIT),
        Self(&encoding_rs::GBK_INIT),
        Self(&encoding_rs::GB18030_INIT),
        Self(&encoding_rs::BIG5_INIT),
        Self(&encoding_rs::EUC_KR_INIT),
        Self(&encoding_rs::WINDOWS_874_INIT),
        Self(&encoding_rs::WINDOWS_1258_INIT),
    ];

    pub(crate) const fn encoding(self) -> &'static Encoding {
        self.0
    }
}

/// How a log's bytes are turned into text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    /// UTF-8.
    #[default]
    Utf8,
    /// UTF-16, little endian.
    Utf16Le,
    /// UTF-16, big endian.
    Utf16Be,
    /// UTF-32, little endian.
    Utf32Le,
    /// UTF-32, big endian.
    Utf32Be,
    /// An encoding from before Unicode.
    Legacy(LegacyEncoding),
}

impl TextEncoding {
    /// The Unicode encodings.
    pub const UNICODE: [Self; 5] = [Self::Utf8, Self::Utf16Le, Self::Utf16Be, Self::Utf32Le, Self::Utf32Be];

    /// Every encoding that can be chosen.
    pub fn all() -> impl Iterator<Item = Self> {
        Self::UNICODE
            .into_iter()
            .chain(LegacyEncoding::ALL.into_iter().map(Self::Legacy))
    }

    /// The encoding whose byte order mark `start` begins with, or UTF-8
    /// without one. `start` is the first [`DETECTION_BYTES`] of the log, or
    /// all of it if it is shorter.
    #[must_use]
    pub fn detect(start: &[u8]) -> Self {
        // The UTF-32 LE mark starts with the UTF-16 LE one, so it goes first.
        [Self::Utf32Le, Self::Utf32Be, Self::Utf16Le, Self::Utf16Be]
            .into_iter()
            .find(|encoding| start.starts_with(encoding.byte_order_mark()))
            .unwrap_or_default()
    }

    /// The bytes that may start a log in this encoding and aren't part of
    /// its text. Empty for older encodings.
    #[must_use]
    pub const fn byte_order_mark(self) -> &'static [u8] {
        match self {
            Self::Utf8 => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            Self::Utf32Le => b"\xff\xfe\0\0",
            Self::Utf32Be => b"\0\0\xfe\xff",
            Self::Legacy(_) => b"",
        }
    }

    pub(crate) const fn newline(self) -> &'static [u8] {
        match self {
            Self::Utf8 | Self::Legacy(_) => b"\n",
            Self::Utf16Le => b"\n\0",
            Self::Utf16Be => b"\0\n",
            Self::Utf32Le => b"\n\0\0\0",
            Self::Utf32Be => b"\0\0\0\n",
        }
    }

    /// The name of the encoding. Saved with a tab, so it must stay the same.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Utf32Le => "UTF-32LE",
            Self::Utf32Be => "UTF-32BE",
            Self::Legacy(legacy) => legacy.0.name(),
        }
    }

    /// The encoding with this [`name`](Self::name).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::all().find(|encoding| encoding.name() == name)
    }
}

/// Which encoding to read a log in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EncodingChoice {
    /// The one its byte order mark tells, or UTF-8 without one.
    #[default]
    Detect,
    /// This one, whatever the log starts with.
    Use(TextEncoding),
}

impl EncodingChoice {
    /// The encoding of a log that begins with `start`; see
    /// [`TextEncoding::detect`].
    #[must_use]
    pub fn resolve(self, start: &[u8]) -> TextEncoding {
        match self {
            Self::Detect => TextEncoding::detect(start),
            Self::Use(encoding) => encoding,
        }
    }
}

#[cfg(test)]
impl TextEncoding {
    pub(crate) fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Self::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            Self::Utf32Le => text
                .chars()
                .flat_map(|c| u32::from(c).to_le_bytes())
                .collect(),
            Self::Utf32Be => text
                .chars()
                .flat_map(|c| u32::from(c).to_be_bytes())
                .collect(),
            Self::Legacy(legacy) => legacy.0.encode(text).0.into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::collections::HashSet;

    #[rstest]
    #[case::empty(b"", TextEncoding::Utf8)]
    #[case::no_mark(b"INFO", TextEncoding::Utf8)]
    #[case::utf8(b"\xef\xbb\xbfI", TextEncoding::Utf8)]
    #[case::utf16_le(b"\xff\xfeI\0", TextEncoding::Utf16Le)]
    #[case::utf16_le_mark_only(b"\xff\xfe", TextEncoding::Utf16Le)]
    #[case::utf16_be(b"\xfe\xff\0I", TextEncoding::Utf16Be)]
    #[case::utf32_le(b"\xff\xfe\0\0", TextEncoding::Utf32Le)]
    #[case::utf32_be(b"\0\0\xfe\xff", TextEncoding::Utf32Be)]
    #[case::half_a_mark(b"\xff", TextEncoding::Utf8)]
    fn the_byte_order_mark_tells_the_encoding(#[case] start: &[u8], #[case] expected: TextEncoding) {
        assert_eq!(EncodingChoice::Detect.resolve(start), expected);
    }

    #[test]
    fn a_chosen_encoding_wins_over_the_byte_order_mark() {
        assert_eq!(
            EncodingChoice::Use(TextEncoding::Utf16Be).resolve(b"\xff\xfeI\0"),
            TextEncoding::Utf16Be
        );
    }

    #[test]
    fn every_name_is_unique_and_leads_back_to_its_encoding() {
        let mut names = HashSet::new();
        for encoding in TextEncoding::all() {
            assert!(names.insert(encoding.name()), "{encoding:?}");
            assert_eq!(TextEncoding::from_name(encoding.name()), Some(encoding));
        }

        assert_eq!(TextEncoding::from_name("ISO-2022-JP"), None);
    }
}
