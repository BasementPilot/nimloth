//! Milestone 4: dates, times, durations, binary types and big numbers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval_typed};
use nimloth_xpath::{DynamicContext, StaticContext, compile};

#[test]
fn date_time_casting_and_canonical_forms() {
    assert_eval("xs:dateTime('2002-10-09T11:00:00.500Z')", "2002-10-09T11:00:00.5Z");
    assert_eval("xs:dateTime('2002-12-31T24:00:00')", "2003-01-01T00:00:00");
    assert_eval("xs:date('-0044-03-15')", "-0044-03-15");
    assert_eval("xs:time('13:20:00-05:00')", "13:20:00-05:00");
    assert_eval("xs:date(xs:dateTime('2002-10-09T23:59:59+14:00'))", "2002-10-09+14:00");
    assert_eval("xs:time(xs:dateTime('2002-10-09T23:59:59.25'))", "23:59:59.25");
    assert_eval("xs:dateTime(xs:date('2002-10-09Z'))", "2002-10-09T00:00:00Z");
    assert_eval("xs:gYear(xs:date('2002-10-09'))", "2002");
    assert_eval("xs:gMonthDay(xs:dateTime('2002-02-28T10:00:00Z'))", "--02-28Z");
    assert_eval("xs:gDay('---31')", "---31");
    assert_eq!(eval_typed("xs:dateTimeStamp('2002-10-09T11:00:00Z')").unwrap(), "dateTimeStamp:2002-10-09T11:00:00Z");
    assert_error("xs:dateTimeStamp('2002-10-09T11:00:00')", "FORG0001");
    assert_error("xs:date('2001-02-29')", "FORG0001");
    assert_error("xs:time(xs:date('2001-02-28'))", "XPTY0004");
    assert_error("xs:date(xs:time('10:00:00'))", "XPTY0004");
    assert_error("xs:date(1)", "XPTY0004");
    assert_error("xs:date('25252734927766554-12-31')", "FODT0001");
}

#[test]
fn date_time_comparison() {
    assert_eval("xs:dateTime('2002-04-02T12:00:00-01:00') eq xs:dateTime('2002-04-02T17:00:00+04:00')", "true");
    assert_eval("xs:dateTime('2002-04-02T12:00:00') lt xs:dateTime('2002-04-02T13:00:00')", "true");
    assert_eval("xs:time('08:00:00+09:00') gt xs:time('17:00:00-06:00')", "false");
    assert_eval("xs:date('2004-12-25-12:00') eq xs:date('2004-12-26+12:00')", "true");
    assert_eval("xs:gYear('2005-12:00') eq xs:gYear('2005+12:00')", "false");
    assert_eval("xs:gDay('---12-05:00') eq xs:gDay('---13+10:00')", "false");
    assert_eval("xs:gMonth('--12') = xs:gMonth('--12')", "true");
    assert_error("xs:gYear('2005') lt xs:gYear('2006')", "XPTY0004");
    assert_error("xs:date('2004-12-25') eq xs:dateTime('2004-12-25T00:00:00')", "XPTY0004");
    assert_eval("xs:dateTimeStamp('2004-12-25T00:00:00Z') eq xs:dateTime('2004-12-25T00:00:00Z')", "true");
    assert_eval("max((xs:date('2001-01-01'), xs:date('2003-01-01')))", "2003-01-01");
    assert_eval(
        "distinct-values((xs:dateTime('2002-04-02T12:00:00-01:00'), xs:dateTime('2002-04-02T17:00:00+04:00')))",
        "2002-04-02T12:00:00-01:00",
    );
}

#[test]
fn implicit_timezone_is_used_for_values_without_timezone() {
    let expr =
        compile("xs:dateTime('2002-04-02T12:00:00') eq xs:dateTime('2002-04-02T12:00:00Z')", &StaticContext::default())
            .unwrap();
    let mut ctx = DynamicContext::new();
    assert_eq!(expr.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "true");
    ctx.set_implicit_timezone(-300).unwrap();
    assert_eq!(expr.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "false");
    let tz = compile("implicit-timezone()", &StaticContext::default()).unwrap();
    assert_eq!(tz.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "-PT5H");
    let diff =
        compile("xs:dateTime('2000-10-30T06:12:00') - xs:dateTime('1999-11-28T09:00:00Z')", &StaticContext::default())
            .unwrap();
    assert_eq!(diff.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "P337DT2H12M");
    assert!(ctx.set_implicit_timezone(15 * 60).is_err());
}

