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

//! Reading a log's bytes as UTF-8, whatever its encoding.

use crate::encoding::TextEncoding;
use encoding_rs::CoderResult;
use std::fmt;
use std::io::{self, Read};

const RAW_BUFFER_BYTES: usize = 16 * 1024;

/// Reads the text of a log as UTF-8, without the byte order mark that may
/// start it.
///
/// A log in UTF-8 is passed on as it is, including any invalid bytes. In
/// other encodings, malformed characters become `U+FFFD`.
#[derive(Debug)]
pub struct DecodingReader<R> {
    raw: SkipMark<R>,
    decoding: Option<Decoding>,
}

impl<R: Read> DecodingReader<R> {
    /// Reads from `inner`, which is at byte `offset` of the file: its start,
    /// or the start of a line.
    #[must_use]
    pub fn new(inner: R, encoding: TextEncoding, offset: u64) -> Self {
        let decoder = match encoding {
            TextEncoding::Utf8 => None,
            TextEncoding::Utf16Le => Some(Decoder::standard(encoding_rs::UTF_16LE)),
            TextEncoding::Utf16Be => Some(Decoder::standard(encoding_rs::UTF_16BE)),
            TextEncoding::Utf32Le => Some(Decoder::Utf32(Utf32Decoder::new(u32::from_le_bytes))),
            TextEncoding::Utf32Be => Some(Decoder::Utf32(Utf32Decoder::new(u32::from_be_bytes))),
            TextEncoding::Legacy(legacy) => Some(Decoder::standard(legacy.encoding())),
        };

        Self {
            raw: SkipMark {
                inner,
                mark: if offset == 0 {
                    encoding.byte_order_mark()
                } else {
                    b""
                },
                held: [0; 4],
                held_start: 0,
                held_end: 0,
            },
            decoding: decoder.map(|decoder| Decoding {
                decoder,
                raw: vec![0; RAW_BUFFER_BYTES],
                text: String::new(),
                taken: 0,
                finished: false,
            }),
        }
    }

    /// The reader the raw bytes come from.
    #[must_use]
    pub const fn get_ref(&self) -> &R {
        &self.raw.inner
    }
}

impl<R: Read> Read for DecodingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.decoding {
            None => self.raw.read(buf),
            Some(decoding) => decoding.read(&mut self.raw, buf),
        }
    }
}

#[derive(Debug)]
struct SkipMark<R> {
    inner: R,
    /// Empty once the start of the file has been checked for it.
    mark: &'static [u8],
    held: [u8; 4],
    held_start: usize,
    held_end: usize,
}

impl<R: Read> Read for SkipMark<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        while !self.mark.is_empty() {
            let read = self
                .inner
                .read(&mut self.held[self.held_end..self.mark.len()])?;

            self.held_end += read;
            let held = &self.held[..self.held_end];
            if held == self.mark {
                self.held_end = 0;
                self.mark = b"";
            } else if read == 0 || !self.mark.starts_with(held) {
                self.mark = b"";
            }
        }

        let held = &self.held[self.held_start..self.held_end];
        if held.is_empty() {
            return self.inner.read(buf);
        }

        let len = held.len().min(buf.len());
        buf[..len].copy_from_slice(&held[..len]);
        self.held_start += len;
        Ok(len)
    }
}

#[derive(Debug)]
struct Decoding {
    decoder: Decoder,
    raw: Vec<u8>,
    text: String,
    taken: usize,
    finished: bool,
}

impl Decoding {
    fn read(&mut self, from: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        while self.taken == self.text.len() && !self.finished {
            let len = from.read(&mut self.raw)?;
            self.finished = len == 0;
            self.text.clear();
            self.taken = 0;
            self.decoder
                .decode(&self.raw[..len], &mut self.text, self.finished);
        }

        let ready = &self.text.as_bytes()[self.taken..];
        let len = ready.len().min(buf.len());
        buf[..len].copy_from_slice(&ready[..len]);
        self.taken += len;
        Ok(len)
    }
}

enum Decoder {
    Standard(Box<encoding_rs::Decoder>),
    Utf32(Utf32Decoder),
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standard(decoder) => f.debug_tuple("Standard").field(decoder.encoding()).finish(),
            Self::Utf32(decoder) => f.debug_tuple("Utf32").field(decoder).finish(),
        }
    }
}

