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

use globset::{GlobBuilder, GlobMatcher};
use grep::matcher::Matcher as _;
use grep::regex::{RegexMatcher, RegexMatcherBuilder};
use std::ffi::OsStr;
use std::fmt;

/// A pattern for the names of the files to open from folders. Upper and lower
/// case are the same.
#[derive(Debug, Clone)]
pub struct NameFilter(Pattern);

#[derive(Debug, Clone)]
enum Pattern {
    Glob(GlobMatcher),
    Regex { text: String, matcher: RegexMatcher },
}

impl NameFilter {
    /// A pattern for the whole name, as in `*.log`.
    ///
    /// # Errors
    /// Returns the error if `pattern` isn't a valid glob.
    pub fn glob(pattern: &str) -> Result<Self, globset::Error> {
        let glob = GlobBuilder::new(pattern).case_insensitive(true).build()?;
        Ok(Self(Pattern::Glob(glob.compile_matcher())))
    }

    /// A regular expression that matches anywhere in the name.
    ///
    /// # Errors
    /// Returns the error if `pattern` isn't a valid regular expression.
    pub fn regex(pattern: &str) -> Result<Self, grep::regex::Error> {
        let matcher = RegexMatcherBuilder::new()
            .case_insensitive(true)
            .build(pattern)?;

        Ok(Self(Pattern::Regex {
            text: pattern.to_owned(),
            matcher,
        }))
    }

    /// Whether the file name `name` matches.
    #[must_use]
    pub fn is_match(&self, name: &OsStr) -> bool {
        match &self.0 {
            Pattern::Glob(glob) => glob.is_match(name),
            Pattern::Regex { matcher, .. } => matcher.is_match(name.as_encoded_bytes()).unwrap_or(false),
        }
    }
}

impl PartialEq for NameFilter {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Pattern::Glob(a), Pattern::Glob(b)) => a.glob() == b.glob(),
            (Pattern::Regex { text: a, .. }, Pattern::Regex { text: b, .. }) => a == b,
            _ => false,
        }
    }
}

impl Eq for NameFilter {}

impl fmt::Display for NameFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Pattern::Glob(glob) => write!(f, "{}", glob.glob()),
            Pattern::Regex { text, .. } => write!(f, "/{text}/"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("*.log", "app.log", true)]
    #[case("*.log", "APP.LOG", true)]
    #[case("*.log", "app.log.1", false)]
    #[case("*.{log,txt}", "app.txt", true)]
    #[case("app", "app.log", false)]
    fn globs_match_the_whole_name(#[case] pattern: &str, #[case] name: &str, #[case] matches: bool) {
        assert_eq!(
            NameFilter::glob(pattern)
                .unwrap()
                .is_match(OsStr::new(name)),
            matches
        );
    }

    #[rstest]
    #[case(r"\.log(\.\d+)?$", "app.log.12", true)]
    #[case(r"\.log(\.\d+)?$", "app.log.gz", false)]
    #[case("app", "My-App.log", true)]
    #[case("^app", "my-app.log", false)]
    #[case("(?-i)app", "APP.log", false)]
    fn regular_expressions_match_anywhere_in_the_name(
        #[case] pattern: &str,
        #[case] name: &str,
        #[case] matches: bool,
    ) {
        assert_eq!(
            NameFilter::regex(pattern)
                .unwrap()
                .is_match(OsStr::new(name)),
            matches
        );
    }

    #[test]
    fn the_same_text_in_another_syntax_is_another_filter() {
        assert_eq!(
            NameFilter::glob("a").unwrap(),
            NameFilter::glob("a").unwrap()
        );
        assert_ne!(
            NameFilter::glob("a").unwrap(),
            NameFilter::regex("a").unwrap()
        );
    }
}
