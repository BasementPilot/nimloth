//! Limits of steps, depth and size. The tests run on threads with a stack of
//! 2 MiB, so that they also find recursion without a limit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;
use pegnix_functions::EvaluationLimits;
use pegnix_xdm::{CancellationToken, ErrorCategory};
use pegnix_xquery::{Execution, Query};

#[track_caller]
fn is_limited(query: &str) {
    match run(query) {
        Ok(found) => panic!("{} instead of a limit", found.len()),
        Err(e) => assert_eq!(e.category(), ErrorCategory::Limit, "{e}"),
    }
}

#[test]
fn deep_input() {
    let nested = |open: &str, middle: &str, close: &str, n: usize| open.repeat(n) + middle + &close.repeat(n);
    for (open, middle, close) in [
        ("<a>", "", "</a>"),
        ("<a>{", "1", "}</a>"),
        ("element a { ", "", " }"),
        ("for $x in 1 return ", "1", ""),
        ("for $x in (", "1", ") order by $x return $x"),
        ("try { ", "1", " } catch * { 1 }"),
        ("switch (1) case 1 return ", "1", " default return 1"),
        ("typeswitch (1) case $x as xs:string return 1 default return ", "1", ""),
        ("``[`{", "1", "}`]``"),
        ("ordered { ", "1", " }"),
        ("(# local:x #) { ", "1", " }"),
        ("validate lax { ", "<a/>", " }"),
        ("function() { ", "1", " }"),
        ("(: ", "", " :)"),
    ] {
        let query = nested(open, middle, close, 100_000);
        if let Err(e) = Query::parse(&query) {
            assert!(e.category() == ErrorCategory::Limit || e.is("XPST0003"), "{open}: {e}");
        }
        assert!(Query::parse(&nested(open, middle, close, 8)).is_ok() || open == "(: ", "{open}");
    }
}

#[test]
fn endless_recursion() {
    is_limited("declare function local:f($x) { 1 + local:f($x) }; local:f(1)");
    is_limited("declare function local:f() { <a>{local:f()}</a> }; local:f()");
    is_limited("declare function local:f($x) { for $y in $x order by local:f($y) return $y }; local:f(1)");
    is_limited("declare function local:f($x) { try { local:f($x) } catch * { 1 } }; local:f(1)");
    is_limited("declare variable $f := function($g) { $g($g) }; $f($f)");
}

#[test]
fn deep_results() {
    // Trees grow without recursion.
    let query = "declare function local:f($n, $e) { if ($n = 0) then $e else local:f($n - 1, <a>{$e}</a>) }; \
                 count(local:f(60, <b/>)//*)";
    assert_eq!(run(query).unwrap(), "60");
    let query = "count(fold-left(1 to 1500, <b/>, function($e, $i) { <a>{$e}</a> })/descendant-or-self::*)";
    assert_eq!(run(query).unwrap(), "1501");
}

#[test]
fn steps() {
    for query in [
        "count(for $x in 1 to 1000000000 return $x + 1)",
        "count(for $x in 1 to 100000, $y in 1 to 100000 where $x = $y return 1)",
        "for $x in 1 to 1000000000 order by -$x return $x",
        "for $x in 1 to 1000000000 group by $k := $x mod 2 return $k",
        "count(for tumbling window $w in 1 to 1000000000 start when true() return $w)",
        "count(for sliding window $w in 1 to 1000000 start when true() end when false() return $w)",
        "<a>{1 to 1000000000}</a>",
        "string-join((1 to 1000000000) ! <a/>)",
        "let $s := string-join((1 to 100000) ! 'abc') return count((1 to 100000) ! <a b='{$s}'/>)",
        "let $e := <a>{(1 to 100000) ! <b/>}</a> return count((1 to 100000) ! <c>{$e}</c>)",
        "let $s := string-join((1 to 100000) ! 'abc') return count((1 to 100000) ! ``[`{$s}`]``)",
    ] {
        let compiled = Query::parse(query).unwrap();
        let limits = EvaluationLimits { max_steps: 2_000_000, ..EvaluationLimits::default() };
        let started = std::time::Instant::now();
        let error = Execution::new(&compiled).limits(limits).run().expect_err(query);
        assert_eq!(error.category(), ErrorCategory::Limit, "{query}: {error}");
        assert!(started.elapsed().as_secs() < 30, "{query} took {:?}", started.elapsed());
    }
    // Compiling has a limit of its own.
    let long = vec!["1"; 50_000].join(",");
    let error = Query::builder().max_steps(1_000).compile(&long).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
}

#[test]
fn counting_and_cancelling() {
    let query = Query::parse("count(for $x in 1 to 100 return <a>{$x}</a>)").unwrap();
    let outcome = Execution::new(&query).run().unwrap();
    let steps = outcome.steps();
    assert!(steps > 100);
    let with = |max_steps| Execution::new(&query).limits(EvaluationLimits { max_steps, ..Default::default() }).run();
    assert!(with(steps).is_ok());
    assert_eq!(with(steps - 1).unwrap_err().category(), ErrorCategory::Limit);
    let token = CancellationToken::new();
    token.cancel();
    let error = Execution::new(&query).cancellation(token.clone()).run().unwrap_err();
    assert_eq!(error.code().local_name(), "PGNX0008");
    let error = Query::builder().cancellation(token).compile("1, 2, 3").unwrap_err();
    assert_eq!(error.code().local_name(), "PGNX0008");
}

#[test]
fn limits_are_not_caught() {
    let query = Query::parse("try { count(for $x in 1 to 1000000000 return $x + 1) } catch * { 'caught' }").unwrap();
    let limits = EvaluationLimits { max_steps: 10_000, ..EvaluationLimits::default() };
    assert_eq!(Execution::new(&query).limits(limits).run().unwrap_err().category(), ErrorCategory::Limit);
}
