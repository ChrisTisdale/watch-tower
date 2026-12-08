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

use fluent::{FluentArgs, FluentResource, FluentValue, concurrent::FluentBundle};
use icu::decimal::input::Decimal;
use icu::decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu::decimal::{DecimalFormatter, DecimalFormatterPreferences};
use icu::locale::names::{
    DisplayNamesPreferences, LanguageIdentifierDisplayName, LanguageIdentifierDisplayNameOptions,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};
use tracing::warn;
use unic_langid::LanguageIdentifier;

const ENGLISH: &str = include_str!("../locales/en-US.ftl");

/// Catalogs by locale ID and Fluent source: the embedded ones, or test data.
type Catalogs<'a> = &'a [(&'a str, &'a str)];

/// A locale offered in Settings: its ID and the name to show for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleChoice {
    /// The locale ID, such as `de-CH`.
    pub id: String,
    /// The name to show for it, in its own language.
    pub label: String,
}

/// The name of locale `id` in its own language, or `id` itself when ICU has
/// no name for it.
fn native_name(id: &str) -> String {
    let Ok(language) = id.parse::<icu::locale::LanguageIdentifier>() else {
        return id.to_owned();
    };
    LanguageIdentifierDisplayName::try_new_menu_heavy(
        DisplayNamesPreferences::from(icu::locale::Locale::from(language.clone())),
        language,
        LanguageIdentifierDisplayNameOptions::default(),
    )
    .map_or_else(|_| id.to_owned(), |name| name.as_borrowed().to_string())
}

/// The display languages `catalogs` offer: built-in English and every
/// catalog that loads, by its canonical ID.
fn available_locales_in(catalogs: Catalogs<'_>) -> Vec<LocaleChoice> {
    let mut ids = vec!["en-US".to_owned()];
    for &(id, source) in catalogs {
        let Ok(parsed) = id.parse::<LanguageIdentifier>() else {
            continue;
        };
        if id == "en-US" || parsed != id {
            continue;
        }
        if Localization::try_bundle(id, source.to_owned()).is_some() {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| LocaleChoice {
            label: native_name(&id),
            id,
        })
        .collect()
}

/// The display languages that can be chosen, with their native names,
/// including built-in English.
#[must_use]
pub fn available_locales() -> Vec<LocaleChoice> {
    available_locales_in(crate::resources::CATALOGS)
}

struct Localization {
    english: FluentBundle<FluentResource>,
    selected: Option<FluentBundle<FluentResource>>,
    /// The catalog in use: the selected one, or built-in English.
    language: String,
}

impl Localization {
    fn new(locale: &str) -> Self {
        Self::from_catalogs(locale, crate::resources::CATALOGS)
    }

    fn english_only() -> Self {
        Self {
            english: Self::bundle("en-US", ENGLISH),
            selected: None,
            language: "en-US".to_owned(),
        }
    }

    /// The catalog for `locale` from `catalogs`, by full ID and then by
    /// language alone, with English as the fallback.
    fn from_catalogs(locale: &str, catalogs: Catalogs<'_>) -> Self {
        let normalized = normalize_locale(locale);
        let selected = normalized
            .parse::<LanguageIdentifier>()
            .ok()
            .and_then(|id| {
                let full = id.to_string();
                let language = id.language.to_string();
                if full == "en-US" {
                    return None;
                }
                [full.as_str(), language.as_str()]
                    .into_iter()
                    .find_map(|candidate| {
                        let &(_, source) = catalogs.iter().find(|(id, _)| *id == candidate)?;
                        Self::try_bundle(candidate, source.to_owned()).or_else(|| {
                            warn!(
                                locale = candidate,
                                "Invalid locale catalog; falling back to English"
                            );
                            None
                        })
                    })
            });
        let language = selected
            .as_ref()
            .and_then(|bundle| bundle.locales.first())
            .map_or_else(|| "en-US".to_owned(), ToString::to_string);
        Self {
            english: Self::bundle("en-US", ENGLISH),
            selected,
            language,
        }
    }

    /// A bundle for a built-in catalog. A catalog that doesn't load (the
    /// tests check that each one does) gives an empty bundle, so message
    /// keys are shown rather than the application stopping.
    fn bundle(locale: &str, source: &str) -> FluentBundle<FluentResource> {
        Self::try_bundle(locale, source.to_owned()).unwrap_or_else(|| {
            tracing::error!(locale, "Built-in translations failed to load");
            FluentBundle::new_concurrent(vec![LanguageIdentifier::default()])
        })
    }

    fn try_bundle(locale: &str, source: String) -> Option<FluentBundle<FluentResource>> {
        let locale: LanguageIdentifier = locale.parse().ok()?;
        let resource = FluentResource::try_new(source).ok()?;
        let mut bundle = FluentBundle::new_concurrent(vec![locale]);
        // Only arguments from file names need isolating; they use `isolate`.
        bundle.set_use_isolating(false);
        bundle.set_formatter(Some(format_fluent_value));
        bundle.add_resource(resource).ok()?;
        Some(bundle)
    }

    fn translate(&self, id: &str, args: Option<&FluentArgs<'_>>) -> String {
        for bundle in self.selected.iter().chain(std::iter::once(&self.english)) {
            if let Some(pattern) = bundle.get_message(id).and_then(|message| message.value()) {
                let mut errors = Vec::new();
                let text = bundle
                    .format_pattern(pattern, args, &mut errors)
                    .into_owned();
                if !errors.is_empty() {
                    warn_once(id, || {
                        warn!(id, ?errors, "Translation formatted with errors");
                    });
                }
                return text;
            }
        }
        warn_once(id, || {
            warn!(id, "Missing translation; showing its key");
        });
        id.to_owned()
    }
}

/// Runs `log` the first time a problem with message `id` is found, so a
/// message drawn every frame logs once.
fn warn_once(id: &str, log: impl FnOnce()) {
    static WARNED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
    if WARNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.to_owned())
    {
        log();
    }
}

