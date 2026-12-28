//! Checks that a step limit bounds time: expensive operations in endless
//! loops must reach the limit quickly, whatever the operation is.

use std::time::{Duration, Instant};

use nimloth::{AtomicValue, Document, EvaluationLimits, Item, Sequence, WorkBudget, XPath};

/// Steps per expression, and how long they may take at most. A step is
/// well below a microsecond on average; some operations are dearer.
const STEPS: u64 = 1_000_000;
const ALLOWED: Duration = Duration::from_secs(4);

/// Expressions that are repeated. `$s` and `$t` are equal strings of a
/// megabyte, `$n` are 100,000 integers, `$strings` 1,000 strings with a
/// long common prefix, `$big` has 300,000 digits and `$small` 100,000 after
/// the point, as `$seconds` and `$time` have, `$digits` is `$big` as a string,
/// `$m` and `$a` are a map and an array of 100,000 entries, `$dag` is an array
/// that stands for 2^40 values, and the context item is a document with 100,000
/// elements.
const OPERATIONS: &[&str] = &[
    "1",
    "string-length($s)",
    "string-length()",
    "number()",
    "normalize-space()",
    "string()",
    "string(.) = $s",
    "data(.)",
    ". = 'x'",
    ". eq 'x'",
    "$n[1] + 1",
    "string-length(.)",
    "upper-case($s)",
    "lower-case($s)",
    "normalize-space($s)",
    "normalize-unicode($s, 'NFKD')",
    "translate($s, $t, $s)",
    "substring($s, 5, 2)",
    "substring-before($s, 'zz')",
    "contains($s, $t)",
    "contains($s, 'zz', 'http://www.w3.org/2013/collation/UCA?strength=primary')",
    "compare($s, $t)",
    "compare($s, $t, 'http://www.w3.org/2013/collation/UCA')",
    "compare($s, $t, 'http://www.w3.org/2013/collation/UCA?lang=ja;reorder=Grek')",
    "collation-key($s)",
    "codepoint-equal($s, $t)",
    "index-of($n ! 'x', $s, 'http://www.w3.org/2013/collation/UCA')",
    "distinct-values($strings, 'http://www.w3.org/2013/collation/UCA')",
    "sort(($s, $n ! 'x'), 'http://www.w3.org/2013/collation/UCA')",
    "max(($s, $n ! 'x'), 'http://www.w3.org/2013/collation/UCA')",
    "contains-token($s, $hex, 'http://www.w3.org/2013/collation/UCA')",
    "deep-equal(., ., 'http://www.w3.org/2013/collation/UCA')",
    "sort(($s, $n ! 'x'), 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
    "string-to-codepoints($s)[1]",
    "codepoints-to-string($n ! 65)",
    "encode-for-uri($s)",
    "escape-html-uri($s)",
    "contains-token($s, 'q')",
    "matches($s, 'z')",
    "matches($s, '(a|b)*z')",
    "matches(substring($s, 1, 30), '(a*)*\\1z')",
    "matches('a', '((a{50}){50}){50}')",
    "matches('a', concat('((a{50}){50}){5', $i mod 10, '}'))",
    "matches('a', concat('[\\p{L}-[a-z]]{900}', $i), 'i')",
    "replace($s, 'a', 'b')",
    "tokenize($s, 'a')",
    "tokenize($s)",
    "analyze-string($s, 'a')",
    "$s = $t",
    "$s eq $t",
    "$s lt $t",
    "$s || 'x'",
    "concat($s, 'x')",
    "string-join($strings)",
    "$strings = 'x'",
    "$strings = $strings[last()]",
    "distinct-values($strings)",
    "distinct-values($n)",
    "index-of($strings, $strings[1000])",
    "sort($strings)",
    "sort($n)",
    "sort($n, (), function($x) { -$x })",
    "max($strings)",
    "max($n)",
    "sum($n)",
    "avg($n)",
    "count($n)",
    "$n = -1",
    "$n[last()]",
    "$n[-1]",
    "$n[. = -1]",
    "($n, $n)[1]",
    "reverse($n)",
    "remove($n, 1)",
    "insert-before($n, 1, 1)",
    "subsequence($n, 5, 1)",
    "tail($n)",
    "head($n)",
    "deep-equal($n, $n)",
    "deep-equal(., .)",
    "deep-equal($m, $m)",
    "deep-equal($a, $a)",
    "deep-equal($dag, $dag)",
    "$n instance of xs:integer*",
    "$m instance of map(xs:integer, xs:integer)",
    "$a instance of array(xs:integer)",
    "$dag instance of array(array(array(*)))",
    "($n treat as xs:integer*)[1]",
    "function($x as xs:double*) { 1 }($n)",
    "function($x as xs:string*) { 1 }($strings)",
    "data($a)[1]",
    "data($dag)",
    "array:flatten($dag)",
    "array:flatten($a)[1]",
    "map:find($dag, 1)",
    "map:find($m, 1)",
    "sum($dag)",
    "$dag = 5",
    "$big + 1",
    "$big * $big",
    "$big idiv 7",
    "$big idiv ($big idiv 7)",
    "$big div 7",
    "$big mod 7",
    "string($big)",
    "$big = $big",
    "$big lt $big",
    "-$big",
    "abs($big)",
    "round($big, -100)",
    "xs:double($big)",
    "xs:decimal($big)",
    "xs:integer(string($big))",
    "format-integer($big, '1,000')",
    "format-number($big, '#,##0.00')",
    "format-integer(12345, '1;o')",
    "$small div 3",
    "$small * $small",
    "$small = $big",
    "round(1 div 3, 10000)",
    "xs:decimal(1e-300) * xs:decimal(1e-300)",
    "1e308 cast as xs:decimal",
    "math:pow(3, 300)",
    "$m?*[1]",
    "$m($i)",
    "$a($i mod 1000 + 1)",
    "$a?*[1]",
    "$a?($n)",
    "$empties?*",
    "map:put($m, 'x', 1)",
    "map:put($m, $i mod 100000, 1)",
    "map:remove($m, $n)",
    "map:remove($m, 1)",
    "map:keys($m)[1]",
    "map:merge(($m, $m), map { 'duplicates': 'combine' })",
    "map:merge($m)",
    "map:for-each($m, function($k, $v) { () })",
    "map:size($m)",
    "array:append($a, 1)",
    "array:remove($a, $n)",
    "array:reverse($a)",
    "array:join(($a, $a))",
    "array:sort($a)",
    "array:subarray($a, 2)",
    "array { $n }",
    "[$n]",
    "array:for-each($a, function($x) { () })",
    "fold-left($n, 0, function($x, $y) { $x })",
    "for-each($n, function($x) { () })",
    "filter($n, function($x) { false() })",
    "for-each-pair($n, $n, function($x, $y) { () })",
    "apply(function($x) { 1 }, [$n])",
    "random-number-generator()?permute($n)[1]",
    "random-number-generator()?next()?number",
    "//e",
    "//e[zz]",
    "//e/namespace::*",
    "count(//e/namespace::xml)",
    "//zz",
    "//@zz",
    "count(//*)",
    "exists(//zz)",
    "(//e)[last()]",
    "(//e)[5]",
    "//e[last()]",
    "//e[@a = 'x']",
    "//e | //e",
    "//e except //e",
    "//e intersect //e",
    "(//e)[1]/following-sibling::zz",
    "(//e)[1]/following::zz",
    "r/e[99999]/preceding-sibling::zz",
    "r/e[99999]/preceding::zz",
    "r/*[99999]",
    "//e/..",
    "//e/ancestor::*",
    "path(r/e[99999])",
    "r/e[99999]/path()",
    "generate-id(r)",
    "innermost(//e)",
    "outermost(//e)",
    "has-children(r)",
    "id('x')",
    "idref('x')",
    "lang('en', r/e[1])",
    "in-scope-prefixes(r)",
    "serialize(.)",
    "serialize(., map { 'indent': true() })",
    "serialize(., map { 'method': 'html' })",
    "serialize($m, map { 'method': 'json' })",
    "serialize($n, map { 'method': 'adaptive' })",
    "serialize($strings, map { 'method': 'text' })",
    "parse-xml('<r/>')",
    "parse-xml($xml)",
    "parse-xml-fragment($xml)",
    "parse-json($json)",
    "parse-json($json, map { 'liberal': true() })",
    "json-to-xml($json)",
    "xml-to-json(json-to-xml($json))",
    "current-dateTime()",
    "format-date(current-date(), '[Y0001]-[M01]-[D01]')",
    "format-dateTime(current-dateTime(), '[H01] [ZN]', (), (), $s)",
    "format-dateTime(current-dateTime(), '[H01] [ZN]', (), (), 'America/New_York')",
    "xs:dateTime('2020-01-01T00:00:00') + xs:dayTimeDuration('P1D')",
    "xs:base64Binary($hex)",
    "xs:hexBinary($hex)",
    "xs:hexBinary($hex) = xs:hexBinary($hex)",
    "xs:anyURI($s)",
    "xs:NMTOKENS($list)",
    "$s castable as xs:integer",
    "$s castable as xs:date",
    "$s castable as xs:double",
    "resolve-uri(translate($s, ' ', ''), 'http://example.org/')",
    "1 to 100000",
    "(1 to 100000) = 100001",
    "(1 to 100000)!()",
    "some $x in $n satisfies $x lt 0",
    "every $x in //e satisfies $x/@a",
    "let $f := function($f, $k) { if ($k = 0) then 0 else $f($f, $k - 1) } return $f($f, 20)",
    "concat#2('a', 'b')",
    "function-lookup(xs:QName('fn:abs'), 1)(1)",
    // Long numbers.
    "$small + $big",
    "$small idiv $small",
    "$small mod 0.7",
    "$small lt $big",
    "$small = 1e0",
    "-$small",
    "string($small)",
    "xs:double($small)",
    "xs:float($big)",
    "xs:boolean($big)",
    "xs:decimal(string($small))",
    "$digits castable as xs:integer",
    "$digits castable as xs:long",
    "$digits castable as xs:dayTimeDuration",
    "number($digits)",
    "round($small, 99999)",
    "round-half-to-even($small, 99999)",
    "floor($small)",
    "format-number($small, '0.###')",
    "max(($big, $small))",
    "min(($small, 1e0, $big))",
    "sum(($big, $small))",
    "avg(($big, $small))",
    "distinct-values(($big, $small, 1e0))",
    "sort(($big, $small, 1e0))",
    "index-of(($big, $small), $big)",
    "deep-equal($big, $small)",
    "$n = $big",
    "$m($big)",
    "map { $big: 1 }($small)",
    "map { $small: 1, $big: 2 }",
    "$big to $big",
    "($big to $big + 5)[last()]",
    "$n[$small]",
    "$seconds + $seconds",
    "$seconds * 3",
    "$seconds * 0.7",
    "$seconds div $seconds",
    "$seconds lt $seconds",
    "string($seconds)",
    "xs:dayTimeDuration(string($seconds))",
    "$time + $seconds",
    "$time - $time",
    "$time lt $time",
    "$time = $time",
    "string($time)",
    "xs:dateTime(string($time))",
    "xs:time($time)",
    "seconds-from-dateTime($time)",
    "format-dateTime($time, '[s].[f]')",
    "adjust-dateTime-to-timezone($time, xs:dayTimeDuration('PT5H'))",
    "map { $time: 1 }($time)",
    // Regular expressions with loops that can be empty, and with many ways to match.
    "matches(substring($s, 1, 3000), '(a?b? ?)*z')",
    "matches($s, '((a|b)*)*z')",
    "matches(substring($s, 1, 3000), '(.*)(.*)(.*)z')",
    "matches(substring($s, 1, 3000), '(a|ab|b)*\\1z')",
    "replace(substring($s, 1, 3000), '((a|b)*? ?)', '$2')",
    "tokenize($s, '(a|b)*c?d')",
    "analyze-string(substring($s, 1, 3000), '((a)|(b))+')",
    "base-uri(r/e[99999]/f)",
    "//f/base-uri()",
];

