//! FLWOR expressions (XQuery 3.1 §3.12).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{fails, gives, gives_for, refused};

#[test]
fn for_and_let() {
    gives("for $x in 1 to 3 return $x * 2", "2 4 6");
    gives("for $x in (1, 2), $y in (10, 20) return $x + $y", "11 21 12 22");
    gives("for $x at $i in ('a', 'b') let $z := $x || $i where $i > 1 return $z", "b2");
    gives("let $x := 1, $y := $x + 1 return ($x, $y)", "1 2");
    gives("let $x := 1 for $y in 1 to $x + 1 let $x := $x + $y return $x", "2 3");
    gives("for $x allowing empty in () return count($x)", "0");
    gives("for $x allowing empty at $p in () return $p", "0");
    gives("for $x allowing empty at $p in ('a', 'b') return $p", "1 2");
    gives("count(for $x in () return 1)", "0");
    gives("for $x as xs:integer in (1, 2) return $x", "1 2");
    gives("let $x as xs:string* := ('a', 'b') return count($x)", "2");
    fails("for $x as xs:string in (1, 2)[. > 0] return $x", "XPTY0004");
    refused("for $x in 1 to 2, $y at $y in 1 return $y", "XQST0089");
    refused("for $x in $x return 1", "XPST0008");
    refused("for $x in 1 to 3", "XPST0003");
    refused("let $x = 1 return $x", "XPST0003");
}

#[test]
fn ordering() {
    gives("for $x in (3, 1, 2) order by $x return $x", "1 2 3");
    gives("for $x in (3, 1, 2) order by $x descending return $x", "3 2 1");
    gives("for $x in ('b', 'a', 'B') stable order by lower-case($x), $x descending return $x", "a b B");
    gives("for $x in (2, (), 1) order by $x return $x", "1 2");
    gives("for $p in ([1, 'x'], [(), 'y'], [0, 'z']) order by $p(1) empty greatest return $p(2)", "z x y");
    gives("for $p in ([1, 'x'], [(), 'y'], [0, 'z']) order by $p(1) empty least return $p(2)", "y z x");
    gives("declare default order empty greatest; for $p in ([1, 'x'], [(), 'y']) order by $p(1) return $p(2)", "x y");
    gives("for $x in (1, xs:double('NaN'), 0) order by $x return $x", "NaN 0 1");
    gives("for $x in (1, xs:double('NaN'), 0) order by $x descending return $x", "1 0 NaN");
    gives(
        "for $x in ('b', 'A', 'a') order by $x collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive' return $x",
        "A a b",
    );
    gives("for $x in (<a>10</a>, <a>9</a>) order by $x return string($x)", "10 9");
    gives("for $x in (<a>10</a>, <a>9</a>) order by number($x) return string($x)", "9 10");
    fails("for $x in (1, 'a') order by $x return $x", "XPTY0004");
    fails("for $x in (1, 2) order by ($x, $x) return $x", "XPTY0004");
    refused("for $x in 1 to 2 order by $x collation 'urn:none' return $x", "XQST0076");
}

#[test]
fn grouping() {
    gives(
        "for $x in 1 to 5 group by $k := $x mod 2 return <g k='{$k}'>{$x}</g>",
        "<g k=\"1\">1 3 5</g><g k=\"0\">2 4</g>",
    );
    gives("for $x in 1 to 4 let $k := $x mod 2 group by $k order by $k return sum($x)", "6 4");
    gives("for $x in (1, 2) let $y := $x * 10 group by $z := 'a' return ($x, $y)", "1 2 10 20");
    gives("for $p in ([1, 'a'], [(), 'b'], [1, 'c']) group by $k := $p(1) return string-join($p ! .(2))", "ac b");
    gives(
        "for $x in ('a', 'A') group by $k := $x collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive' return count($x)",
        "2",
    );
    gives("for $x in (1, 1e0, 1.0) group by $x return count($x)", "1");
    gives("for $x in 1 to 4 group by $a := $x mod 2, $b := $x > 2 return count($x)", "1 1 1 1");
    gives("for $x in (xs:double('NaN'), xs:float('NaN')) group by $k := $x return count($x)", "2");
    gives("for $x in (1, 2) group by $k as xs:integer := $x mod 2 return $k", "1 0");
    fails("for $x in (1, 2) group by $k as xs:string := $x mod 2 return $k", "XPTY0004");
    fails("for $x in (1, 2) group by $k := ($x, $x) return 1", "XPTY0004");
    refused("for $x in (1, 2) group by $y return 1", "XQST0094");
    refused("let $o := 1 return (for $x in (1, 2) group by $o return 1)", "XQST0094");
}

