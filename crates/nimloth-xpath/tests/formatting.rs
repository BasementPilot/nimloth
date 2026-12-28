//! Picture formatting: fn:format-integer, fn:format-number and the
//! date/time formatting functions (F&O 3.1 §4.6, §4.7, §9.8).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

use nimloth_functions::DecimalFormat;
use nimloth_xdm::QName;
use nimloth_xpath::{DynamicContext, StaticContext, compile};

#[test]
fn format_integer() {
    assert_eval("format-integer(123, '0000')", "0123");
    assert_eval("format-integer(1500000, '#,##0')", "1,500,000");
    assert_eval("format-integer(-123, '99999')", "-00123");
    assert_eval("format-integer(21, '1;o')", "21st");
    assert_eval("format-integer(12, '1;o')", "12th");
    assert_eval("format-integer(28, 'a')", "ab");
    assert_eval("format-integer(1999, 'I')", "MCMXCIX");
    assert_eval("format-integer(14, 'Ww')", "Fourteen");
    assert_eval("format-integer(2, 'W;o')", "SECOND");
    assert_eval("format-integer(123, 'w')", "one hundred and twenty-three");
    assert_eval("format-integer((), '1')", "");
    assert_eval("format-integer(1234, '()Ww;o')", "1234th");
    assert_eval("format-integer(99999999999999999999, '#,##0')", "99,999,999,999,999,999,999");
    assert_error("format-integer(1, '')", "FODF1310");
    assert_error("format-integer(1, '0#')", "FODF1310");
    assert_error("format-integer(1, '1;x')", "FODF1310");
}

#[test]
fn format_number() {
    assert_eval("format-number(12345.6, '#,###.00')", "12,345.60");
    assert_eval("format-number(0.14, '01%')", "14%");
    assert_eval("format-number(-6, '000')", "-006");
    assert_eval("format-number(1234.5678, '00.000e0')", "12.346e2");
    assert_eval("format-number(0.99999999, '0.0e0')", "10.0e-1");
    assert_eval("format-number(-1, '0;(0)')", "(1)");
    assert_eval("format-number(xs:double('NaN'), '0')", "NaN");
    assert_eval("format-number((), '0')", "NaN");
    assert_eval("format-number(xs:double('1e308'), '0%')", "Infinity%");
    assert_eval("format-number(2.5, '0')", "2");
    assert_eval("format-number(3.5, '0')", "4");
    assert_error("format-number(1, '0.0.0')", "FODF1310");
    assert_error("format-number(1, '0', 'nosuchformat')", "FODF1280");
}

#[test]
fn named_decimal_formats() {
    let mut context = StaticContext::default();
    let mut ch = DecimalFormat::default();
    ch.set_property("decimal-separator", ",").unwrap();
    ch.set_property("grouping-separator", ".").unwrap();
    context.set_decimal_format(Some(QName::local("de")), ch);
    let expr = compile("format-number(1234.5, '#.##0,00', 'de')", &context).unwrap();
    let result = expr.evaluate(&DynamicContext::new()).unwrap();
    assert_eq!(result.first().unwrap().string_value().unwrap(), "1.234,50");
    // The same picture means something else in another format, also right after it was used.
    let source = "for $i in 1 to 3 return \
                  (format-number(1234.5, '0,0'), format-number(1234.5, '0,0', 'de'), format-number(-2, '0;0-'))";
    let result = compile(source, &context).unwrap().evaluate(&DynamicContext::new()).unwrap();
    let found: Vec<String> = result.iter().map(|i| i.string_value().unwrap()).collect();
    assert_eq!(found, ["1,2,3,4", "1234,5", "2-"].repeat(3));
    assert!(DecimalFormat::default().set_property("zero-digit", "1").is_err());
}