fn effective_locale<'a>(configured: Option<&'a str>, system: Option<&'a str>) -> &'a str {
    configured
        .filter(|locale| !locale.trim().is_empty())
        .or_else(|| system.filter(|locale| !locale.trim().is_empty()))
        .unwrap_or("en-US")
}

/// Turns a POSIX or BCP 47 locale such as `de_DE.UTF-8` into `de-DE`.
fn normalize_locale(locale: &str) -> String {
    locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
}

/// How numbers are formatted: the number locale and whether line numbers are grouped.
struct NumberSettings {
    locale: icu::locale::Locale,
    group_line_numbers: bool,
}

impl NumberSettings {
    fn new(locale: &str, group_line_numbers: bool) -> Self {
        Self {
            locale: normalize_locale(locale)
                .parse()
                .unwrap_or(icu::locale::locale!("en-US")),
            group_line_numbers,
        }
    }
}

/// A formatter for `locale`, or for the default locale if there is no data
/// for it. `None` only if ICU's compiled data is missing.
fn decimal_formatter(locale: &icu::locale::Locale) -> Option<DecimalFormatter> {
    let options = DecimalFormatterOptions::from(GroupingStrategy::Auto);
    DecimalFormatter::try_new(DecimalFormatterPreferences::from(locale), options)
        .or_else(|_| DecimalFormatter::try_new(DecimalFormatterPreferences::default(), options))
        .inspect_err(|err| tracing::error!(error = %err, "No number formatting data"))
        .ok()
}

thread_local! {
    /// The formatter for the last locale used on this thread; formatters can't be shared.
    static FORMATTER: RefCell<Option<(icu::locale::Locale, DecimalFormatter)>> = const { RefCell::new(None) };
}

fn format_in(locale: &icu::locale::Locale, value: i64) -> String {
    FORMATTER.with_borrow_mut(|cache| {
        if !matches!(cache, Some((cached, _)) if cached == locale) {
            *cache = decimal_formatter(locale).map(|formatter| (locale.clone(), formatter));
        }
        cache.as_ref().map_or_else(
            || value.to_string(),
            |(_, formatter)| formatter.format_to_string(&Decimal::from(value)),
        )
    })
}

/// Which locale formats numbers such as line and match counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberFormat<'a> {
    /// Format numbers like the display language.
    MatchLanguage,
    /// Format numbers for the system region.
    System,
    /// Format numbers for this locale.
    Locale(&'a str),
}

