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

//! Finding the lines a search has to look at.

use grep::matcher::{ByteSet, LineMatchKind, LineTerminator, Match, Matcher, NoCaptures};
use grep::regex::RegexMatcher;

const ESCAPE: u8 = 0x1b;
const FIRST_WINDOW_BYTES: usize = 256;

/// Matches lines that the query matches, and lines with an escape character,
/// which have to be checked again without their ANSI codes.
///
/// The escape character must stay out of the regular expression: with a
/// pattern of one byte in it, searching takes up to ten times as long.
#[derive(Debug)]
pub struct LineMatcher<'a> {
    query: &'a RegexMatcher,
    non_matching_bytes: Option<ByteSet>,
}

impl<'a> LineMatcher<'a> {
    /// Finds the lines that may match `query`.
    #[must_use]
    pub fn new(query: &'a RegexMatcher) -> Self {
        let non_matching_bytes = query.non_matching_bytes().cloned().map(|mut bytes| {
            bytes.remove(ESCAPE);
            bytes
        });

        Self {
            query,
            non_matching_bytes,
        }
    }
}

impl Matcher for LineMatcher<'_> {
    type Captures = NoCaptures;
    type Error = <RegexMatcher as Matcher>::Error;

    fn find_at(&self, haystack: &[u8], at: usize) -> Result<Option<Match>, Self::Error> {
        let escape = memchr::memchr(ESCAPE, &haystack[at..]).map(|ix| Match::new(at + ix, at + ix + 1));
        let query = self.query.find_at(haystack, at)?;
        Ok(query.into_iter().chain(escape).min_by_key(Match::start))
    }

    fn new_captures(&self) -> Result<Self::Captures, Self::Error> {
        Ok(NoCaptures::new())
    }

    fn shortest_match_at(&self, haystack: &[u8], at: usize) -> Result<Option<usize>, Self::Error> {
        let escape = memchr::memchr(ESCAPE, &haystack[at..]).map(|ix| at + ix + 1);
        let query = self.query.shortest_match_at(haystack, at)?;
        Ok(query.into_iter().chain(escape).min())
    }

    fn non_matching_bytes(&self) -> Option<&ByteSet> {
        self.non_matching_bytes.as_ref()
    }

    fn line_terminator(&self) -> Option<LineTerminator> {
        self.query.line_terminator()
    }

    fn find_candidate_line(&self, haystack: &[u8]) -> Result<Option<LineMatchKind>, Self::Error> {
        // Either search could run far past the other's match, again for every
        // line, so both look through the same growing windows of whole lines.
        let mut start = 0;
        let mut size = FIRST_WINDOW_BYTES;
        while start < haystack.len() {
            let least = start.saturating_add(size).min(haystack.len());
            let end = memchr::memchr(b'\n', &haystack[least..]).map_or(haystack.len(), |ix| least + ix + 1);
            let escape = memchr::memchr(ESCAPE, &haystack[start..end]).map(|ix| start + ix);
            let before_escape = escape.map_or(end, |escape| {
                memchr::memrchr(b'\n', &haystack[start..escape]).map_or(start, |ix| start + ix + 1)
            });

            let query = if before_escape > start {
                self.query
                    .shortest_match_at(&haystack[..before_escape], start)?
            } else {
                None
            };

            if let Some(found) = query.or(escape) {
                return Ok(Some(LineMatchKind::Confirmed(found)));
            }

            start = end;
            size = size.saturating_mul(2);
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grep::regex::RegexMatcherBuilder;
    use grep::searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
    use std::io;

    #[derive(Default)]
    struct Lines(Vec<u64>);

    impl Sink for Lines {
        type Error = io::Error;

        fn matched(&mut self, _searcher: &Searcher, found: &SinkMatch<'_>) -> io::Result<bool> {
            self.0.extend(found.line_number());
            Ok(true)
        }
    }

    fn lines(matcher: impl Matcher, text: &[u8]) -> Vec<u64> {
        let mut lines = Lines::default();
        SearcherBuilder::new()
            .binary_detection(BinaryDetection::none())
            .line_number(true)
            .build()
            .search_reader(matcher, text, &mut lines)
            .expect("search");

        lines.0
    }

    #[test]
    fn it_finds_the_lines_a_regular_expression_with_the_escape_would() {
        const PARTS: [&str; 16] = [
            "error", "ERR", "err", " ", "\t", "\n", "\n", "\n", "\r\n", "\x1b[31m", "x", "é", "42", "a b", "-", "warn",
        ];
        const QUERIES: [&str; 18] = [
            "error",
            "e",
            "^err",
            "warn$",
            "^$",
            "^",
            "$",
            "x*",
            r"\berr\b",
            r"\s",
            r"\S+\s\d+",
            "[^a]",
            "(?m)^x",
            r"x\z",
            r"\Aerr",
            "err|warn",
            "é",
            "42.*error",
        ];

        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % 1_000_003).expect("fits") % below
        };

        for round in 0..60 {
            // Rounds without an escape have matches further apart than a window.
            let parts = if round % 3 == 0 {
                &PARTS[10..]
            } else {
                &PARTS[..]
            };
            let text: String = (0..random(3000))
                .map(|ix| {
                    if ix % 50 == 49 {
                        "\n"
                    } else {
                        parts[random(parts.len())]
                    }
                })
                .collect();

            for query in QUERIES {
                for ignore_case in [false, true] {
                    let mut builder = RegexMatcherBuilder::new();
                    builder.case_insensitive(ignore_case);
                    let expected = lines(
                        builder.build_many(&[query, "\x1b"]).expect("valid"),
                        text.as_bytes(),
                    );

                    let matcher = builder.build(query).expect("valid");
                    assert_eq!(
                        lines(LineMatcher::new(&matcher), text.as_bytes()),
                        expected,
                        "round {round}, {query:?}, ignore case: {ignore_case}"
                    );
                }
            }
        }
    }
}