#[test]
fn format_dates() {
    assert_eval("format-date(xs:date('2002-12-31'), '[D1o] [MNn], [Y]')", "31st December, 2002");
    assert_eval("format-date(xs:date('2002-12-31'), '[FNn], [D01]/[M01]/[Y01]')", "Tuesday, 31/12/02");
    assert_eval("format-date(xs:date('2002-12-31'), '[MN,*-3] [YI]')", "DEC MMII");
    assert_eval("format-date(xs:date('2002-12-31'), '[W]')", "1");
    assert_eval("format-time(xs:time('15:58:45.762'), '[h]:[m01] [PN] [f001]')", "3:58 PM 762");
    assert_eval(
        "format-dateTime(xs:dateTime('2002-12-31T15:58:45-05:00'), '[H01]:[m01] [Z] [z]')",
        "15:58 -05:00 GMT-05:00",
    );
    assert_eval("format-date(xs:date('2002-12-31'), '[Y]', 'fi', (), ())", "[Language: en]2002");
    assert_eval("format-date(xs:date('2002-12-31'), '[Y]', (), 'CB', ())", "[Calendar: AD]2002");
    assert_eval("format-date((), '[Y]')", "");
    assert_error("format-date(xs:date('2002-12-31'), '[H]')", "FOFD1350");
    assert_error("format-date(xs:date('2002-12-31'), '[Q]')", "FOFD1340");
    assert_error("format-date(xs:date('2002-12-31'), '[Y', (), (), ())", "FOFD1340");
    assert_error("format-date(xs:date('2002-12-31'), '[Y]', (), 'NOSUCH', ())", "FOFD1340");
}

#[test]
fn dates_in_other_calendars() {
    let date = |date: &str, picture: &str, language: &str, calendar: &str, expected: &str| {
        assert_eval(&format!("format-date(xs:date('{date}'), '{picture}', '{language}', '{calendar}', ())"), expected);
    };
    date("1917-11-07", "[D] [MNn] [Y] [C]", "en", "OS", "25 October 1917 os");
    date("1917-11-07", "[FNn], [d]", "de", "Q{}OS", "Mittwoch, 298");
    date("2024-07-08", "[D] [MNn] [Y] [EN]", "en", "AH", "1 Muharram 1446 AH");
    date("2024-03-20", "[D] [MNn] [Y]", "en", "AM", "10 Adar II 5784");
    date("2023-03-20", "[D] [Mn] [M] [Y]", "fr", "AM", "27 adar 6 5783");
    date("2024-03-20", "[D] [MNn] [Y]", "de", "SH", "1 Farwardin 1403");
    date("2023-09-11", "[D] [MNn] [Y] [d]", "en", "EE", "6 Pagumen 2015 366");
    date("2024-03-21", "[Y]-[M01]-[D01]", "en", "SE", "1946-01-01");
    date("2024-05-06", "[MNn] [Y] [EN]", "en", "BE", "May 2567 BE");
    date("2019-05-01", "[ENn] [Y]", "en", "JE", "Reiwa 1");
    date("2019-04-30", "[ENn] [Y], [W]", "en", "JE", "Heisei 31, 18");
    date("-0044-03-15", "[Y] [EN]", "en", "CE", "44 BCE");
    date("2024-03-15", "[EN] [C]", "en", "CE", "CE ce");
    date("2024-07-08", "[MNn,3-3]", "en", "AH", "Muh");
    // Days before the calendar starts, or that its rules do not cover.
    date("0600-01-01", "[Y]", "en", "AH", "[Calendar: AD]600");
    date("1800-01-01", "[Y] [EN]", "en", "JE", "[Calendar: AD]1800 AD");
    date("2200-01-01", "[Y]", "de", "SH", "[Calendar: AD]2200");
    date("2024-07-08", "[Y]", "en", "KY", "[Calendar: AD]2024");
    assert_eval("format-time(xs:time('10:00:00'), '[H]', 'en', 'AH', ())", "10");
    assert_eval("format-time(xs:time('10:00:00'), '[H]', 'en', 'KY', ())", "[Calendar: AD]10");
    assert_eval("format-dateTime(xs:dateTime('2024-07-08T10:00:00'), '[Y] [H]', 'en', 'AH', ())", "1446 10");
}

#[track_caller]
fn integer(n: &str, picture: &str, language: &str, expected: &str) {
    assert_eval(&format!("format-integer({n}, '{picture}', '{language}')"), expected);
}