/// The locale that formats numbers, given the display language and system locale.
fn number_locale<'a>(format: NumberFormat<'a>, language: &'a str, system: Option<&'a str>) -> &'a str {
    match format {
        NumberFormat::MatchLanguage => language,
        NumberFormat::System => system
            .filter(|locale| !locale.trim().is_empty())
            .unwrap_or(language),
        NumberFormat::Locale(locale) => locale,
    }
}

fn format_fluent_value<M>(value: &FluentValue<'_>, _memoizer: &M) -> Option<String> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    let options = &number.options;
    if number.value.fract() != 0.0
        || number.value.abs() > 9_007_199_254_740_992.0
        || options.minimum_fraction_digits.is_some()
        || options.maximum_fraction_digits.is_some()
        || options.minimum_integer_digits.is_some()
        || options.minimum_significant_digits.is_some()
        || options.maximum_significant_digits.is_some()
        || !options.use_grouping
    {
        return None;
    }
    // A whole number within ±2^53 prints as exact digits, without a fraction.
    number.value.to_string().parse().ok().map(format_integer)
}

static NUMBERS: LazyLock<RwLock<NumberSettings>> = LazyLock::new(|| {
    RwLock::new(NumberSettings::new(
        effective_locale(None, sys_locale::get_locale().as_deref()),
        false,
    ))
});

fn format_integer(value: i64) -> String {
    let locale = NUMBERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .locale
        .clone();
    format_in(&locale, value)
}

/// Formats a 1-based line number for the gutter: grouped only when the user asked for it.
#[must_use]
pub fn format_line_number(value: usize) -> String {
    let numbers = NUMBERS.read().unwrap_or_else(PoisonError::into_inner);
    match i64::try_from(value) {
        Ok(value) if numbers.group_line_numbers => format_in(&numbers.locale, value),
        _ => value.to_string(),
    }
}

static LOCALIZATION: LazyLock<RwLock<Localization>> = LazyLock::new(|| {
    RwLock::new(Localization::new(effective_locale(
        None,
        sys_locale::get_locale().as_deref(),
    )))
});

fn initialize(locale: Option<&str>) {
    let system = sys_locale::get_locale();
    let localization = Localization::new(effective_locale(locale, system.as_deref()));
    *LOCALIZATION.write().unwrap_or_else(PoisonError::into_inner) = localization;
}

/// Applies the display language (`None` follows the system), the number
/// format, and whether line numbers use digit grouping.
pub fn configure(language: Option<&str>, number_format: NumberFormat<'_>, group_line_numbers: bool) {
    initialize(language);
    let system = sys_locale::get_locale();
    let language = effective_locale(language, system.as_deref());
    let numbers = NumberSettings::new(
        number_locale(number_format, language, system.as_deref()),
        group_line_numbers,
    );
    *NUMBERS.write().unwrap_or_else(PoisonError::into_inner) = numbers;
}

/// The native name of the language the interface is shown in.
#[must_use]
pub fn current_language_name() -> String {
    native_name(
        &LOCALIZATION
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .language,
    )
}

/// The system locale's native name, if the system reports one.
#[must_use]
pub fn system_locale_name() -> Option<String> {
    sys_locale::get_locale().map(|locale| native_name(&normalize_locale(&locale)))
}

/// Regions offered for number formatting, with their native names.
#[must_use]
pub fn number_format_locales() -> Vec<LocaleChoice> {
    [
        "en-US", "en-GB", "en-IN", "de-DE", "de-CH", "es-ES", "es-MX", "fr-FR", "fr-CH", "it-IT", "ja-JP", "pt-BR",
        "sv-SE",
    ]
    .into_iter()
    .map(|id| LocaleChoice {
        label: native_name(id),
        id: id.to_owned(),
    })
    .collect()
}

/// The built-in English text of a message, whatever the display language.
#[must_use]
pub fn english_text(id: &str) -> String {
    static ENGLISH_ONLY: LazyLock<Localization> = LazyLock::new(Localization::english_only);
    ENGLISH_ONLY.translate(id, None)
}

