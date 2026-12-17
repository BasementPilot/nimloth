//! Indexes and shared memory for large inputs: the results are those of the plain evaluation, and
//! the work does not grow with the square of the input.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;
use pegnix_xpath::EvaluationLimits;
use pegnix_xquery::{Execution, Query};

/// There are no indexes with this collation, which compares the values below like the
/// codepoint collation.
const PLAIN: &str =
    "declare default collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive';";

const DATA: &str = "
    declare variable $d := document { <r>{
      for $i in 1 to 40 return (<a i='{$i mod 17}' j='{$i}'><c>{$i mod 5}</c><c>{$i mod 7}</c>{
        if ($i mod 3 = 0) then <a i='{$i mod 11}' j='n{$i}'/> else ()}</a>, <b i='{$i * 2}'/>)
    }</r> };
    declare variable $mixed := (1 to 20) ! (if (. mod 2) then string(.) else <x>{.}</x>);
    declare variable $numbers := (3, 5, 5, 90, 7 to 30);
    declare variable $untyped := $d//@i;
    declare function local:all($nodes) { string-join($nodes ! (string(@j), name(), '/'), ' ') };
";

/// The results of a query with and without indexes.
fn same(query: &str) -> String {
    let fast = run(&format!("{DATA} {query}")).unwrap_or_else(|e| e.code().local_name().to_owned());
    let plain = run(&format!("{PLAIN} {DATA} {query}")).unwrap_or_else(|e| e.code().local_name().to_owned());
    assert_eq!(fast, plain, "{query}");
    fast
}

#[test]
fn comparisons_with_long_sequences() {
    for long in ["$mixed", "$numbers", "$untyped", "$numbers ! string(.)", "$numbers ! xs:double(.)", "($numbers, 'a')"]
    {
        for short in [
            ".",
            "string(.)",
            "xs:untypedAtomic(.)",
            "xs:double(.)",
            "xs:decimal(. div 2)",
            "(. + 100, .)",
            "()",
            "-.",
            "xs:float('NaN')",
            "xs:untypedAtomic('x')",
            "xs:anyURI(string(.))",
            "xs:date('2000-01-01')",
            "true()",
            "(., 'b')",
            "xs:untypedAtomic('5.0')",
            "xs:double('-0')",
        ] {
            same(&format!("(0 to 40) ! ({short} = {long})"));
            same(&format!("(0 to 40) ! ({long} = {short})"));
            same(&format!("for $i in 0 to 40 return some $x in {long} satisfies $x = ($i ! {short})"));
        }
    }
    assert_eq!(same("count((0 to 40)[. = $numbers])"), "26");
    assert_eq!(same("count((0 to 40)[. = $untyped])"), "29");
    // Without values, the other operand does not matter.
    assert_eq!(same("let $e := () return some $x in $e satisfies $x = error()"), "false");
    assert_eq!(same("let $e := (1, 2) return some $x in $e satisfies (3 < $x)"), "false");
    assert_eq!(same("let $e := (1, 5) return some $x in $e satisfies (3 < $x)"), "true");
}

#[test]
fn steps_with_keys() {
    let values = [
        "$i",
        "string($i)",
        "xs:untypedAtomic($i)",
        "($i, $i + 1) ! string(.)",
        "()",
        "$d//b[$i]/@i",
        "$i + 1",
        "-$i",
        "($i, '3')",
        "(0e0 * -$i, 2.0, 2)",
        "xs:double('NaN')",
    ];
    for base in ["$d/r/a", "$d//a", "$d/r/a/a", "$d/descendant-or-self::*"] {
        for key in ["@i", "c", ".", "c/text()", "@none", "./@i"] {
            for value in values {
                same(&format!("for $i in 0 to 4 return local:all({base}[{key} = {value}])"));
                same(&format!("for $i in 0 to 4 return local:all({base}[{value} = {key}][2])"));
                same(&format!("for $i in 0 to 4 return exists({base}[{key} = {value}][@j > 'n'])"));
                same(&format!("for $i in 0 to 4 return count({base}[{key} = {value}]/c)"));
                same(&format!("for $i in 0 to 4 for $n in {base} where $n/{key} = {value} return string($n/@j)"));
            }
            for value in &values[1..] {
                same(&format!("for $i in 0 to 4 return local:all({base}[{key} eq {value}])"));
                same(&format!("for $i in 0 to 4 for $n in {base} where {value} eq $n/{key} return string($n/@j)"));
            }
        }
    }
    assert_eq!(same("for $a in $d/r/a, $b in $d/r/b where $a/@i = $b/@i and $a/@j = '6' return $b/@i/string()"), "6");
    assert_eq!(same("count(for $a in $d/r/a, $b in $d/r/b where $a/@i = $b/@i return $b)"), "19");
    // The condition is about the focus of the whole expression, not about the node.
    assert_eq!(same("$d/r/b[1]/(for $a in ../a where $a/@i = @i return string($a/@j))"), "2 19 36");
}