#[test]
fn integers_in_other_languages() {
    integer("0", "w", "de", "null");
    integer("21", "w", "de", "einundzwanzig");
    integer("1234567", "w", "de", "eine million zweihundertvierunddreißigtausendfünfhundertsiebenundsechzig");
    integer("30", "W", "de", "DREISSIG");
    integer("2000000", "Ww", "de-AT", "Zwei Millionen");
    integer("71", "w", "fr", "soixante-et-onze");
    integer("80", "w", "fr", "quatre-vingts");
    integer("81", "Ww", "FR", "Quatre-Vingt-Un");
    integer("200", "w", "fr", "deux cents");
    integer("203", "w", "fr", "deux cent trois");
    integer("1000", "w", "fr", "mille");
    integer("26", "w", "es", "veintiséis");
    integer("101", "w", "es", "ciento uno");
    integer("1600", "w", "es", "mil seiscientos");
    integer("23", "w", "it", "ventitré");
    integer("128", "w", "it", "centoventotto");
    integer("2000", "w", "it", "duemila");
    integer("-5", "w", "it", "-cinque");
    // Languages without data use the default language.
    integer("2", "w", "fi", "two");
    integer("2", "w", "", "two");
    integer("2", "w", "dex", "two");
    // Numbers without words are written in digits.
    integer("1000000000000000000", "w", "de", "1000000000000000000");
    integer("999999999999999999999999999999999999999999", "w;o", "fr", "999999999999999999999999999999999999999999e");
}

#[test]
fn ordinals_in_other_languages() {
    integer("3", "w;o", "de", "dritte");
    integer("120", "w;o", "de", "einhundertzwanzigste");
    integer("1", "w;o", "fr", "premier");
    integer("21", "w;o", "fr", "vingt-et-unième");
    integer("22", "w;o", "es", "vigésimo segundo");
    integer("33", "w;o", "it", "trentatreesimo");
    integer("1", "1;o", "de", "1.");
    integer("1234", "#.##0;o", "de", "1.234.");
    integer("1", "1;o", "fr", "1er");
    integer("2", "1;o", "fr", "2e");
    integer("1001", "1;o", "fr", "1001e");
    integer("2", "1;o", "es", "2.º");
    integer("2", "1;o", "it", "2º");
}

#[test]
fn forms_of_words() {
    // F&O §4.6.1: the ending of the word for one.
    for (ending, word) in
        [("-e", "siebte"), ("-er", "siebter"), ("-es", "siebtes"), ("-en", "siebten"), ("-em", "siebtem")]
    {
        integer("7", &format!("w;o({ending})"), "de", word);
    }
    integer("1", "w;c(-e)", "de", "eine");
    integer("1", "w;c(-s)", "de", "eins");
    integer("1", "w;c(-ein)", "de", "ein");
    integer("200", "w;c(-a)", "es", "doscientas");
    integer("2", "w;o(-a)", "es", "segunda");
    integer("1", "w;o(-er)", "es", "primer");
    integer("21", "w;c(-e)", "fr", "vingt-et-une");
    integer("1", "1;o(-ère)", "fr", "1re");
    integer("2", "1;o(-a)", "es", "2.ª");
    integer("2", "1;o(-as)", "es", "2.ᵃˢ");
    integer("2", "1;o(-a)", "it", "2ª");
    // Rule sets of the CLDR.
    integer("20", "Ww;o(%spellout-ordinal)", "de", "Zwanzigste");
    integer("1984", "w;c(%spellout-numbering-year)", "de", "neunzehnhundertvierundachtzig");
    integer("1984", "w;c(%spellout-numbering-year)", "en", "nineteen eighty-four");
    integer("1905", "w;c(%spellout-numbering-year)", "en", "nineteen oh-five");
    integer("123", "w;c(%spellout-cardinal-verbose)", "en", "one hundred and twenty-three");
    integer("5", "w;o(%spellout-ordinal-feminine)", "it", "quinta");
    integer("5", "1;o(%digits-ordinal-feminine)", "it", "5ª");
    integer("5", "1;o(%spellout-ordinal-feminine)", "it", "5ª");
    // Unknown forms and private rule sets are ignored.
    integer("7", "w;o(-xyz)", "de", "siebte");
    integer("7", "w;o(er)", "de", "siebte");
    integer("7", "w;o(%spellout-nonsense)", "de", "siebte");
    integer("7", "w;o(%%et-un)", "fr", "septième");
    integer("7", "1;c(-e)", "fr", "7");
}

