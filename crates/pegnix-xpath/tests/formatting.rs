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
    // Time zone names need a time zone database: unsupported, never wrong.
    let error = common::eval("format-dateTime(current-dateTime(), '[H]', (), (), 'America/New_York')").unwrap_err();
    assert_eq!(error.code().local_name(), "PGNX0002");
}
