/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};
use tracing::warn;
use unic_langid::LanguageIdentifier;

const ENGLISH: &str = include_str!("../locales/en.ftl");

/// The ID of the built-in English catalog, used for every English region
/// without a catalog of its own.
const ENGLISH_ID: &str = "en";

const LANGUAGE_NAME: &str = "language-name";

const NUMBER_FORMATS: &[(&str, &str)] = &[
    ("en-US", "number-format-en-US"),
    ("en-GB", "number-format-en-GB"),
    ("en-IN", "number-format-en-IN"),
    ("de-DE", "number-format-de-DE"),
    ("de-CH", "number-format-de-CH"),
    ("es-ES", "number-format-es-ES"),
    ("es-MX", "number-format-es-MX"),
    ("fr-FR", "number-format-fr-FR"),
    ("fr-CH", "number-format-fr-CH"),
    ("it-IT", "number-format-it-IT"),
    ("ja-JP", "number-format-ja-JP"),
    ("pt-BR", "number-format-pt-BR"),
    ("sv-SE", "number-format-sv-SE"),
];

type Catalogs<'a> = &'a [(&'a str, &'a str)];

/// A locale offered in Settings: its ID and the name to show for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleChoice {
    /// The locale ID, such as `de-CH`.
    pub id: String,
    /// The name to show for it.
    pub label: String,
}

fn language_name(bundle: &FluentBundle<FluentResource>, id: &str) -> String {
    bundle
        .get_message(LANGUAGE_NAME)
        .and_then(|message| message.value())
        .map_or_else(
            || id.to_owned(),
            |pattern| {
                bundle
                    .format_pattern(pattern, None, &mut Vec::new())
                    .into_owned()
            },
        )
}

fn region_name(id: &str) -> String {
    NUMBER_FORMATS
        .iter()
        .find(|(region, _)| *region == id)
        .map_or_else(|| id.to_owned(), |(_, message)| translate(message, None))
}

fn available_locales_in(catalogs: Catalogs<'_>) -> Vec<LocaleChoice> {
    let mut choices = vec![LocaleChoice {
        id: ENGLISH_ID.to_owned(),
        label: english_text(LANGUAGE_NAME),
    }];

    for &(id, source) in catalogs {
        let Ok(parsed) = id.parse::<LanguageIdentifier>() else {
            continue;
        };

        if id == ENGLISH_ID || parsed != id {
            continue;
        }

        if let Some(bundle) = Localization::try_bundle(id, source.to_owned()) {
            choices.push(LocaleChoice {
                id: id.to_owned(),
                label: language_name(&bundle, id),
            });
        }
    }

    choices.sort_by(|a, b| a.id.cmp(&b.id));
    choices.dedup_by(|a, b| a.id == b.id);
    choices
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
    language: String,
}

impl Localization {
    fn new(locale: &str) -> Self {
        Self::from_catalogs(locale, crate::resources::CATALOGS)
    }

    fn english_only() -> Self {
        Self {
            english: Self::bundle(ENGLISH_ID, ENGLISH),
            selected: None,
            language: ENGLISH_ID.to_owned(),
        }
    }