#[track_caller]
fn date(value: &str, picture: &str, language: &str, expected: &str) {
    assert_eval(&format!("format-dateTime(xs:dateTime('{value}'), '{picture}', '{language}', (), ())"), expected);
}

#[test]
fn dates_in_other_languages() {
    let d = "2026-03-01T15:00:00";
    date(d, "[FNn], [D1o] [MNn] [Y]", "de", "Sonntag, 1. März 2026");
    date(d, "[Fn] [D1o] [Mn] [Y]", "fr", "dimanche 1er mars 2026");
    date(d, "[Fn], [D] de [Mn] de [Y]", "es", "domingo, 1 de marzo de 2026");
    date(d, "[Fn] [D1o] [Mn] [Y]", "it-CH", "domenica 1º marzo 2026");
    date(d, "[FNn], [D1o] [MNn]", "en-GB", "Sunday, 1st March");
    date(d, "[Dwo] [MN]", "de", "erste MÄRZ");
    // Usual abbreviations; names without a fitting one are cut.
    date(d, "[MNn,*-3] [FNn,*-2]", "de", "Mär So");
    date(d, "[FNn,3-3]", "de", "Son");
    date("2026-09-01T00:00:00", "[MNn,*-4] [MNn,*-3] [MNn,*-5]", "de", "Sept Sep Sept");
    date("2026-07-01T00:00:00", "[Mn,*-5] [Mn,*-3]", "fr", "juil jui");
    date("2026-05-01T00:00:00", "[MNn,5-9]|", "de", "Mai  |");
    // Halves of the day and eras.
    date(d, "[h] [PN]", "de", "3 PM");
    date(d, "[Pn]", "es", "p.\u{202f}m.");
    date(d, "[Pn,*-2]", "es", "pm");
    date(d, "[Y] [ENn]", "de", "2026 n. Chr.");
    date(d, "[EN]", "it", "D.C.");
    date("-0043-03-15T12:00:00", "[ENn]", "fr", "av. J.-C.");
    // Languages without data.
    date(d, "[MNn]", "fi", "[Language: en]March");
    date(d, "[MNn]", "eng", "[Language: en]March");
}

/// Formats with `[Y0001]-[M01]-[D01]T[H01]:[m01] [Z] [ZN]` at a place.
#[track_caller]
fn at(value: &str, place: &str, expected: &str) {
    let picture = "[Y0001]-[M01]-[D01]T[H01]:[m01] [Z] [ZN]";
    assert_eval(&format!("format-dateTime(xs:dateTime('{value}'), '{picture}', (), (), '{place}')"), expected);
}