/// Loops that grow their values instead of repeating an operation.
const GROWING: &[&str] = &[
    "fold-left(1 to 100, (1, 2), function($x, $y) { ($x, $x) })",
    "fold-left(1 to 100, (1, 2), function($x, $y) { insert-before($x, 1, $x) })",
    "fold-left(1 to 100, [1, 2], function($x, $y) { array:join(($x, $x)) })",
    "fold-left(1 to 100, 'ab', function($x, $y) { $x || $x })",
    "fold-left(1 to 100, 'ab', function($x, $y) { concat($x, $x) })",
    "fold-left(1 to 100, 3, function($x, $y) { $x * $x })",
    "fold-left(1 to 100, 3.7, function($x, $y) { $x * $x })",
    "fold-left(1 to 100, map { 1: 1 }, function($x, $y) {
        map:merge(($x, $x), map { 'duplicates': 'combine' }) })",
    "fold-left(1 to 4000000, (), function($x, $y) { ($x, $y) })",
    "fold-left(1 to 4000000, map {}, function($x, $y) { map:put($x, $y, $y) })",
    "fold-left(1 to 4000000, [], function($x, $y) { array:append($x, $y) })",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] }) return count(data($d))",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] }) return count(array:flatten($d))",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] }) return deep-equal($d, $d)",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] }) return map:find($d, 1)",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] })
        return serialize($d, map { 'method': 'json' })",
    "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] })
        return serialize($d, map { 'method': 'adaptive' })",
    "let $d := fold-left(1 to 60, [], function($x, $y) { [$x, $x] }) return count(data($d))",
    "let $d := fold-left(1 to 60, map {}, function($x, $y) { map { 1: $x, 2: $x } }) return map:find($d, 3)",
    "let $d := fold-left(1 to 60, map {}, function($x, $y) { map { 1: $x, 2: $x } }) return deep-equal($d, $d)",
];