#[test]
fn current_date_time_is_stable_within_an_evaluation() {
    assert_eval("current-dateTime() eq current-dateTime()", "true");
    assert_eval("current-dateTime() instance of xs:dateTimeStamp", "true");
    assert_eval("current-date() instance of xs:date", "true");
    assert_eval("exists(timezone-from-dateTime(current-dateTime()))", "true");
    let fixed =
        nimloth_xdm::atomic::DateTime::parse("2026-12-15T10:30:00Z", nimloth_xdm::AtomicType::DateTime).unwrap();
    let mut ctx = DynamicContext::new();
    ctx.set_current_date_time(Some(fixed));
    let expr = compile("string(current-date()) || ' ' || string(current-time())", &StaticContext::default()).unwrap();
    assert_eq!(expr.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "2026-12-15Z 10:30:00Z");
}

#[test]
fn durations() {
    assert_eval("xs:duration('P1Y2M3DT10H30M')", "P1Y2M3DT10H30M");
    assert_eval("xs:yearMonthDuration('P14M')", "P1Y2M");
    assert_eval("xs:dayTimeDuration('PT36H')", "P1DT12H");
    assert_eval("xs:yearMonthDuration(xs:duration('P1Y2M3D'))", "P1Y2M");
    assert_eval("xs:dayTimeDuration(xs:duration('P1Y2M3D'))", "P3D");
    assert_eval("xs:dayTimeDuration(xs:yearMonthDuration('P1Y'))", "PT0S");
    assert_eval("xs:duration('P1Y') eq xs:yearMonthDuration('P12M')", "true");
    assert_eval("xs:duration('PT24H') eq xs:duration('P1D')", "true");
    assert_eval("xs:yearMonthDuration('P1Y') lt xs:yearMonthDuration('P13M')", "true");
    assert_error("xs:duration('P1Y') lt xs:duration('P2Y')", "XPTY0004");
    assert_error("xs:yearMonthDuration('P1Y') lt xs:dayTimeDuration('P1D')", "XPTY0004");
    assert_eval("xs:yearMonthDuration('P1Y') eq xs:dayTimeDuration('P365D')", "false");
    assert_error("xs:duration('P1D1Y')", "FORG0001");
    assert_error("xs:yearMonthDuration('P768614336404564651Y')", "FODT0002");
    assert_eval("xs:untypedAtomic('P1Y') < xs:yearMonthDuration('P2Y')", "true");
    assert_eval("xs:untypedAtomic('2001-01-01') = xs:date('2001-01-01')", "true");
    assert_error("xs:untypedAtomic('x') = xs:date('2001-01-01')", "FORG0001");
}

#[test]
fn duration_arithmetic() {
    assert_eval("xs:yearMonthDuration('P2Y11M') + xs:yearMonthDuration('P3Y3M')", "P6Y2M");
    assert_eval("xs:dayTimeDuration('P2DT12H5M') - xs:dayTimeDuration('P1DT10H30M')", "P1DT1H35M");
    assert_eval("xs:yearMonthDuration('P2Y11M') * 2.3", "P6Y9M");
    assert_eval("xs:yearMonthDuration('P2Y11M') div 1.5", "P1Y11M");
    assert_eval("xs:yearMonthDuration('P3Y4M') div xs:yearMonthDuration('-P1Y4M')", "-2.5");
    assert_eval("xs:dayTimeDuration('PT2H10M') * 2.1", "PT4H33M");
    assert_eval("xs:dayTimeDuration('P1DT2H30M10.5S') div 1.5", "PT17H40M7S");
    assert_eval("xs:dayTimeDuration('P2DT53M11S') div xs:dayTimeDuration('P1DT10H')", "1.437834967320261438");
    assert_eval("2 * xs:dayTimeDuration('PT1H')", "PT2H");
    assert_eval("-xs:dayTimeDuration('PT1H')", "-PT1H");
    assert_eval("sum((xs:dayTimeDuration('PT1H'), xs:dayTimeDuration('PT30M')))", "PT1H30M");
    assert_eval("avg((xs:yearMonthDuration('P1Y'), xs:yearMonthDuration('P2Y')))", "P1Y6M");
    assert_error("xs:yearMonthDuration('P1Y') + xs:dayTimeDuration('P1D')", "XPTY0004");
    assert_error("xs:duration('P1Y') + xs:duration('P1Y')", "XPTY0004");
    assert_error("xs:dayTimeDuration('PT1H') div 0", "FODT0002");
    assert_error("xs:dayTimeDuration('PT1H') * (0e0 div 0e0)", "FOCA0005");
    assert_error("xs:dayTimeDuration('PT1H') div xs:dayTimeDuration('PT0S')", "FOAR0001");
    assert_error("2 div xs:dayTimeDuration('PT1H')", "XPTY0004");
    assert_error("sum((xs:dayTimeDuration('PT1H'), 1))", "FORG0006");
    assert_error("avg((xs:yearMonthDuration('P768614336404564650Y'), xs:yearMonthDuration('P1Y')))", "FODT0002");
}