#[test]
fn places_that_are_time_zones() {
    // F&O §9.8.4.8 and §9.8.4.6.
    at("2010-02-15T12:00:00Z", "America/New_York", "2010-02-15T07:00 -05:00 EST");
    at("2010-07-15T12:00:00Z", "America/New_York", "2010-07-15T08:00 -04:00 EDT");
    at("2018-01-01T12:00:00+05:30", "America/New_York", "2018-01-01T01:30 -05:00 EST");
    at("2024-12-31T23:30:00Z", "Asia/Tokyo", "2025-01-01T08:30 +09:00 JST");
    // Directly before and at the changes, by explicit times and by rules.
    at("2024-03-31T00:59:59Z", "Europe/Berlin", "2024-03-31T01:59 +01:00 CET");
    at("2024-03-31T01:00:00Z", "Europe/Berlin", "2024-03-31T03:00 +02:00 CEST");
    at("2460-10-31T00:59:59Z", "Europe/Berlin", "2460-10-31T02:59 +02:00 CEST");
    at("2460-10-31T01:00:00Z", "Europe/Berlin", "2460-10-31T02:00 +01:00 CET");
    at("3000-01-01T00:00:00Z", "Australia/Sydney", "3000-01-01T11:00 +11:00 AEDT");
    // Double summer time, half hours, winter time with a negative saving.
    at("1945-06-01T00:00:00Z", "Europe/London", "1945-06-01T02:00 +02:00 BDST");
    at("2024-07-01T00:00:00Z", "Australia/Lord_Howe", "2024-07-01T10:30 +10:30 +10:30");
    at("2024-07-01T00:00:00Z", "Europe/Dublin", "2024-07-01T01:00 +01:00 IST");
    at("2024-01-01T00:00:00Z", "Europe/Dublin", "2024-01-01T00:00 +00:00 GMT");
    // Local mean time is rounded to minutes; offsets have at most 14 hours.
    at("1800-01-01T00:00:00Z", "America/New_York", "1799-12-31T19:04 -04:56 LMT");
    at("1800-01-01T00:00:00Z", "Asia/Manila", "1800-01-01T08:04 +08:04 LMT");
    // Far from everything.
    at("-9999-01-01T00:00:00Z", "Europe/Paris", "9999-01-01T00:09 +00:09 LMT");
    // Links, names without a slash and in other case.
    at("2024-01-01T12:00:00Z", "US/Eastern", "2024-01-01T07:00 -05:00 EST");
    at("2024-01-01T12:00:00Z", "UTC", "2024-01-01T12:00 +00:00 UTC");
    at("2024-01-01T12:00:00Z", " europe/PARIS ", "2024-01-01T13:00 +01:00 CET");
    at("2024-01-01T12:00:00Z", "Etc/GMT+5", "2024-01-01T07:00 -05:00 -05:00");
}

#[test]
fn places_and_values_without_timezone_or_date() {
    at("2024-07-01T12:00:00", "Europe/Berlin", "2024-07-01T12:00 +02:00 CEST");
    // Shown twice: the first one. Skipped: the offset before.
    at("2024-10-27T02:30:00", "Europe/Berlin", "2024-10-27T02:30 +02:00 CEST");
    at("2024-10-27T03:00:00", "Europe/Berlin", "2024-10-27T03:00 +01:00 CET");
    at("2024-03-31T02:30:00", "Europe/Berlin", "2024-03-31T02:30 +01:00 CET");
    at("2024-03-31T03:00:00", "Europe/Berlin", "2024-03-31T03:00 +02:00 CEST");
    // Dates: the start of the day. Times: standard time.
    let date = |value: &str| format!("format-date(xs:date('{value}'), '[Y]-[M]-[D] [ZN]', (), (), 'America/New_York')");
    assert_eval(&date("2024-07-02Z"), "2024-7-1 EDT");
    assert_eval(&date("2024-07-02"), "2024-7-2 EDT");
    let time = "format-time(xs:time('00:30:00Z'), '[H01]:[m01] [ZN]', (), (), 'America/New_York')";
    assert_eval(time, "19:30 EST");
    assert_eval("format-time(xs:time('23:30:00Z'), '[H01] [ZN]', (), (), 'Asia/Kolkata')", "05 IST");
    assert_eval("format-time(xs:time('12:00:00'), '[H01] [ZN]', (), (), 'Asia/Kolkata')", "12 IST");
    // The components are checked as without a place.
    assert_error("format-date(current-date(), '[H]', (), (), 'Europe/Paris')", "FOFD1350");
}

#[test]
fn places_that_are_countries() {
    at("2018-01-01T12:00:00-10:00", "us", "2018-01-01T12:00 -10:00 HST");
    at("2018-01-01T12:00:00-05:00", "US", "2018-01-01T12:00 -05:00 EST");
    at("2018-07-01T12:00:00-05:00", "us", "2018-07-01T12:00 -05:00 CDT");
    at("2018-01-01T12:00:00Z", "us", "2018-01-01T12:00 +00:00 GMT");
    at("2018-01-01T12:00:00+05:30", "us", "2018-01-01T12:00 +05:30 IST");
    at("2018-01-01T12:00:00+13:00", "us", "2018-01-01T12:00 +13:00 +13:00");
    at("2018-07-01T12:00:00+02:00", "de", "2018-07-01T12:00 +02:00 CEST");
    at("2018-01-01T12:00:00+02:00", "de", "2018-01-01T12:00 +02:00 +02:00");
    at("2018-01-01T12:00:00", "de", "2018-01-01T12:00  ");
    assert_eval("format-time(xs:time('12:00:00-08:00'), '[ZN]', (), (), 'us')", "PST");
}