fn variables() -> Result<Vec<(&'static str, Sequence)>, nimloth::Error> {
    let text = |s: String| Sequence::from(AtomicValue::string(s));
    let computed = |source: &str| XPath::compile(source)?.evaluate_without_context();
    let prefix = "p".repeat(1000);
    let strings = (0..1000).rev().map(|i| Item::Atomic(AtomicValue::string(format!("{prefix}{i:04}"))));
    Ok(vec![
        ("s", text("ab ".repeat(350_000))),
        ("t", text("ab ".repeat(350_000))),
        ("n", computed("1 to 100000")?),
        ("strings", strings.collect()),
        ("big", computed(&format!("xs:integer('{}')", "7".repeat(300_000)))?),
        ("small", computed(&format!("xs:decimal('0.{}')", "7".repeat(100_000)))?),
        ("digits", text("7".repeat(300_000))),
        ("seconds", computed(&format!("xs:dayTimeDuration('PT5.{}S')", "7".repeat(100_000)))?),
        ("time", computed(&format!("xs:dateTime('2024-02-29T23:59:59.{}')", "7".repeat(100_000)))?),
        ("m", computed("map:merge((1 to 100000) ! map:entry(., .))")?),
        ("a", computed("array { 1 to 100000 }")?),
        ("empties", computed("array:join((1 to 100000) ! [()])")?),
        ("dag", computed("fold-left(1 to 40, [1, 2], function($x, $y) { [$x, $x] })")?),
        ("xml", text(format!("<r>{}</r>", "<e a='1'>x</e>".repeat(50_000)))),
        ("json", text(format!("[{}1]", "{\"a\": 1, \"b\": [true]},".repeat(50_000)))),
        ("hex", text("0A".repeat(500_000))),
        ("list", text("ab ".repeat(300_000))),
    ])
}

