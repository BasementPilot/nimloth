//! Picture formatting: fn:format-integer, fn:format-number and the
//! date/time formatting functions (F&O 3.1 §4.6, §4.7, §9.8).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

use pegnix_functions::DecimalFormat;
use pegnix_xdm::QName;
use pegnix_xpath::{DynamicContext, StaticContext, compile};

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
    assert_eval("format-integer(123, 'w')", "one hundred twenty-three");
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
    assert_eval("format-date(xs:date('2002-12-31'), '[Y]', 'de', (), ())", "[Language: en]2002");
    assert_eval("format-date(xs:date('2002-12-31'), '[Y]', (), 'OS', ())", "[Calendar: AD]2002");
    assert_eval("format-date((), '[Y]')", "");
    assert_error("format-date(xs:date('2002-12-31'), '[H]')", "FOFD1350");
    assert_error("format-date(xs:date('2002-12-31'), '[Q]')", "FOFD1340");
    assert_error("format-date(xs:date('2002-12-31'), '[Y', (), (), ())", "FOFD1340");
    assert_error("format-date(xs:date('2002-12-31'), '[Y]', (), 'NOSUCH', ())", "FOFD1340");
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
    at("-9999-01-01T00:00:00Z", "Europe/Paris", "-9999-01-01T00:09 +00:09 LMT");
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