#[test]
fn unknown_places_are_ignored() {
    for place in ["Europe/Atlantis", "xx", "", "Europe/Paris/x", "é"] {
        at("2018-01-01T12:00:00+02:00", place, "2018-01-01T12:00 +02:00 +02:00");
    }
}

#[test]
fn presentation_of_time_zone_names() {
    let zone = |marker: &str| {
        format!("format-dateTime(xs:dateTime('2024-01-01T12:00:00Z'), '{marker}|', (), (), 'Europe/Paris')")
    };
    assert_eval(&zone("[ZN]"), "CET|");
    assert_eval(&zone("[Zn]"), "cet|");
    assert_eval(&zone("[ZNn]"), "Cet|");
    // Names have no GMT prefix.
    assert_eval(&zone("[zN]"), "CET|");
    assert_eval(&zone("[z]"), "GMT+01:00|");
    assert_eval(&zone("[ZZ]"), "A|");
    // Padded, never shortened.
    assert_eval(&zone("[ZN,5]"), "CET  |");
    assert_eval(&zone("[ZN,2-2]"), "CET|");
    assert_eval(&zone("[Z,8-9]"), "+01:00  |");
    assert_eval(&zone("[Z,*-3]"), "+01:00|");
}

#[test]
fn northern_polish_and_portuguese_words() {
    for (language, cardinal, ordinal, digits) in [
        ("da", "tusind nihundrede og fireogfirs", "fireogfirsindstyvende", "84."),
        ("nl", "duizendnegenhonderdvierentachtig", "vierentachtigste", "84e"),
        ("no", "tusen ni hundre og åttifire", "åttifjerde", "84."),
        ("nb", "tusen ni hundre og åttifire", "åttifjerde", "84."),
        ("nn", "eitt tusen og ni hundre og åttifire", "åttifjerde", "84."),
        ("pl", "tysiąc dziewięćset osiemdziesiąt cztery", "osiemdziesiąty czwarty", "84."),
        ("pt", "mil novecentos e oitenta e quatro", "octogésimo quarto", "84º"),
        ("sv", "ettusen niohundraåttiofyra", "åttiofjärde", "84:e"),
    ] {
        integer("1984", "w", language, cardinal);
        integer("84", "w;o", language, ordinal);
        integer("84", "1;o", language, digits);
    }
    // Forms that depend on the number.
    for (n, words) in [
        ("1000", "tysiąc"),
        ("2000", "dwa tysiące"),
        ("5000", "pięć tysięcy"),
        ("12000", "dwanaście tysięcy"),
        ("22000", "dwadzieścia dwa tysiące"),
        ("21000000", "dwadzieścia jeden milionów"),
    ] {
        integer(n, "w", "pl", words);
    }
    for (n, digits) in [("1", "1:a"), ("2", "2:a"), ("3", "3:e"), ("11", "11:e"), ("12", "12:e"), ("122", "122:a")] {
        integer(n, "1;o", "sv", digits);
    }
    integer("1000000", "w", "pt", "um milhão");
    integer("1200", "w", "pt", "mil e duzentos");
    integer("1201", "w", "pt", "mil duzentos e um");
    // Genders and cases.
    integer("2", "w;c(-a)", "pt", "duas");
    integer("2", "w;o(-a)", "pt", "segunda");
    integer("2", "1;o(-a)", "pt", "2ª");
    integer("1", "w;o", "sv", "första");
    integer("1", "w;o(-e)", "sv", "förste");
    integer("26", "w;o(%spellout-ordinal-masculine-genitive)", "pl", "dwudziestego szóstego");
    integer("2", "w;c(%spellout-cardinal-feminine)", "pl", "dwie");
    // What the generator corrects in the data of the CLDR.
    integer("50", "w;o", "pl", "pięćdziesiąty");
    integer("69", "w;o(-a)", "pl", "sześćdziesiąta dziewiąta");
    integer("99", "w;o(%spellout-ordinal-masculine-personal-plural)", "pl", "dziewięćdziesiąci dziewiąci");
    integer("22000", "w;o", "pl", "dwudziestodwutysięczny");
    integer("21", "w;o", "da", "enogtyvende");
    integer("20", "w;o", "no", "tjuende");
    integer("20", "w;o", "nn", "tjuende");

    // Portuguese differs between Brazil and other countries.
    for (language, word, billion) in [
        ("pt", "dezesseis", "um bilhão"),
        ("pt-BR", "dezesseis", "um bilhão"),
        ("pt-x-pt", "dezesseis", "um bilhão"),
        ("pt-PT", "dezasseis", "um mil milhões"),
        ("PT-Latn-AO", "dezasseis", "um mil milhões"),
    ] {
        integer("16", "w", language, word);
        integer("1000000000", "w", language, billion);
    }
}