/// Measures every operation; returns the number of problems.
pub fn run() -> usize {
    let (values, document) = match variables().and_then(|v| {
        let elements = "<e a='1'><f/></e>".repeat(100_000);
        Ok((v, Document::parse(&format!("<r>{elements}</r>"))?))
    }) {
        Ok(v) => v,
        Err(e) => {
            println!("cannot set up the step check: {e}");
            return 1;
        }
    };
    let looped = OPERATIONS.iter().map(|o| (*o, format!("count(for $i in 1 to 1000000000 return ({o}))")));
    let growing = GROWING.iter().map(|g| (*g, (*g).to_owned()));
    let verbose = std::env::args().any(|a| a == "-v");
    let mut problems = 0;
    for (name, source) in looped.chain(growing) {
        let mut builder = XPath::builder();
        for (variable, _) in &values {
            builder = match builder.variable(variable) {
                Ok(b) => b,
                Err(e) => {
                    println!("cannot declare ${variable}: {e}");
                    return problems + 1;
                }
            };
        }
        let expression = match builder.compile(&source) {
            Ok(e) => e,
            Err(e) => {
                println!("INVALID {name}: {e}");
                problems += 1;
                continue;
            }
        };
        let limits = EvaluationLimits::default().max_sequence_length(5_000_000).max_string_length(32 << 20);
        let mut evaluation = expression.context().document(&document).limits(limits);
        for (variable, value) in &values {
            evaluation = match evaluation.variable(variable, value.clone()) {
                Ok(e) => e,
                Err(e) => {
                    println!("cannot bind ${variable}: {e}");
                    return problems + 1;
                }
            };
        }
        let budget = WorkBudget::new(STEPS);
        let start = Instant::now();
        let outcome = evaluation.evaluate_within(&budget);
        let elapsed = start.elapsed();
        let outcome = outcome.map_or_else(|e| e.code().local_name().to_owned(), |_| "finished".to_owned());
        if elapsed > ALLOWED {
            problems += 1;
            println!("SLOW {elapsed:?} for {} steps ({outcome}): {name}", budget.spent());
        } else if verbose {
            println!("{elapsed:?} for {} steps ({outcome}): {name}", budget.spent());
        }
    }
    problems + crate::xslt::expensive(STEPS, ALLOWED) + crate::xquery::expensive(STEPS, ALLOWED)
}