/// Conditions that an index only prepares, because they stay where they are.
#[test]
fn hints_for_indexes() {
    for input in
        ["$d/r/a", "$d//a", "$as", "$d/r/a[c]", "$d/r/a[c = '2']", "$d/r/a[position() > 2]", "($d/r/a)", "$mixed"]
    {
        for condition in [
            "$n/@i = $k",
            "$k = $n/@i and $n/c = '1'",
            "$n/c = '1' and $n/@i = $k",
            "$n/c = $k and $n/@i = $k",
            "$n/@i eq string($k)",
            "$n/@i = $k + 1",
            "$n/@i = $k or $n/c = '1'",
            "$n/@j castable as xs:integer and xs:integer($n/@j) > 4 and $n/@i = $k",
            "$n/@none = $k",
            "$n/@i = $l",
            "$n/@i = $n/c",
            "$n/@i = xs:date($k)",
        ] {
            let query = |clauses: &str, result: &str| {
                same(&format!(
                    "let $as := $d//a return string-join(for $k in (0 to 4) ! string(.) ! xs:untypedAtomic(.)
                     {clauses} return {result}, ' ')"
                ))
            };
            let name = "string($n/@j)";
            query(&format!("for $n in {input} let $l := $k where {condition}"), name);
            query(&format!("let $l := $k for $n in {input} where {condition}"), name);
            query(&format!("let $l := $k for $n in {input} where {condition} order by $n/@j descending"), name);
            query(&format!("let $l := $k for $n in {input}, $o in (1, 2) where $o = 2 and {condition}"), name);
            query(&format!("let $l := $k for $n at $p in {input} where {condition}"), "$p ! string(.)");
            query(&format!("let $l := $k for $n allowing empty in {input} where {condition}"), name);
            query(&format!("let $l := $k for $n in {input} count $p where {condition}"), "$p ! string(.)");
            query(&format!("let $l := $k for $n in {input} where {condition} count $p"), "$p ! string(.)");
            query(
                &format!("let $l := $k for $n in {input} where {condition} group by $g := $n/c[1]"),
                "string(count($n))",
            );
            query(&format!("let $l := $k where some $n in {input} satisfies ({condition})"), "string($k)");
            query(&format!("let $l := $k where every $n in {input} satisfies ({condition})"), "string($k)");
        }
    }
    for nodes in ["$as", "$d/r/a", "reverse($as)", "($as, $as)", "($as, 1)", "$mixed"] {
        for predicate in [
            "[@i = $k]",
            "[@i = $k][2]",
            "[2][@i = $k]",
            "[@i = $k and c]",
            "[c and @i = $k][last()]",
            "[position() > 3 and @i = $k]",
            "[@i = $k and last()]",
            "[@i eq string($k)]",
            "[@i = ($k, 3)]",
            "[. = $k]",
            "[$k = c]/..",
        ] {
            same(&format!(
                "let $as := $d//a, $s := {nodes} return
                 for $k in 0 to 4 return (local:all($s{predicate}), count($s{predicate}), exists($s{predicate}))"
            ));
        }
    }
    // Several indexes at once, and an error that stays one.
    assert_eq!(
        same(
            "count(for $a in $d/r/a, $b in $d/r/b, $c in $d//a where $a/@i = $b/@i and $b/@i = $c/@i order by $c/@j return 1)"
        ),
        same(
            "count(for $a in $d/r/a, $b in $d/r/b, $c in $d//a where string($a/@i) = $b/@i and string($b/@i) = string($c/@i) return 1)"
        ),
    );
    assert_eq!(same("for $k in 1 to 5 for $n in $d//a where $n/@i = xs:date('x') order by $k return 1"), "FORG0001");
}

