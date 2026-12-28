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

use crate::current_language;
use icu::locale::subtags::{Language, Script};
use icu::locale::{LanguageIdentifier, LocaleExpander};
use tracing::debug;

/// A language and the script it is written in, to compare with the language
/// tags of a font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenLanguage {
    language: Language,
    script: Option<Script>,
}

impl WrittenLanguage {
    /// The display language.
    #[must_use]
    pub fn current() -> Self {
        Self::new(&current_language())
    }

    /// The language of a tag such as `en` or `zh-TW`.
    #[must_use]
    pub fn new(tag: &str) -> Self {
        let mut id = tag
            .parse::<LanguageIdentifier>()
            .inspect_err(|err| debug!(tag, error = %err, "Couldn't read a language tag"))
            .unwrap_or(LanguageIdentifier::UNKNOWN);

        LocaleExpander::new_extended().maximize(&mut id);
        Self {
            language: id.language,
            script: id.script,
        }
    }

    /// Whether `tag` includes this language: it names the language (`en`), its
    /// script (`Latn`) or both (`en-Latn`).
    #[must_use]
    pub fn is_covered_by(self, tag: &str) -> bool {
        if let Ok(script) = tag.parse::<Script>() {
            return self.script == Some(script);
        }

        tag.parse::<LanguageIdentifier>()
            .is_ok_and(|id| id.language == self.language && (id.script.is_none() || id.script == self.script))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("en", &["en", "en-US", "en-Latn", "Latn"], &["zh", "zh-Hans", "Cyrl", "de", "enm", ""])]
    #[case("de", &["de", "Latn"], &["en", "Cyrl"])]
    #[case("ru", &["ru", "Cyrl"], &["Latn", "uk"])]
    #[case("zh-CN", &["zh", "zh-Hans", "Hans"], &["zh-Hant", "Latn", "ja"])]
    #[case("zh-TW", &["zh", "zh-Hant"], &["zh-Hans"])]
    #[case("ja", &["ja", "Jpan"], &["zh", "Latn"])]
    fn a_language_is_covered_by_its_own_tags(
        #[case] language: &str,
        #[case] covering: &[&str],
        #[case] others: &[&str],
    ) {
        let language = WrittenLanguage::new(language);
        for tag in covering {
            assert!(language.is_covered_by(tag), "{tag}");
        }

        for tag in others {
            assert!(!language.is_covered_by(tag), "{tag}");
        }
    }
}
