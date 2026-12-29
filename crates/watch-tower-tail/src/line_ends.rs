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

//! Finding where lines start in a log's raw bytes, without decoding them.

use crate::encoding::TextEncoding;
use crate::to_offset;

/// The line endings [`LineEnds::count`] found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineCount {
    /// How many there are.
    pub lines: usize,
    /// The byte offset just past the last one, if there is any.
    pub end: Option<u64>,
}

/// Finds line starts in raw bytes that arrive in chunks of any size.
///
/// It must find exactly the line endings that [`crate::DecodingReader`] turns
/// into `\n`, or the lines of the index and of a search get different numbers.
#[derive(Debug, Clone)]
pub struct LineEnds {
    newline: &'static [u8],
    offset: u64,
    split_unit: [u8; 4],
    split_len: usize,
}

impl LineEnds {
    /// Starts at byte `offset` of the file, which must be the start of the
    /// file or of a line.
    #[must_use]
    pub const fn new(encoding: TextEncoding, offset: u64) -> Self {
        Self {
            newline: encoding.newline(),
            offset,
            split_unit: [0; 4],
            split_len: 0,
        }
    }

    /// The byte offset just past the last chunk.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// How many line endings `chunk`, the bytes after the last chunk,
    /// completes, and where the last of them ends. Faster than
    /// [`Self::scan`] for encodings that end lines with a single byte.
    pub fn count(&mut self, chunk: &[u8]) -> LineCount {
        if self.newline.len() == 1 {
            let start = self.offset;
            self.offset += to_offset(chunk.len());
            return memchr::memrchr(b'\n', chunk).map_or_else(LineCount::default, |last| LineCount {
                lines: memchr::memchr_iter(b'\n', chunk).count(),
                end: Some(start + to_offset(last) + 1),
            });
        }

        let mut count = LineCount::default();
        self.scan(chunk, |end| {
            count.lines += 1;
            count.end = Some(end);
        });

        count
    }

    /// Calls `line_start` with the byte offset just past each line ending
    /// that `chunk`, the bytes after the last chunk, completes.
    pub fn scan(&mut self, chunk: &[u8], mut line_start: impl FnMut(u64)) {
        let start = self.offset;
        self.offset += to_offset(chunk.len());
        let width = self.newline.len();
        if width == 1 {
            for ix in memchr::memchr_iter(b'\n', chunk) {
                line_start(start + to_offset(ix) + 1);
            }

            return;
        }

        let mut skip = 0;
        if self.split_len > 0 {
            skip = (width - self.split_len).min(chunk.len());
            let filled = self.split_len + skip;
            self.split_unit[self.split_len..filled].copy_from_slice(&chunk[..skip]);
            self.split_len = filled;
            if filled < width {
                return;
            }

            self.split_len = 0;
            if self.split_unit[..width] == *self.newline {
                line_start(start + to_offset(skip));
            }
        }

        let units = &chunk[skip..];
        let (whole, rest) = units.split_at(units.len() - units.len() % width);
        self.split_unit[..rest.len()].copy_from_slice(rest);
        self.split_len = rest.len();

        // Other characters have a 0x0A byte too, such as U+0A05 and U+010A.
        for ix in memchr::memchr_iter(b'\n', whole) {
            let unit = ix - ix % width;
            if whole[unit..unit + width] == *self.newline {
                line_start(start + to_offset(skip + unit + width));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn line_starts(encoding: TextEncoding, offset: u64, chunks: &[&[u8]]) -> Vec<u64> {
        let mut ends = LineEnds::new(encoding, offset);
        let mut starts = Vec::new();
        for chunk in chunks {
            ends.scan(chunk, |start| starts.push(start));
        }

        let len: usize = chunks.iter().map(|chunk| chunk.len()).sum();
        assert_eq!(ends.offset(), offset + to_offset(len));

        let mut ends = LineEnds::new(encoding, offset);
        let mut lines = 0;
        let mut end = None;
        for chunk in chunks {
            let count = ends.count(chunk);
            lines += count.lines;
            end = count.end.or(end);
        }

        assert_eq!((lines, end), (starts.len(), starts.last().copied()));
        assert_eq!(ends.offset(), offset + to_offset(len));
        starts
    }

    #[rstest]
    #[case::utf8(TextEncoding::Utf8, b"a\n\nb", &[2, 3])]
    #[case::utf16_le(TextEncoding::Utf16Le, b"a\0\n\0\n\0b\0", &[4, 6])]
    #[case::utf16_be(TextEncoding::Utf16Be, b"\0a\0\n\0\n\0b", &[4, 6])]
    #[case::utf32_le(TextEncoding::Utf32Le, b"a\0\0\0\n\0\0\0b\0\0\0", &[8])]
    #[case::utf32_be(TextEncoding::Utf32Be, b"\0\0\0a\0\0\0\n\0\0\0b", &[8])]
    #[case::utf16_le_other_characters(TextEncoding::Utf16Le, b"\x05\x0a\x0a\x01\x0a\x0a\0\x0a\0\x01", &[])]
    #[case::utf16_be_other_characters(TextEncoding::Utf16Be, b"\x0a\x05\x01\x0a\x0a\x0a\x0a\0\x01\0", &[])]
    #[case::utf32_le_other_characters(TextEncoding::Utf32Le, b"\x0a\x01\0\0\0\x0a\0\0\0\0\x0a\0", &[])]
    fn line_starts_are_the_same_however_the_bytes_are_split(
        #[case] encoding: TextEncoding,
        #[case] raw: &[u8],
        #[case] expected: &[u64],
    ) {
        for first in 0..=raw.len() {
            for second in first..=raw.len() {
                let chunks = [&raw[..first], &raw[first..second], &raw[second..]];
                assert_eq!(
                    line_starts(encoding, 0, &chunks),
                    expected,
                    "split at {first} and {second}"
                );
            }
        }
    }

    #[test]
    fn offsets_count_from_where_the_scan_starts() {
        assert_eq!(
            line_starts(TextEncoding::Utf16Le, 100, &[b"a\0\n", b"\0"]),
            [104]
        );
    }

    #[test]
    fn half_a_line_ending_is_none() {
        assert_eq!(line_starts(TextEncoding::Utf16Le, 0, &[b"a\0\n"]), []);
    }
}