#[test]
fn date_time_arithmetic() {
    // The implicit timezone defaults to UTC (the F&O example assumes -05:00).
    assert_eval("xs:dateTime('2000-10-30T06:12:00') - xs:dateTime('1999-11-28T09:00:00Z')", "P336DT21H12M");
    assert_eval("xs:date('2000-10-30') - xs:date('1999-11-28')", "P337D");
    assert_eval("xs:time('11:12:00Z') - xs:time('04:00:00-05:00')", "PT2H12M");
    assert_eval("xs:dateTime('2000-10-30T11:12:00') + xs:yearMonthDuration('P1Y2M')", "2001-12-30T11:12:00");
    assert_eval("xs:date('2000-01-31') + xs:yearMonthDuration('P1M')", "2000-02-29");
    assert_eval("xs:date('2004-10-30Z') + xs:dayTimeDuration('P2DT2H30M0S')", "2004-11-01Z");
    assert_eval("xs:dateTime('2000-10-30T11:12:00') - xs:dayTimeDuration('P3DT1H15M')", "2000-10-27T09:57:00");
    assert_eval("xs:time('11:12:00') + xs:dayTimeDuration('P3DT1H15M')", "12:27:00");
    assert_eval("xs:time('23:30:00+10:00') + xs:dayTimeDuration('PT1H')", "00:30:00+10:00");
    assert_eval("xs:dayTimeDuration('PT1H') + xs:dateTime('2000-01-01T00:00:00Z')", "2000-01-01T01:00:00Z");
    assert_error("xs:time('11:12:00') + xs:yearMonthDuration('P1M')", "XPTY0004");
    assert_error("xs:date('2000-01-01') - xs:dateTime('2000-01-01T00:00:00')", "XPTY0004");
    assert_error("xs:dayTimeDuration('PT1H') - xs:dateTime('2000-01-01T00:00:00Z')", "XPTY0004");
}

#[test]
fn component_and_adjust_functions() {
    assert_eval("year-from-dateTime(xs:dateTime('1999-05-31T13:20:00-05:00'))", "1999");
    assert_eval("seconds-from-time(xs:time('13:20:10.5'))", "10.5");
    assert_eval("timezone-from-date(xs:date('1999-05-31-05:00'))", "-PT5H");
    assert_eval("timezone-from-time(xs:time('13:20:00'))", "");
    assert_eval("days-from-duration(xs:dayTimeDuration('-P3DT10H'))", "-3");
    assert_eval("hours-from-duration(xs:dayTimeDuration('P3DT10H'))", "10");
    assert_eval("years-from-duration(xs:yearMonthDuration('-P20Y15M'))", "-21");
    assert_eval("seconds-from-duration(xs:dayTimeDuration('P3DT10H12.5S'))", "12.5");
    assert_eval(
        "adjust-dateTime-to-timezone(xs:dateTime('2002-03-07T10:00:00-07:00'), xs:dayTimeDuration('PT10H'))",
        "2002-03-08T03:00:00+10:00",
    );
    assert_eval("adjust-dateTime-to-timezone(xs:dateTime('2002-03-07T10:00:00-07:00'), ())", "2002-03-07T10:00:00");
    assert_eval("adjust-dateTime-to-timezone(xs:dateTime('2002-03-07T10:00:00'))", "2002-03-07T10:00:00Z");
    assert_eval(
        "adjust-date-to-timezone(xs:date('2002-03-07-07:00'), xs:dayTimeDuration('-PT10H'))",
        "2002-03-06-10:00",
    );
    assert_eval("adjust-time-to-timezone(xs:time('10:00:00-07:00'), xs:dayTimeDuration('PT10H'))", "03:00:00+10:00");
    assert_error("adjust-time-to-timezone(xs:time('10:00:00'), xs:dayTimeDuration('PT15H'))", "FODT0003");
    assert_error("adjust-time-to-timezone(xs:time('10:00:00'), xs:dayTimeDuration('PT1H0M30S'))", "FODT0003");
    assert_eval("dateTime(xs:date('1999-12-31'), xs:time('12:00:00'))", "1999-12-31T12:00:00");
    assert_eval("dateTime(xs:date('1999-12-31Z'), xs:time('24:00:00'))", "1999-12-31T00:00:00Z");
    assert_error("dateTime(xs:date('1999-12-31+01:00'), xs:time('12:00:00Z'))", "FORG0008");
    assert_eval("parse-ietf-date('Wed, 06 Jun 1994 07:29:35 GMT')", "1994-06-06T07:29:35Z");
    assert_eval("parse-ietf-date('Jun 6 07:29:35 -0500 1994')", "1994-06-06T07:29:35-05:00");
    assert_error("parse-ietf-date('Wed, 31 Feb 1994 07:29:35 GMT')", "FORG0010");
}