#[test]
fn northern_polish_and_portuguese_names() {
    let d = "2026-03-04";
    let date = |picture: &str, language: &str, expected: &str| {
        assert_eval(&format!("format-date(xs:date('{d}'), '{picture}', '{language}', (), ())"), expected);
    };
    for (language, expected) in [
        ("da", "onsdag 4. marts 2026 e.Kr."),
        ("nl", "woensdag 4e maart 2026 n.Chr."),
        ("no", "onsdag 4. mars 2026 e.Kr."),
        ("nb-NO", "onsdag 4. mars 2026 e.Kr."),
        ("nn", "onsdag 4. mars 2026 e.Kr."),
        ("pl", "środa 4. marca 2026 n.e."),
        ("pt", "quarta-feira 4º março 2026 d.c."),
        ("pt-PT", "quarta-feira 4º março 2026 d.c."),
        ("sv", "onsdag 4:e mars 2026 e.kr."),
    ] {
        assert_eval(
            &format!("lower-case(format-date(xs:date('{d}'), '[Fn] [D1o] [Mn] [Y] [En]', '{language}', (), ()))"),
            &expected.to_lowercase(),
        );
    }
    date("[FNn,*-3] [MNn,*-3]", "nl", "Wo Mrt");
    date("[FNn,*-3] [MNn,*-3]", "pl", "Śro Mar");
    // Nynorsk has names of its own, and the rest from Bokmål.
    assert_eval("format-date(xs:date('2026-03-07'), '[Fn]', 'nn', (), ())", "laurdag");
    assert_eval("format-date(xs:date('2026-03-07'), '[Fn]', 'no', (), ())", "lørdag");
}

/// §9.8.4.8: the name of a calendar is an EQName, with a prefix that is declared.
#[test]
fn names_of_calendars() {
    let format = |calendar: &str| format!("format-date(xs:date('2023-03-05'), '[D]', 'en', {calendar}, ())");
    for calendar in ["'AD'", "' AD '", "'Q{}AD'", "()"] {
        assert_eval(&format(calendar), "5");
    }
    // One in a namespace is not known here, which the result says.
    assert_eval(&format("'fn:AH'"), "[Calendar: AD]5");
    assert_eval(&format("'Q{urn:x}AH'"), "[Calendar: AD]5");
    for calendar in ["''", "' '", "'nope:AH'", "'fn:'", "':AH'", "'Q{urn:x'", "'Q{}'", "'XX'", "'1'"] {
        assert_error(&format(calendar), "FOFD1340");
    }
    assert_eval("count(format-date((), '[D]', 'en', 'nope:AH', ()))", "0");
}

/// XPath 3.1 §3.3.1.1: the left side of `/` is evaluated first, and has nodes only.
#[test]
fn steps_after_values_that_are_not_nodes() {
    for path in
        ["1/a", "(1 to 3)/a", "map{}/a", "[1]/a", "abs#1/a", "('a'[. = 'a'])/@b", "(1, 2)[1]/..", "tokenize('a b')/a/b"]
    {
        assert_error(path, "XPTY0019");
    }
    for path in ["(1 to 0)/a", "('a'[. = 'b'])/a", "()/a"] {
        assert_eval(&format!("count({path})"), "0");
    }
    // The context item is another thing.
    assert_error("1 ! a", "XPTY0020");
    assert_error("(1, 2)[a]", "XPTY0020");
    assert_error("map{} is map{}", "XPTY0004");
}