#[test]
fn positions_and_parts() {
    for size in [0, 1, 2, 3, 40] {
        let items = format!("(1 to {size}) ! string(.)");
        for (start, length) in [(0, 2), (1, 1), (1, 40), (2, 39), (2, 2), (20, 30), (39, 9), (-3, 5), (41, 1)] {
            let expected = format!(
                "string-join(for $x at $p in {items} where $p >= {start} and $p < {start} + {length} return $x, ' ')"
            );
            let found = format!("string-join(subsequence({items}, {start}, {length}), ' ')");
            assert_eq!(run(&found).unwrap(), run(&expected).unwrap(), "{size} {start} {length}");
            let twice = format!("string-join(tail(subsequence(tail({items}), {start}, {length})), ' ')");
            let expected = format!(
                "string-join(for $x at $p in {items} where $p >= max(({start}, 1)) + 2 and $p < {start} + {length} + 1 return $x, ' ')"
            );
            assert_eq!(run(&twice).unwrap(), run(&expected).unwrap(), "{size} {start} {length}");
        }
    }
    for (query, expected) in [
        ("let $s := (1 to 9) ! string(.) return string-join($s[position() > 3][position() < 3])", "45"),
        (
            "let $s := (1 to 9) ! string(.) return ($s[position() ge 9], $s[position() = 2], $s[20], $s[0], $s[1.5])",
            "9 2",
        ),
        ("let $s := (1 to 9) ! string(.), $i := 4 return ($s[$i], tail($s)[$i], tail($s)[last()])", "4 5 9"),
        ("subsequence((1 to 5) ! string(.), xs:double('NaN'))", ""),
        ("subsequence((1 to 5) ! string(.), xs:double('-INF'))", "1 2 3 4 5"),
        ("subsequence((1 to 5) ! string(.), xs:double('-INF'), xs:double('INF'))", ""),
        ("subsequence((1 to 5) ! string(.), 1.5, 2.5)", "2 3 4"),
        ("substring('12345', 1.5, 2.6), substring('12345', 0, 3), substring('12345', -42, 1 div 0e0)", "234 12 12345"),
        ("substring('1\u{e4}345', 2, 2), substring('\u{e4}bc', 5), substring('abc', 5)", "\u{e4}3  "),
        (
            "let $d := <r><a/><b/><a/><a/></r>, $i := 2 return ($d/a[$i] is $d/*[3], $d/a[$i + 5], count($d/a[$i][1]))",
            "true 1",
        ),
        (
            "let $d := <r><a/><b/><a/><a/></r> return ($d/*/count(preceding-sibling::a), reverse($d/*) ! count(preceding-sibling::*), $d/*/count(preceding-sibling::b))",
            "0 1 1 2 3 2 1 0 0 0 1 1",
        ),
        ("index-of(('a', 'b', xs:anyURI('a'), xs:untypedAtomic('a'), 1), 'a')", "1 3 4"),
    ] {
        assert_eq!(run(query).unwrap(), expected, "{query}");
    }
}

#[test]
fn arrays_share_members() {
    for size in [3, 128, 129, 400] {
        let query = format!(
            "let $a := array {{ 1 to {size} }}, $b := fold-left(1 to {size}, [], array:append#2),
                 $c := array:put($a, {size}, 'x'), $d := array:subarray(array:tail($a), 2)
             return (deep-equal($a, $b), $a({size}) = {size}, $c({size}), array:size($d), $d(1), array:append($d, 0)({size} - 1),
                     array:size(array:remove($a, 2)), array:reverse($a)(1), array:size(array:join(($a, $c))),
                     array:head(array:tail($b)), array:flatten(array:subarray($a, {size} - 1)))"
        );
        let expected = format!("true true x {} 3 0 {} {size} {} 2 {} {size}", size - 2, size - 1, size * 2, size - 1);
        assert_eq!(run(&query).unwrap(), expected);
    }
    for (query, code) in [
        ("array:put([1], 2, 1)", "FOAY0001"),
        ("array:tail([])", "FOAY0001"),
        ("array:subarray([1], 1, 2)", "FOAY0001"),
        ("array:get(array { 1 to 200 }, 201)", "FOAY0001"),
    ] {
        assert!(run(query).unwrap_err().is(code), "{query}");
    }
}

/// Steps for a query about `$n` items.
fn steps(query: &str, n: u64, max_steps: u64) -> Result<String, pegnix_xdm::Error> {
    let query = Query::parse(&format!("declare variable $n := {n}; {query}")).unwrap();
    Execution::new(&query).limits(EvaluationLimits { max_steps, ..Default::default() }).run()?.serialize()
}

#[test]
fn work_grows_with_the_input() {
    // With every pair, these would be at least 16,000,000 steps.
    for query in [
        "let $v := (1 to $n) ! string(.) return count((1 to $n) ! string(.)[. = $v])",
        "let $v := (1 to $n) ! string(.) return count((1 to $n)[some $x in $v satisfies $x = string(current-date()[1])])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a ! (let $i := @i return $d/a[@i eq $i]))",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i order by $b/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i and $a/@i > 5 group by $k := $b/@i return $k)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a for $b in $d/a let $c := $b/@i where $a/@i = $b/@i return $c)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r>, $s := $d/a return count(for $a in $s, $b in $s where $b/@i = $a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r>, $s := $d/a return count(for $a in $s return $s[@i = $a/@i])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a return $d/a[not(c) and @i = $a/@i])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a where some $b in $d/a satisfies ($b/@i = $a/@i and not($b/c)) return $a)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a ! (let $i := @i return $d/a[@i = $i + 1]))",
        "let $d := <r>{(1 to $n) ! <a/>}</r> return sum($d/a ! count(preceding-sibling::a))",
        "declare function local:f($s, $c) { if (empty($s)) then $c else local:f(tail($s), $c + 1) }; local:f((1 to $n) ! string(.), 0)",
        "array:size(fold-left(1 to $n, [], array:append#2))",
    ] {
        if let Err(e) = steps(query, 4_000, 2_000_000) {
            panic!("{query}: {e}");
        }
    }
    // Pairs that have to be visited still count.
    let pairs = "count(for $a in 1 to $n, $b in 1 to $n where $a + $b = 0 return 1)";
    assert!(steps(pairs, 4_000, 2_000_000).unwrap_err().is("XPDY0130"));
}