impl Decoder {
    fn standard(encoding: &'static encoding_rs::Encoding) -> Self {
        // Its own handling would also remove a mark that starts a later line.
        Self::Standard(Box::new(encoding.new_decoder_without_bom_handling()))
    }

    fn decode(&mut self, mut raw: &[u8], text: &mut String, last: bool) {
        match self {
            Self::Standard(decoder) => loop {
                text.reserve(
                    decoder
                        .max_utf8_buffer_length(raw.len())
                        .unwrap_or(RAW_BUFFER_BYTES),
                );

                let (result, read, _) = decoder.decode_to_string(raw, text, last);
                raw = &raw[read..];
                if result == CoderResult::InputEmpty {
                    break;
                }
            },
            Self::Utf32(decoder) => decoder.decode(raw, text, last),
        }
    }
}

#[derive(Debug)]
struct Utf32Decoder {
    code_point: fn([u8; 4]) -> u32,
    unit: [u8; 4],
    len: usize,
}

impl Utf32Decoder {
    const fn new(code_point: fn([u8; 4]) -> u32) -> Self {
        Self {
            code_point,
            unit: [0; 4],
            len: 0,
        }
    }

    fn decode(&mut self, raw: &[u8], text: &mut String, last: bool) {
        for &byte in raw {
            self.unit[self.len] = byte;
            self.len += 1;
            if self.len == self.unit.len() {
                self.len = 0;
                text.push(char::from_u32((self.code_point)(self.unit)).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
        }

        if last && self.len > 0 {
            self.len = 0;
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line_ends::LineEnds;
    use rstest::rstest;

    const TEXT: &str = "INFO café\r\n日本語 🚀\n\u{a05}\u{10a}\u{a0a} end";

    struct ShortReads<'a> {
        raw: &'a [u8],
        step: usize,
    }

    impl Read for ShortReads<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = self.step.min(buf.len()).min(self.raw.len());
            let (now, later) = self.raw.split_at(len);
            buf[..len].copy_from_slice(now);
            self.raw = later;
            Ok(len)
        }
    }

    fn read_from(raw: &[u8], encoding: TextEncoding, offset: u64, step: usize) -> Vec<u8> {
        let mut out = Vec::new();
        DecodingReader::new(ShortReads { raw, step }, encoding, offset)
            .read_to_end(&mut out)
            .expect("read");

        out
    }

    fn read(raw: &[u8], encoding: TextEncoding) -> String {
        String::from_utf8(read_from(raw, encoding, 0, usize::MAX)).expect("valid UTF-8")
    }

    fn encode(text: &str, encoding: TextEncoding) -> Vec<u8> {
        match encoding {
            TextEncoding::Utf8 => text.as_bytes().to_vec(),
            TextEncoding::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            TextEncoding::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            TextEncoding::Utf32Le => text
                .chars()
                .flat_map(|c| u32::from(c).to_le_bytes())
                .collect(),
            TextEncoding::Utf32Be => text
                .chars()
                .flat_map(|c| u32::from(c).to_be_bytes())
                .collect(),
            TextEncoding::Legacy(legacy) => legacy.encoding().encode(text).0.into_owned(),
        }
    }

    fn named(name: &str) -> TextEncoding {
        TextEncoding::from_name(name).expect("a known encoding")
    }

    #[test]
    fn unicode_text_is_read_whole_however_the_reads_are_split() {
        for encoding in TextEncoding::UNICODE {
            let raw = encode(TEXT, encoding);
            for step in 1..=raw.len() {
                assert_eq!(
                    read_from(&raw, encoding, 0, step),
                    TEXT.as_bytes(),
                    "{encoding:?} in steps of {step}"
                );
            }
        }
    }

    #[rstest]
    #[case("windows-1252", b"\xe9t\xe9 \x80\n", "été €\n")]
    #[case("windows-1251", b"\xcf\xf0\xe8\xe2\xe5\xf2\n", "Привет\n")]
    #[case("Shift_JIS", b"\x93\xfa\x96{\x8c\xea\n", "日本語\n")]
    #[case("GBK", b"\xc4\xe3\xba\xc3\n", "你好\n")]
    #[case("EUC-KR", b"\xc7\xd1\xb1\xdb\n", "한글\n")]
    fn older_encodings_are_decoded(#[case] name: &str, #[case] raw: &[u8], #[case] expected: &str) {
        for step in 1..=raw.len() {
            assert_eq!(
                read_from(raw, named(name), 0, step),
                expected.as_bytes(),
                "in steps of {step}"
            );
        }
    }

    #[test]
    fn only_a_mark_at_the_start_of_the_file_is_removed() {
        for encoding in TextEncoding::UNICODE {
            let raw = encode("\u{feff}a\n\u{feff}b", encoding);
            assert!(raw.starts_with(encoding.byte_order_mark()));
            for step in 1..=raw.len() {
                assert_eq!(
                    read_from(&raw, encoding, 0, step),
                    "a\n\u{feff}b".as_bytes(),
                    "{encoding:?} in steps of {step}"
                );
                assert_eq!(
                    read_from(&raw, encoding, 8, step),
                    "\u{feff}a\n\u{feff}b".as_bytes(),
                    "{encoding:?} in steps of {step}, later in the file"
                );
            }
        }
    }

    #[test]
    fn the_mark_of_another_encoding_is_text() {
        assert_eq!(read(b"\xef\xbb\xbfa", named("windows-1252")), "ï»¿a");
        assert_eq!(
            read(b"\xff\xfea\0", TextEncoding::Utf16Be),
            "\u{fffe}\u{6100}"
        );
    }

    #[test]
    fn a_file_that_ends_inside_the_mark_keeps_its_bytes() {
        assert_eq!(
            read_from(b"\xef\xbb", TextEncoding::Utf8, 0, 1),
            b"\xef\xbb"
        );
    }

    #[rstest]
    #[case::utf16_half_a_unit(TextEncoding::Utf16Le, b"a\0b", "a\u{fffd}")]
    #[case::utf16_half_a_pair(TextEncoding::Utf16Le, b"\x3d\xd8\n\0a\0", "\u{fffd}\na")]
    #[case::utf32_half_a_unit(TextEncoding::Utf32Le, b"a\0\0\0b\0", "a\u{fffd}")]
    #[case::utf32_surrogate(TextEncoding::Utf32Be, b"\0\0\xd8\0\0\0\0\n", "\u{fffd}\n")]
    #[case::utf32_too_large(TextEncoding::Utf32Be, b"\0\x11\0\0\0\0\0a", "\u{fffd}a")]
    fn malformed_characters_are_replaced(#[case] encoding: TextEncoding, #[case] raw: &[u8], #[case] expected: &str) {
        assert_eq!(read(raw, encoding), expected);
    }

    #[test]
    fn invalid_utf8_is_passed_on() {
        assert_eq!(
            read_from(b"ok \xff end", TextEncoding::Utf8, 0, 2),
            b"ok \xff end"
        );
    }

    #[test]
    fn text_longer_than_the_buffer_is_read_whole() {
        let text = "日本語 line\n".repeat(RAW_BUFFER_BYTES / 4);
        for encoding in TextEncoding::UNICODE {
            assert!(
                read(&encode(&text, encoding), encoding) == text,
                "{encoding:?}"
            );
        }
    }

    #[test]
    fn line_starts_in_raw_bytes_match_the_decoded_lines() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below).expect("fits")
        };

        for encoding in TextEncoding::all() {
            for _ in 0..500 {
                let raw: Vec<u8> = (0..random(40))
                    .map(|_| match random(4) {
                        0 => b'\n',
                        1 => 0,
                        _ => u8::try_from(random(256)).expect("fits"),
                    })
                    .collect();

                let step = random(7) + 1;
                let mut starts = vec![0];
                let mut ends = LineEnds::new(encoding, 0);
                for chunk in raw.chunks(step) {
                    ends.scan(chunk, |start| starts.push(start));
                }

                let whole = read_from(&raw, encoding, 0, step);
                let lines: Vec<&[u8]> = whole.split(|&byte| byte == b'\n').collect();
                assert_eq!(starts.len(), lines.len(), "{encoding:?}: {raw:x?}");

                for (ix, &start) in starts.iter().enumerate() {
                    let from = usize::try_from(start).expect("fits");
                    assert_eq!(
                        read_from(&raw[from..], encoding, start, step),
                        lines[ix..].join(&b'\n'),
                        "{encoding:?} from {start}: {raw:x?}"
                    );
                }
            }
        }
    }
}