#[test]
fn windows() {
    gives(
        "for tumbling window $w in 1 to 5 start at $s when true() end at $e when $e - $s eq 1 return <w>{$w}</w>",
        "<w>1 2</w><w>3 4</w><w>5</w>",
    );
    gives(
        "for tumbling window $w in 1 to 5 start at $s when true() only end at $e when $e - $s eq 1 return <w>{$w}</w>",
        "<w>1 2</w><w>3 4</w>",
    );
    gives(
        "for tumbling window $w in (2, 4, 5, 6, 7) start $f when $f mod 2 = 0 return <w>{$w}</w>",
        "<w>2</w><w>4 5</w><w>6 7</w>",
    );
    gives(
        "for sliding window $w in 1 to 4 start at $s when true() end at $e when $e - $s eq 1 return <w>{$w}</w>",
        "<w>1 2</w><w>2 3</w><w>3 4</w><w>4</w>",
    );
    gives(
        "for sliding window $w in 1 to 4 start at $s when true() only end at $e when $e - $s eq 1 return sum($w)",
        "3 5 7",
    );
    gives(
        "for tumbling window $w in ('a', 'b', 'c') start $s at $p previous $v next $n when true() return string-join(($s, $p, $v, $n), '-')",
        "a-1-b b-2-a-c c-3-b",
    );
    gives(
        "for tumbling window $w in 1 to 4 start when true() end $e previous $p next $n when $n = 3 return concat($e, $p, $n)",
        "213 43",
    );
    refused("for sliding window $w in 1 to 4 start when true() return $w", "XPST0003");
    refused("for tumbling window $w in 1 to 4 start $w when true() return $w", "XQST0103");
    fails("for tumbling window $w as xs:string in 1 to 4 start when true() return $w", "XPTY0004");
}

#[test]
fn count_and_order_of_clauses() {
    gives("for $x in ('c', 'a', 'b') order by $x count $n return $n || $x", "1a 2b 3c");
    gives("for $x in 1 to 10 where $x mod 2 = 0 count $n where $n <= 2 return $x", "2 4");
    gives("for $x in 1 to 3 count $x return $x", "1 2 3");
    gives("for $x in (2, 1) return for $y in ($x, 0) order by $y return $y", "0 2 0 1");
}

#[test]
fn joins() {
    gives_for(
        "<r><p id='1'>x</p><p id='2'>y</p><q ref='2'/><q ref='1'/><q ref='9'/></r>",
        "for $q in //q, $p in //p[@id = $q/@ref] return string($p)",
        "y x",
    );
    gives_for(
        "<r><p id='1'>x</p><p id='2'>y</p></r>",
        "for $p in /r/p order by xs:integer($p/@id) descending return $p",
        "<p id=\"2\">y</p><p id=\"1\">x</p>",
    );
}

#[test]
fn quantified_and_ranges_do_not_collect() {
    gives("(for $x in 1 to 1000000000 return $x)[3]", "3");
    gives("some $x in 1 to 1000000000 satisfies $x = 5", "true");
    gives("exists(for $x in 1 to 1000000000 where $x > 4 return $x)", "true");
}