#[test]
fn binary_types() {
    assert_eval("xs:hexBinary('0fa1')", "0FA1");
    assert_eval("xs:base64Binary(xs:hexBinary('0FA1'))", "D6E=");
    assert_eval("xs:hexBinary(xs:base64Binary('D6E='))", "0FA1");
    assert_eval("xs:hexBinary('0FA1') eq xs:hexBinary('0fa1')", "true");
    assert_eval("xs:hexBinary('00') lt xs:hexBinary('0000')", "true");
    assert_error("xs:hexBinary('0FA')", "FORG0001");
    assert_error("xs:base64Binary('AQI')", "FORG0001");
    assert_error("xs:hexBinary('00') eq xs:base64Binary('AA==')", "XPTY0004");
    assert_error("boolean(xs:hexBinary('00'))", "FORG0006");
}

#[test]
fn list_types() {
    assert_eval("count(xs:NMTOKENS(' a  b c '))", "3");
    assert_eq!(eval_typed("'a b' cast as xs:NMTOKENS").unwrap(), "NMTOKEN:a NMTOKEN:b");
    assert_error("xs:NMTOKENS('')", "FORG0001");
    assert_error("xs:IDREFS('a 1b')", "FORG0001");
    assert_error("1 instance of xs:NMTOKENS", "XPST0051");
    assert_eval("'a b' castable as xs:ENTITIES", "true");
}

#[test]
fn big_integers_and_decimals_in_casts() {
    assert_error("xs:long('9223372036854775808')", "FORG0001");
    assert_error("xs:long(99999999999999999999999999999999999999999)", "FORG0001");
    assert_eval("xs:integer(1e30)", "1000000000000000019884624838656");
    assert_eval(
        "xs:decimal('123456789012345678901234567890.123456789') * 10",
        "1234567890123456789012345678901.23456789",
    );
    assert_eval("xs:float(99999999999999999999999999999999999999999999)", "INF");
    assert_eval("count(remove((1, 2), 100000000000000000000000000000000000000000))", "2");
    assert_eval("(1000000000000000000000000000000000000000 to 1)", "");
    assert_error("1 to 1000000000000000000000000000000000000000", "XPDY0130");
}

#[test]
fn a_fixed_time_gets_the_implicit_timezone() {
    let time = nimloth_xdm::atomic::DateTime::parse("2026-12-15T10:30:00", nimloth_xdm::AtomicType::DateTime).unwrap();
    let text = "string(current-dateTime()), current-dateTime() instance of xs:dateTimeStamp";
    let expr = compile(text, &StaticContext::default()).unwrap();
    for first in [true, false] {
        let mut ctx = DynamicContext::new();
        if first {
            ctx.set_implicit_timezone(120).unwrap();
        }
        ctx.set_current_date_time(Some(time.clone()));
        if !first {
            ctx.set_implicit_timezone(120).unwrap();
        }
        let found: Vec<String> = expr.evaluate(&ctx).unwrap().iter().map(|i| i.string_value().unwrap()).collect();
        assert_eq!(found, ["2026-12-15T10:30:00+02:00", "true"]);
    }
}