/// The message `id` in the display language, formatted with `args`; the
/// English text when the language lacks it, and `id` itself when English does
/// too. [`translate!`](crate::translate!) builds `args` from `name => value` pairs.
#[must_use]
pub fn translate(id: &str, args: Option<&FluentArgs<'_>>) -> String {
    LOCALIZATION
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .translate(id, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn messages_name_the_product_through_one_term() {
        let english = Localization::new("en-US");
        assert_eq!(english.translate("app-title", None), "Watch Tower");
        assert_eq!(english.translate("menu-quit-app", None), "Quit Watch Tower");
    }

    #[test]
    fn english_is_the_only_built_in_language() {
        let choices = available_locales();
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.id.as_str())
                .collect::<Vec<_>>(),
            ["en-US"]
        );
        assert_eq!(choices[0].label, "English (United States)");
        assert_eq!(english_text("app-title"), "Watch Tower");
        assert_eq!(Localization::english_only().language, "en-US");
    }

    #[test]
    fn discovers_only_loadable_catalogs_with_native_names() {
        // Test catalogs only: the application ships English alone.
        let catalogs: Catalogs<'_> = &[
            ("de", "menu-file = Datei"),
            ("fr", "broken = {"),
            ("de-DE", "menu-file = Regional"),
            ("IT", "menu-file = wrong"),
            ("en-US", "menu-file = wrong"),
            ("abc123", "menu-file = wrong"),
        ];
        let choices = available_locales_in(catalogs);
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.id.as_str())
                .collect::<Vec<_>>(),
            ["de", "de-DE", "en-US"]
        );
        assert_eq!(choices[0].label, "Deutsch");
        let german = Localization::from_catalogs("de", catalogs);
        assert_eq!(german.translate("menu-file", None), "Datei");
        assert_eq!(german.language, "de");
        assert_eq!(
            Localization::from_catalogs("fr", catalogs).language,
            "en-US"
        );
        assert_eq!(native_name("not a locale"), "not a locale");
        assert_eq!(native_name("zz"), "zz");
    }

    #[test]
    fn number_format_regions_have_names() {
        let regions = number_format_locales();
        assert!(regions.iter().any(|region| region.id == "de-CH"));
        assert!(regions.iter().all(|region| !region.label.is_empty()));
    }

    #[test]
    fn unsupported_locale_falls_back_to_english() {
        let english = Localization::new("en-US");
        let unsupported = Localization::new("xx-XX");
        assert_eq!(
            unsupported.translate("app-title", None),
            english.translate("app-title", None)
        );
        assert_eq!(unsupported.translate("app-title", None), "Watch Tower");
    }

    #[test]
    fn formats_fluent_arguments() {
        let mut args = FluentArgs::new();
        args.set("count", "3");
        assert_eq!(
            Localization::new("en-US").translate("test-count", Some(&args)),
            "3 results"
        );
    }

    #[rstest]
    #[case("en-US", 1_234_567, "1,234,567")]
    #[case("de_DE.UTF-8", 1_234_567, "1.234.567")]
    #[case("not a locale", 1_234, "1,234")]
    fn formats_numbers_for_the_locale(#[case] locale: &str, #[case] value: i64, #[case] expected: &str) {
        assert_eq!(
            format_in(&NumberSettings::new(locale, false).locale, value),
            expected
        );
    }

    #[rstest]
    #[case(1, "1 match")]
    #[case(2, "2 matches")]
    fn selects_plurals(#[case] count: usize, #[case] expected: &str) {
        let mut localization = Localization::new("en-US");
        localization.selected = Some(Localization::bundle(
            "en-GB",
            "matches = { $count ->\n    [one] { $count } match\n   *[other] { $count } matches\n}",
        ));
        let mut args = FluentArgs::new();
        args.set("count", count);
        assert_eq!(localization.translate("matches", Some(&args)), expected);
    }

    #[rstest]
    #[case(NumberFormat::MatchLanguage, Some("fr-FR"), "de")]
    #[case(NumberFormat::System, Some("fr-FR"), "fr-FR")]
    #[case(NumberFormat::System, None, "de")]
    #[case(NumberFormat::Locale("de-CH"), Some("fr-FR"), "de-CH")]
    fn number_locale_follows_the_setting(
        #[case] format: NumberFormat<'_>,
        #[case] system: Option<&str>,
        #[case] expected: &str,
    ) {
        assert_eq!(number_locale(format, "de", system), expected);
    }

    #[test]
    fn missing_translation_falls_back_to_english() {
        let mut localization = Localization::new("de");
        localization.selected = Some(Localization::bundle("de", "other = Andere"));
        assert_eq!(localization.translate("menu-file", None), "File");
        assert_eq!(
            localization.translate("unknown-message", None),
            "unknown-message"
        );
    }
}