    fn from_catalogs(locale: &str, catalogs: Catalogs<'_>) -> Self {
        let normalized = normalize_locale(locale);
        let selected = normalized
            .parse::<LanguageIdentifier>()
            .ok()
            .and_then(|id| {
                let full = id.to_string();
                let language = id.language.to_string();
                [full.as_str(), language.as_str()]
                    .into_iter()
                    .take_while(|candidate| *candidate != ENGLISH_ID)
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
            .map_or_else(|| ENGLISH_ID.to_owned(), ToString::to_string);

        Self {
            english: Self::bundle(ENGLISH_ID, ENGLISH),
            selected,
            language,
        }
    }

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
        .unwrap_or(ENGLISH_ID)
}

fn normalize_locale(locale: &str) -> String {
    locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
}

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

fn decimal_formatter(locale: &icu::locale::Locale) -> Option<DecimalFormatter> {
    let options = DecimalFormatterOptions::from(GroupingStrategy::Auto);
    DecimalFormatter::try_new(DecimalFormatterPreferences::from(locale), options)
        .or_else(|_| DecimalFormatter::try_new(DecimalFormatterPreferences::default(), options))
        .inspect_err(|err| tracing::error!(error = error_field(err), "No number formatting data"))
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NumberFormat<'a> {
    /// Format numbers like the display language.
    MatchLanguage,
    /// Format numbers for the system region.
    System,
    /// Format numbers for this locale.
    Locale(&'a str),
}

fn number_locale<'a>(format: &NumberFormat<'a>, language: &'a str, system: Option<&'a str>) -> &'a str {
    match *format {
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

fn parse_in(locale: &icu::locale::Locale, text: &str) -> Option<usize> {
    let native_digits = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9].map(|digit| format_in(locale, digit));
    let digit_of = |typed: char| {
        typed
            .to_digit(10)
            .and_then(|digit| usize::try_from(digit).ok())
            .or_else(|| {
                native_digits
                    .iter()
                    .position(|digit| digit.chars().eq([typed]))
            })
    };

    let is_apostrophe = |separator: char| matches!(separator, '\'' | '\u{2019}');
    let same_separator = |typed: char, shown: char| {
        typed == shown
            || (typed.is_whitespace() && shown.is_whitespace())
            || (is_apostrophe(typed) && is_apostrophe(shown))
    };

    let grouped = format_in(locale, i64::MAX);
    let mut number: Option<usize> = None;
    for typed in text.trim().chars() {
        if let Some(digit) = digit_of(typed) {
            number = Some(
                number
                    .unwrap_or_default()
                    .saturating_mul(10)
                    .saturating_add(digit),
            );
        } else if number.is_none() || !grouped.chars().any(|shown| same_separator(typed, shown)) {
            return None;
        }
    }

    number.filter(|&number| number > 0)
}

/// Reads a 1-based line number written as the application shows numbers:
/// plain, or with the digits and the grouping of the number locale. A number
/// too large for `usize` becomes the largest one.
#[must_use]
pub fn parse_line_number(text: &str) -> Option<usize> {
    let locale = NUMBERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .locale
        .clone();

    parse_in(&locale, text)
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
pub fn configure(language: Option<&str>, number_format: &NumberFormat<'_>, group_line_numbers: bool) {
    initialize(language);
    let system = sys_locale::get_locale();
    let language = effective_locale(language, system.as_deref());
    let numbers = NumberSettings::new(
        number_locale(number_format, language, system.as_deref()),
        group_line_numbers,
    );

    *NUMBERS.write().unwrap_or_else(PoisonError::into_inner) = numbers;
}

/// The ID of the language the interface is shown in: the catalog in use, which
/// is English when the configured or system language has none.
#[must_use]
pub fn current_language() -> String {
    LOCALIZATION
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .language
        .clone()
}

/// The native name of the language the interface is shown in.
#[must_use]
pub fn current_language_name() -> String {
    let localization = LOCALIZATION.read().unwrap_or_else(PoisonError::into_inner);
    let bundle = localization
        .selected
        .as_ref()
        .unwrap_or(&localization.english);

    language_name(bundle, &localization.language)
}

/// The system locale, if the system reports one: its name in the display
/// language when it is one of the regions offered for number formatting, and
/// its ID otherwise.
#[must_use]
pub fn system_locale_name() -> Option<String> {
    sys_locale::get_locale().map(|locale| region_name(&normalize_locale(&locale)))
}

/// Regions offered for number formatting, named in the display language.
#[must_use]
pub fn number_format_locales() -> Vec<LocaleChoice> {
    NUMBER_FORMATS
        .iter()
        .map(|&(id, message)| LocaleChoice {
            id: id.to_owned(),
            label: translate(message, None),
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

#[must_use]
fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn messages_name_the_product_through_one_term() {
        let english = Localization::new("en");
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
            ["en"]
        );
        assert_eq!(choices[0].label, "English");
        assert_eq!(english_text("app-title"), "Watch Tower");
        assert_eq!(Localization::english_only().language, "en");
    }

    fn message_variables(source: &str) -> BTreeMap<&str, BTreeSet<&str>> {
        let mut messages: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut current = None;
        for line in source.lines().filter(|line| !line.starts_with('#')) {
            if line.starts_with(|first: char| first.is_ascii_alphabetic() || first == '-') {
                current = line.split_once(" =").map(|(id, _)| id);
            }

            if let Some(id) = current {
                messages
                    .entry(id)
                    .or_default()
                    .extend(line.split('$').skip(1).filter_map(|rest| {
                        rest.split(|next: char| !next.is_ascii_alphanumeric() && next != '-' && next != '_')
                            .next()
                    }));
            }
        }

        messages
    }

    #[test]
    fn catalogs_have_the_messages_and_variables_of_english() {
        let english = message_variables(ENGLISH);
        assert!(english["quit-title"].iter().eq(&["tabs", "windows"]));
        for (id, source) in crate::resources::CATALOGS {
            let catalog = message_variables(source);
            let differing: Vec<_> = english
                .keys()
                .chain(catalog.keys())
                .filter(|message| english.get(*message) != catalog.get(*message))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();

            assert!(
                differing.is_empty(),
                "{id} differs from English in {differing:?}"
            );
        }
    }

    #[test]
    fn discovers_only_loadable_catalogs_with_native_names() {
        let catalogs: Catalogs<'_> = &[
            ("de", "language-name = Deutsch\nmenu-file = Datei"),
            ("fr", "broken = {"),
            ("de-DE", "menu-file = Regional"),
            ("IT", "menu-file = wrong"),
            ("en", "menu-file = wrong"),
            ("abc123", "menu-file = wrong"),
        ];

        let choices = available_locales_in(catalogs);
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.id.as_str())
                .collect::<Vec<_>>(),
            ["de", "de-DE", "en"]
        );
        assert_eq!(choices[0].label, "Deutsch");
        assert_eq!(choices[1].label, "de-DE", "a catalog without a name");
        let german = Localization::from_catalogs("de", catalogs);
        assert_eq!(german.translate("menu-file", None), "Datei");
        assert_eq!(german.language, "de");
        assert_eq!(Localization::from_catalogs("fr", catalogs).language, "en");
    }

    #[rstest]
    #[case("en", "en", "File")]
    #[case("en-US", "en", "File")]
    #[case("en_GB.UTF-8", "en", "File")]
    #[case("en-AU", "en-AU", "Regional")]
    fn english_regions_share_one_catalog(#[case] locale: &str, #[case] language: &str, #[case] file: &str) {
        let catalogs: Catalogs<'_> = &[("en", "menu-file = wrong"), ("en-AU", "menu-file = Regional")];
        let english = Localization::from_catalogs(locale, catalogs);
        assert_eq!(english.language, language);
        assert_eq!(english.translate("menu-file", None), file);
    }

    #[test]
    fn number_format_regions_have_names() {
        let regions = number_format_locales();
        assert!(regions.iter().all(|region| region.label.ends_with(')')));
        assert_eq!(region_name("de-CH"), "German (Switzerland)");
        assert_eq!(region_name("nl-NL"), "nl-NL");
    }

    #[test]
    fn unsupported_locale_falls_back_to_english() {
        let english = Localization::new("en");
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
            Localization::new("en").translate("test-count", Some(&args)),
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
    #[case::plain("en-US", "48210", Some(48_210))]
    #[case::grouped("en-US", "48,210", Some(48_210))]
    #[case::surrounding_spaces("en-US", " 48,210 ", Some(48_210))]
    #[case::indian_groups("en-IN", "12,34,567", Some(1_234_567))]
    #[case::points("de-DE", "48.210", Some(48_210))]
    #[case::apostrophe("de-CH", "48’210", Some(48_210))]
    #[case::typed_apostrophe("de-CH", "48'210", Some(48_210))]
    #[case::typed_space("fr-FR", "48 210", Some(48_210))]
    #[case::native_digits("ar-EG", "٤٨٬٢١٠", Some(48_210))]
    #[case::too_large("en-US", "99999999999999999999999", Some(usize::MAX))]
    #[case::zero("en-US", "0", None)]
    #[case::empty("en-US", "", None)]
    #[case::negative("en-US", "-5", None)]
    #[case::fraction("en-US", "1.5", None)]
    #[case::other_separator("de-DE", "48,210", None)]
    #[case::only_a_separator("en-US", ",", None)]
    #[case::text("en-US", "line 5", None)]
    fn reads_line_numbers_as_the_locale_shows_them(
        #[case] locale: &str,
        #[case] text: &str,
        #[case] expected: Option<usize>,
    ) {
        assert_eq!(
            parse_in(&NumberSettings::new(locale, false).locale, text),
            expected
        );
    }

    #[test]
    fn every_number_format_reads_back_what_it_shows() {
        for (id, _) in NUMBER_FORMATS {
            let locale = NumberSettings::new(id, false).locale;
            for number in [7, 1_234, 48_210, 1_234_567_890] {
                let shown = format_in(&locale, number);
                assert_eq!(
                    parse_in(&locale, &shown),
                    usize::try_from(number).ok(),
                    "{id}: {shown}"
                );
            }
        }
    }

    #[rstest]
    #[case(1, "1 match")]
    #[case(2, "2 matches")]
    fn selects_plurals(#[case] count: usize, #[case] expected: &str) {
        let mut localization = Localization::new("en");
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
        assert_eq!(number_locale(&format, "de", system), expected);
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
