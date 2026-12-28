//! Limits of steps, depth and size. The tests run on threads with a stack of
//! 2 MiB, so that they also find recursion without a limit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;
use nimloth_functions::EvaluationLimits;
use nimloth_xdm::{CancellationToken, ErrorCategory};
use nimloth_xquery::{Execution, Query};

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
fn calls_at_the_end_of_functions() {
    // They take no stack, whatever the types of results.
    let sum = "if ($n = 0) then $s else let $t := $s + $n return local:f($n - 1, $t)";
    for ty in ["", "as xs:integer", "as item()*"] {
        let query = format!("declare function local:f($n, $s) {ty} {{ {sum} }}; local:f(100000, 0)");
        assert_eq!(run(&query).unwrap(), "5000050000", "{ty}");
    }
    let query = "declare function local:even($n) as xs:boolean { if ($n = 0) then true() else local:odd($n - 1) }; \
                 declare function local:odd($n) as xs:boolean { if ($n = 0) then false() else local:even($n - 1) }; \
                 local:even(100001)";
    assert_eq!(run(query).unwrap(), "false");
    // Every function still converts its result and its arguments.
    let query = "declare function local:a($x) as xs:double { local:b($x) }; \
                 declare function local:b($x) as xs:integer { local:c($x) }; \
                 declare function local:c($x as xs:string) { xs:untypedAtomic($x) }; \
                 local:a(<x>7</x>) ! (. instance of xs:double, .)";
    assert_eq!(run(query).unwrap(), "true 7");
    let fails = |query: &str, code: &str| {
        let e = run(query).unwrap_err();
        assert!(e.is(code), "{e}: {query}");
    };
    fails(
        "declare function local:a() as xs:integer { local:b() }; declare function local:b() { 'x' }; local:a()",
        "XPTY0004",
    );
    fails(
        "declare function local:a($x as xs:integer) { if ($x = 0) then 1 else local:a('x') }; local:a(1)",
        "XPTY0004",
    );
    fails("declare function local:a($x) { if (1, 2) then local:a(1) else 2 }; local:a(1)", "FORG0006");
    // Errors are caught outside of the last call.
    let query = "declare function local:a($x) { if ($x = 0) then error() else local:a($x - 1) }; \
                 try { local:a(1000) } catch * { 'caught' }";
    assert_eq!(run(query).unwrap(), "caught");
    // Those without end are found by the steps.
    let query = Query::parse("declare function local:f($x) { local:f($x + 1) }; local:f(1)").unwrap();
    let limits = EvaluationLimits::default().max_steps(100_000);
    assert_eq!(Execution::new(&query).limits(limits).run().unwrap_err().category(), ErrorCategory::Limit);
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
        let limits = EvaluationLimits::default().max_steps(2_000_000);
        let started = std::time::Instant::now();
        let error = Execution::new(&compiled).limits(limits).run().expect_err(query);
        assert_eq!(error.category(), ErrorCategory::Limit, "{query}: {error}");
        assert!(started.elapsed().as_secs() < 120, "{query} took {:?}", started.elapsed());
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
    let with = |max_steps| Execution::new(&query).limits(EvaluationLimits::default().max_steps(max_steps)).run();
    assert!(with(steps).is_ok());
    assert_eq!(with(steps - 1).unwrap_err().category(), ErrorCategory::Limit);
    let token = CancellationToken::new();
    token.cancel();
    let error = Execution::new(&query).cancellation(token.clone()).run().unwrap_err();
    assert_eq!(error.code().local_name(), "NMLT0008");
    let error = Query::builder().cancellation(token).compile("1, 2, 3").unwrap_err();
    assert_eq!(error.code().local_name(), "NMLT0008");
}

#[test]
fn limits_are_not_caught() {
    let query = Query::parse("try { count(for $x in 1 to 1000000000 return $x + 1) } catch * { 'caught' }").unwrap();
    let limits = EvaluationLimits::default().max_steps(10_000);
    assert_eq!(Execution::new(&query).limits(limits).run().unwrap_err().category(), ErrorCategory::Limit);
}

/// Writing a number takes the more steps the more digits it has, wherever it is written.
#[test]
fn long_numbers_as_text() {
    // About 4,000 steps for each number, and 160 for its text.
    let long = "let $n := xs:integer(string-join((1 to 5000) ! '7')), $m := map { $n: 1 } return ";
    for written in [
        "<a>{$n[. instance of item()]}</a>",
        "document { $n[. instance of item()] }",
        "element a { $n[. instance of item()] }",
        "text { $n }",
        "<a b='{$n}'/>",
        "serialize($n)",
        "serialize([$n])",
        "serialize([$n], map { 'method': 'json' })",
        "serialize([$n], map { 'method': 'adaptive' })",
        "serialize(map { $n: 1 }, map { 'method': 'json' })",
        "serialize($m, map { 'method': 'json' })",
        "serialize($m, map { 'method': 'adaptive' })",
        "(try { map:merge(($m, $m), map { 'duplicates': 'reject' }) } catch * { 1 })",
        "string($n)",
    ] {
        let query = Query::parse(&format!("{long}count((1 to 400) ! {written})")).unwrap();
        let run = |steps| Execution::new(&query).limits(EvaluationLimits::default().max_steps(steps)).run();
        assert!(run(300_000).unwrap_err().is("XPDY0130"), "{written}");
        assert!(run(5_000_000).is_ok(), "{written}");
    }
}
