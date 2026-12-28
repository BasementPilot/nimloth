//! Joins: a random query must have the same result with and without the indexes that replace the
//! comparison of every pair (ADR 0029). A condition behind an `if` has none. Errors may get lost,
//! as XPath 3.1 §2.3.4 allows; an index must not add any, except where the plain evaluation ends
//! before it gets to the item with the error.

use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use nimloth::xquery::{Execution, Query};
use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Error, ErrorCategory, EvaluationLimits, Node};

use crate::{CURRENT, Rng, start_watch};

/// Values of keys: many that are equal in one type and not in another.
const VALUES: &[&str] = &[
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "10",
    "11",
    "12",
    "13",
    "1",
    "2",
    "3",
    "4",
    "5",
    "01",
    "5.0",
    " 5 ",
    "+5",
    "5e0",
    "0.5",
    "-0",
    "0",
    "-1",
    "NaN",
    "INF",
    "-INF",
    "",
    "x",
    "X",
    "é",
    "2000-01-01",
    "2000-01-02",
    "true",
    "9007199254740993",
    "9007199254740992",
    "0.1",
    "1e400",
];

/// Keys of the items, where `V` is the variable or the context item.
const NODE_KEYS: &[&str] = &[
    "V/@i",
    "V/@i",
    "V/@n",
    "V/@n",
    "V/@n",
    "V/c",
    "V/c",
    "V",
    "V/@zz",
    "V/c/text()",
    "V/@i/string()",
    "V/@n/data()",
    "V/@n/xs:integer(.)",
    "V/c/number()",
    "string(V/@i)",
    "data(V/@i)",
    "number(V/@i)",
    "number(V/@n)",
    "xs:integer(V/@n)",
    "xs:integer(V/@i)",
    "xs:decimal(V/@n) div 3",
    "xs:double(V/@n)",
    "xs:float(V/@n)",
    "V/@n + 1",
    "V/@n * 2",
    "-V/@n",
    "concat('a', V/@n)",
    "concat(V/@i, '|', V/@n)",
    "'a' || V/@n",
    "V/@i || V/c[1]",
    "upper-case(V/@i)",
    "string-length(V/@i)",
    "xs:date(V/@d)",
    "V/@d",
    "year-from-date(xs:date(V/@d))",
    "V/@d/xs:date(.)",
    "(V/@i, V/@n)",
    "count(V/c)",
    "name(V)",
    "V/../@n",
    "V/../@i",
    "V/../../@n",
    "V/parent::a/@i",
    "V/ancestor::r/@n",
    "V/ancestor::*/@n",
    "V/ancestor::*[1]/@i",
    "V/ancestor::a[@i][1]/@i/string()",
    "V/ancestor-or-self::a[last()]/@n",
    "V/../a/@n",
    "string(V/../@i)",
    "V/../name()",
    "V/a/@n",
    "V/*",
    "V//@i",
    "(V/@n, 0)[1]",
    "xs:gYear(substring(V/@d, 1, 4))",
    "xs:anyURI(V/@i)",
    "V/@n mod 5",
    "xs:string(V/@n)",
    "min(V/c)",
    "normalize-space(V/@i)",
    "xs:dayTimeDuration('PT1H') * V/@n",
    "V/@i ! string()",
    "local:key(V)",
    "local:typed(V)",
    "(if (V/@n > 5) then V/@i else V/@n)",
    "xs:QName(concat('q', V/@n))",
    "count(V/@n[. = 5])",
    "V/c[1]",
    "V/c[last()]",
    "V/c[. != '3']",
    "V ! @i",
    "V/(@i, @n)",
    "(V/@n | V/@i)",
    "V/name()",
    "local:key(V) || 'b'",
    "V/@n + count(V/c)",
    "concat(V/@n, $d/r/@n)",
    "not(V/@i)",
    "V/c/../@n",
    "xs:integer(V/@n) * xs:integer(V/@n)",
];
const ATOM_KEYS: &[&str] =
    &["V", "V", "V", "string(V)", "number(V)", "xs:double(V)", "V + 1", "concat('a', V)", "xs:integer(V)", "data(V)"];

const MAP_KEYS: &[&str] = &[
    "V?i",
    "V?i",
    "V?n",
    "V?n",
    "V?u",
    "V?u",
    "V?c",
    "V?m?i",
    "V?none",
    "V?*",
    "V?('i')",
    "V?('i', 'n')",
    "(V?i, V?n)",
    "map:get(V, 'n')",
    "string(V?i)",
    "number(V?u)",
    "V?n + 1",
    "concat(V?i, '|', V?n)",
    "V?i ! string(.)",
    "data(V?c)",
    "count(V?c)",
    "V('i')",
    "V?u || V?n",
    "V?b",
];
const MAPS: &[&str] = &[
    "$rows",
    "$rows",
    "$table?rows?*",
    "$table?rows?*",
    "$table?list",
    "$array?*",
    "$table('rows')?*",
    "$table?nested?1?*",
    "$table?*[1]?*",
    "$rows[?n > 3]",
    "$table?rows?*[?i]",
    "($rows, $array?*)",
    "reverse($rows)",
    "$array?1",
    "$table?rows?*?m",
];

const NODES: &[&str] = &[
    "$d//a",
    "$d/r/a",
    "$d/r/b",
    "$d/r/(a|b)",
    "$d//*",
    "$as",
    "$as",
    "$bs",
    "$shuffled",
    "($as, $bs)",
    "$as | $bs",
    "$d/r/a[@i]",
    "$d/r/a[c]",
    "$d/r/a[@n > 3]",
    "$d//a[@i][c]",
    "/r/a",
    "/r/b",
    "//b",
    "$d/r/*[last()]",
    "$d/r/a/c",
    "$d//@n",
    "reverse($as)",
    "$d/r/a[position() > 4]",
    "$d/descendant::a[starts-with(@i, '1')]",
    "$as[c]",
    "$one",
    "$none",
    "($d//a)",
    "local:input($d)",
    "($as, $bs, $one)",
    "($d/r/b, $d/r/a)",
    "$d/r/a except $one",
    "$d//a intersect $as",
    "($as | $d/r/b/c)",
    "$d/r/a[last() - 2]",
    "if ($yes) then $as else $bs",
];
const ATOMS: &[&str] = &[
    "$numbers",
    "$strings",
    "$mixed",
    "1 to 40",
    "distinct-values($d//@i)",
    "$d//@n/data()",
    "($numbers, $strings)",
    "$untyped",
    "$doubles",
];
const OPERATORS: &[&str] =
    &["=", "=", "=", "=", "=", "=", "<", "<=", ">", ">=", "!=", "eq", "eq", "eq", "lt", "le", "gt", "ge", "ne"];

/// What is done with the pairs: `I` and `J` are inputs, `C` is the condition on `$x` and `$y`,
/// and `P` the same on `$x` and the context item.
const SHAPES: &[&str] = &[
    "for $x in I, $y in J where C return R",
    "for $x in I, $y in J where C return R",
    "for $x in I return for $y in J return if (C) then R else ()",
    "for $x in I for $y at $p in J where C return (R, $p)",
    "for $x at $q in I, $y at $p in J where C and $p > 2 return (R, $p, $q)",
    "for $x in I for $y allowing empty in J where C return local:id($y)",
    "for $x in I let $l := (for $y in J where C return local:id($y)) return <l>{$l}</l>",
    "for $x in I for $y in J where C order by string($y), string($x) return R",
    "for $x in I for $y in J where C group by $k := string($x) return <g k='{$k}'>{count($y)}</g>",
    "for $x in I, $y in J where C count $n return (R, $n)",
    "for $x in I, $y in J, $z in 1 to 2 where C return ($z, R)",
    "for $x in I, $y in J let $k := string($y) where C and $k != '3' return (R, $k)",
    "(for $x in I, $y in J where C return R)[1]",
    "subsequence(for $x in I, $y in J where C return R, 3, 4)",
    "count(for $x in I, $y in J where C return 1)",
    "exists(for $x in I, $y in J where C return 1)",
    "for $x in I return some $y in J satisfies C",
    "for $x in I return every $y in J satisfies C",
    "for $x in I return every $y in J satisfies not(C)",
    "for $x in I where some $y in J satisfies C return local:id($x)",
    "for $x in I where not(exists(for $y in J where C return 1)) return local:id($x)",
    "for $x in I return <l>{J[P] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P] ! local:id(.)}</l>",
    "for $x in I return <l>{(J[P])[1] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P][1] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P][last()] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P][position() < 3] ! local:id(.)}</l>",
    "for $x in I return <l>{(J)[P] ! local:id(.)}</l>",
    "for $x in I return <l>{(J)[P and position() < 9] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P and last() > 2] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P][2][@n] ! local:id(.)}</l>",
    "for $x in I return <l>{J[@n = '3'][P][1] ! local:id(.)}</l>",
    "for $x in I return <l>{J[@i][P][last()][@n] ! local:id(.)}</l>",
    "for $x in I return <l>{J[@n > 2 and P][position() < 3] ! local:id(.)}</l>",
    "for $x in I return <l>{J[?n = 3][P][1] ! local:id(.)}</l>",
    "for $x in I return (sum(J ! number(?n)), count(J[P]), max($x/../*/@n), count($x/ancestor::r[1]/*))",
    "for $x in I return <l>{J[@i][2][P] ! local:id(.)}</l>",
    "for $x in I return <l>{J[P] ! local:id(.), J[not(P)] ! local:id(.)}</l>",
    "for $x in I return <l>{J[last()][P] ! local:id(.)}</l>",
    "for $x in I return count(J[P])",
    "for $x in I return exists(J[P])",
    "for $x in I return empty(J[P])",
    "for $x in I return boolean(J[P]/self::*)",
    "for $x in I return J[P]/../name()",
    "I ! (let $x := . return J[P] ! local:id(.))",
    "I/(let $x := . return J[P]/local:id(.))",
    "for $x in I return J[P and true()] ! local:id(.)",
    "let $yy := J for $x in I return $yy[P] ! local:id(.)",
    "let $yy := J for $x in I, $y in $yy where C return R",
    "let $yy := J for $x in I return some $y in $yy satisfies C",
    "for $x in I, $y in J return if (C) then R else 0",
    "for $x in I for $y in J[P] return R",
    "for $x in I, $y in J where C or local:id($x) = local:id($y) return R",
    "for $x in I, $y in J where C where local:id($y) != '3' return R",
    "for tumbling window $w in J start at $s when $s mod 3 = 1 return for $x in $w, $y in I where C return R",
    "for $x in I return local:find(J, $x)",
];

/// Nodes beside others, and how they are counted and compared: `I` are the nodes, `S` is the axis,
/// `T` the test, `A` and `B` are keys of the context item. The second form has no index; nor have
/// conditions behind an `if`.
const BESIDE: &[(&str, &str)] = &[
    ("I ! (A = S::T/B)", "I ! (let $k := A return some $s in S::T satisfies H($k = $s/B))"),
    ("I ! (S::T/B = A)", "I ! (let $k := A return some $s in S::T satisfies H($s/B = $k))"),
    ("I[A = S::T/B] ! local:id(.)", "I[let $k := A return some $s in S::T satisfies H($s/B = $k)] ! local:id(.)"),
    (
        "I[not(A = S::T/B)] ! local:id(.)",
        "I[not(let $k := A return some $s in S::T satisfies H($s/B = $k))] ! local:id(.)",
    ),
    ("for $x in I return $x/A = $x/S::T/B", "for $x in I return (some $s in $x/S::T satisfies H($s/B = $x/A))"),
    (
        "I/(let $k := A return <l>{S::T[B = $k] ! local:id(.)}</l>)",
        "I/(let $k := A return <l>{S::T[H(B = $k)] ! local:id(.)}</l>)",
    ),
    (
        "I/(let $k := A return <l>{S::T[B = $k][2] ! local:id(.)}</l>)",
        "I/(let $k := A return <l>{S::T[H(B = $k)][2] ! local:id(.)}</l>)",
    ),
    (
        "I/(let $k := A return <l>{S::T[B = $k][last()] ! local:id(.)}</l>)",
        "I/(let $k := A return <l>{S::T[H(B = $k)][last()] ! local:id(.)}</l>)",
    ),
    (
        "I/(let $k := A return <l>{S::T[B = $k][position() < 3] ! local:id(.)}</l>)",
        "I/(let $k := A return <l>{S::T[H(B = $k)][position() < 3] ! local:id(.)}</l>)",
    ),
    ("I/(let $k := A return exists(S::T[B = $k]))", "I/(let $k := A return exists(S::T[H(B = $k)]))"),
    ("I/(let $k := A return count(S::T[B = $k]))", "I/(let $k := A return count(S::T[H(B = $k)]))"),
    (
        "I/(let $k := A return (S::T[B = $k])[1] ! local:id(.))",
        "I/(let $k := A return (S::T[H(B = $k)])[1] ! local:id(.))",
    ),
    ("I/(let $k := A return S::T[B = $k]/@j/string())", "I/(let $k := A return S::T[H(B = $k)]/@j/string())"),
    ("I/(let $k := A return S::T[B < $k] ! local:id(.))", "I/(let $k := A return S::T[H(B < $k)] ! local:id(.))"),
    ("I ! count(S::T)", "I ! sum(for $s in S::T return 1)"),
    ("I/<l>{S::T[B = '5'] ! local:id(.)}</l>", "I/<l>{S::T[H(B = '5')] ! local:id(.)}</l>"),
    ("I/<l>{S::T[B = ('2', '7')][1] ! local:id(.)}</l>", "I/<l>{S::T[H(B = ('2', '7'))][1] ! local:id(.)}</l>"),
    ("I/count(S::T[B > 3])", "I/count(S::T[H(B > 3)])"),
    ("I/count(S::*[@i = '1' or B = '2'][@n])", "I/count(S::*[H(@i = '1' or B = '2')][@n])"),
    (
        "I/(count(preceding-sibling::T), count(../preceding-sibling::*), count(preceding-sibling::b))",
        "I/(sum(for $s in preceding-sibling::T return 1), sum(for $s in ../preceding-sibling::* return 1), \
         sum(for $s in preceding-sibling::b return 1))",
    ),
    (
        "for $x in I return <l>{$d//*[T[B = $x/A]] ! local:id(.)}</l>",
        "for $x in I return <l>{$d//*[T[H(B = $x/A)]] ! local:id(.)}</l>",
    ),
    (
        "for $x in I return <l>{$d/r/*[exists(c[$x/A = B][1])][@n] ! local:id(.)}</l>",
        "for $x in I return <l>{$d/r/*[exists(c[H($x/A = B)][1])][@n] ! local:id(.)}</l>",
    ),
    (
        "for $x in I return <l>{$d//T[parent::*[B = $x/A]][1] ! local:id(.)}</l>",
        "for $x in I return <l>{$d//T[parent::*[H(B = $x/A)]][1] ! local:id(.)}</l>",
    ),
    (
        "for $x in I, $y in $d//T where $y/c[1][B = $x/A] return <p>{local:id($x), local:id($y)}</p>",
        "for $x in I, $y in $d//T where $y/c[1][H(B = $x/A)] return <p>{local:id($x), local:id($y)}</p>",
    ),
    (
        "for $v in ('1', '5', '2', '5', '1') return <l>{I[A = $d//T[B = $v]/@i] ! local:id(.)}</l>",
        "for $v in ('1', '5', '2', '5', '1') return <l>{I[A = $d//T[H(B = $v)]/@i] ! local:id(.)}</l>",
    ),
    (
        "for $v in (1, 5e0, true(), $as[4], 5) return I ! count($d//T[A = $v or B = $v]/@i)",
        "for $v in (1, 5e0, true(), $as[4], 5) return I ! count($d//T[H(A = $v or B = $v)]/@i)",
    ),
    ("I[A = parent::r/T/B] ! local:id(.)", "I[let $k := A return H($k = parent::r/T/B)] ! local:id(.)"),
    ("I[A = parent::a/T/B] ! local:id(.)", "I[let $k := A return H($k = parent::a/T/B)] ! local:id(.)"),
    (
        "let $s := $d//T/@n ! number(.) return I[(A ! number(string(.))) = $s] ! local:id(.)",
        "let $s := $d//T/@n ! number(.) return I[H((A ! number(string(.))) = $s)] ! local:id(.)",
    ),
    (
        "let $s := $d//T/@n ! (xs:decimal(.) div 2) return I[(@n ! (xs:integer(.) idiv 2)) = $s] ! local:id(.)",
        "let $s := $d//T/@n ! (xs:decimal(.) div 2) return I[H((@n ! (xs:integer(.) idiv 2)) = $s)] ! local:id(.)",
    ),
    (
        "let $s := I ! number(@i) return I ! <l>{index-of($s, number(@n)), index-of($s, xs:integer(@n))}</l>",
        "let $s := I ! number(@i) return I ! (let $a := number(@n), $b := xs:integer(@n) return <l>{\
         for $v at $p in $s where H($v eq $a) return $p, for $v at $p in $s where H($v eq $b) return $p}</l>)",
    ),
    ("let $s := I return $d/r/*[A = $s/B] ! local:id(.)", "let $s := I return $d/r/*[H(A = $s/B)] ! local:id(.)"),
    ("let $s := I return $d//T[$s/B = A][1] ! local:id(.)", "let $s := I return $d//T[H($s/B = A)][1] ! local:id(.)"),
    ("I ! count(./S::T)", "I ! sum(for $s in S::T return 1)"),
    ("I ! (count(S::T) + count(S::*))", "I ! (sum(for $s in S::T return 1) + sum(for $s in S::* return 1))"),
    (
        "for $i in (30, 1 to 45, 20, 0) return <l>{(I)[$i] ! local:id(.)}</l>",
        "for $i in (30, 1 to 45, 20, 0) return <l>{(I)[H(position() = $i)] ! local:id(.)}</l>",
    ),
    (
        "for $i in (30, 1 to 45, 20, 0) return <l>{I[$i] ! local:id(.)}</l>",
        "for $i in (30, 1 to 45, 20, 0) return <l>{I[H(position() = $i)] ! local:id(.)}</l>",
    ),
    (
        "for $i in (17 to 45, 18.0, 18.5) return <l>{$d/r/T[$i] ! local:id(.)}</l>",
        "for $i in (17 to 45, 18.0, 18.5) return <l>{$d/r/T[H(position() = $i)] ! local:id(.)}</l>",
    ),
    (
        "for $i in (17 to 45, 18e0) return <l>{$d/r/T[position() = $i][@n] ! local:id(.)}</l>",
        "for $i in (17 to 45, 18e0) return <l>{$d/r/T[H(position() = $i)][@n] ! local:id(.)}</l>",
    ),
    (
        "for $i in 17 to 45 return <l>{$d/descendant::T[$i] ! local:id(.)}</l>",
        "for $i in 17 to 45 return <l>{$d/descendant::T[H(position() = $i)] ! local:id(.)}</l>",
    ),
    ("I ! path()", "I ! local:path(.)"),
    ("I//text() ! path()", "I//text() ! local:path(.)"),
    (
        "let $s := I/B ! string() return I ! <l>{index-of($s, string(A[1]))}</l>",
        "let $s := I/B ! string() return I ! (let $k := string(A[1]) return <l>{for $v at $p in $s return if (H(exists(index-of($v, $k)))) then $p else ()}</l>)",
    ),
    (
        "let $s := I/B return I ! <l>{A ! index-of($s, .)}</l>",
        "let $s := I/B return I ! <l>{A ! (let $k := . return for $v at $p in $s return if (H(exists(index-of($v, $k)))) then $p else ())}</l>",
    ),
    (
        "let $s := N return (0 to 30, 5e0, '5', 1.5, true(), xs:float('0.1')) ! <l>{index-of($s, .)}</l>",
        "let $s := N return (0 to 30, 5e0, '5', 1.5, true(), xs:float('0.1')) ! <l>{let $k := . return for $v at $p in $s return if (exists(index-of($v, $k))) then $p else ()}</l>",
    ),
    ("fold-left(I, (), function($a, $o) { ($a, string($o/@j)) })", "I ! string(@j)[$yes and 1]"),
    (
        "let $s := fold-left(I, (), function($a, $o) { ($o, $a, $o) }) return (count($s), $s[7] ! local:id(.), tail($s) ! local:id(.))",
        "let $s := (reverse(I), I) return (count($s), $s[7] ! local:id(.), tail($s) ! local:id(.))",
    ),
];
const AXES: &[&str] = &["preceding-sibling", "following-sibling", "preceding", "following"];
const TESTS: &[&str] = &["a", "b", "*", "node()", "c", "element(a)", "text()"];
const ROWS: &[&str] =
    &["$d//a", "$d/r/a", "$d/r/b", "$d//*", "$d//c", "$as", "$d//text()", "$shuffled", "$d//@i", "($d, $bs)"];
const BESIDE_KEYS: &[&str] = &[
    "@i",
    "@n",
    "c",
    ".",
    "@n/xs:integer(.)",
    "(@i, @n)",
    "@zz",
    "c/text()",
    "string(@n)",
    "@i/data()",
    "c[1]",
    "name()",
];

/// A query with nodes beside others, and the same without indexes.
fn beside(rng: &mut Rng) -> (String, String) {
    let (with, without) = BESIDE[rng.below(BESIDE.len())];
    let parts = [
        ('I', rng.pick(ROWS)),
        ('S', rng.pick(AXES)),
        ('T', rng.pick(TESTS)),
        ('A', rng.pick(BESIDE_KEYS)),
        ('B', rng.pick(BESIDE_KEYS)),
        ('N', rng.pick(ATOMS)),
        ('H', "local:hidden"),
    ];
    let query = |form: &str| {
        let mut text = format!(
            "{PROLOG}declare function local:hidden($c) {{ boolean($c) }}; \
             declare function local:path($n as node()) as xs:string {{ if (empty($n/..)) then '/' else \
             replace(local:path($n/..), '^/$', '') || '/' || (typeswitch ($n) \
             case element() return 'Q{{}}' || name($n) || '[' || \
               1 + sum(for $s in $n/preceding-sibling::* return number(name($s) = name($n))) || ']' \
             case attribute() return '@' || name($n) \
             default return 'text()[' || 1 + sum(for $s in $n/preceding-sibling::text() return 1) || ']') }}; "
        );
        for c in form.chars() {
            match parts.iter().find(|(name, _)| *name == c) {
                Some((_, value)) => text.push_str(value),
                None => text.push(c),
            }
        }
        text
    };
    (query(with), query(without))
}

/// What template rules compare in their conditions.
const RULE_KEYS: &[&str] =
    &["@i", "@n", "c", ".", "@i/string()", "name()", "local-name()", "self::a/@i", "a/@n", "string(@n)"];
const RULE_VALUES: &[&str] = &[
    "'x'",
    "'X'",
    "'5'",
    "5",
    "5.0",
    "0",
    "-0e0",
    "'a'",
    "'b'",
    "'c'",
    "13",
    "'01'",
    "1e400",
    "''",
    "9007199254740993",
    "('1', '2')",
    "(3, 'x')",
    "true()",
    "xs:float(0.1)",
    "/r/@n",
];
const RULE_PATTERNS: &[&str] = &[
    "a[C]",
    "a[C]",
    "*[C]",
    "b[C]",
    "@*[C]",
    "text()[C]",
    "c[C]",
    "r/a[C]",
    "a[C][1]",
    "a[2][C]",
    "a[C]/c[C]",
    "a[c][C]",
    ".[C]",
    "(a|b)[C]",
    "a[C] | b[C]",
    "node()[C]",
];

/// A condition of a template rule.
fn rule_condition(rng: &mut Rng, depth: usize) -> String {
    if depth > 0 && rng.below(3) == 0 {
        let (a, b) = (rule_condition(rng, depth - 1), rule_condition(rng, depth - 1));
        return format!("({a} {} {b})", rng.pick(&["and", "or"]));
    }
    let inner = match rng.below(8) {
        0 => rng.pick(&["@i", "c", "@zz", "a", "@n", "@j"]).to_owned(),
        1 => format!("{}[{}]", rng.pick(&["@i", "c"]), rng.pick(&["1", ". = '5'", "2"])),
        // With the rules of XPath 1.0 as well, as these are not in queries.
        2 => {
            let (a, b) = (rng.pick(BESIDE_KEYS), rng.pick(BESIDE_KEYS));
            format!("{a} = {}::{}/{b}", rng.pick(AXES), rng.pick(TESTS))
        }
        _ => {
            let (key, value) = (rng.pick(RULE_KEYS), rng.pick(RULE_VALUES));
            let op = rng.pick(&["=", "=", "=", "eq", "!=", "&lt;"]);
            if rng.below(3) == 0 { format!("{value} {op} {key}") } else { format!("{key} {op} {value}") }
        }
    };
    match rng.below(10) {
        0 => format!("exists({inner})"),
        1 => format!("boolean({inner})"),
        2 => format!("exists(boolean({inner}))"),
        3 => format!("not({inner})"),
        _ => inner,
    }
}

/// A stylesheet with many rules, and the same with conditions that say nothing about the node.
fn rules(rng: &mut Rng) -> (String, String) {
    let version = rng.pick(&["3.0", "3.0", "1.0"]);
    let collation = if rng.below(5) == 0 {
        "default-collation='http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'"
    } else {
        ""
    };
    let mut forms = [String::new(), String::new()];
    for form in &mut forms {
        let _ = write!(
            form,
            "<xsl:stylesheet version='{version}' {collation} xmlns:xsl='http://www.w3.org/1999/XSL/Transform' \
             xmlns:xs='http://www.w3.org/2001/XMLSchema'><xsl:template match='/'><o><xsl:apply-templates \
             select='//node() | //@*'/></o></xsl:template>"
        );
    }
    for number in 0..6 + rng.below(30) {
        let (mut plain, pattern) = (String::new(), rng.pick(RULE_PATTERNS));
        let mut fast = String::new();
        for c in pattern.chars() {
            if c == 'C' {
                let condition = rule_condition(rng, 1);
                let _ = write!(plain, "not(not({condition}))");
                fast.push_str(&condition);
            } else {
                plain.push(c);
                fast.push(c);
            }
        }
        let priority = if rng.below(3) == 0 { format!("priority='{}'", rng.below(4)) } else { String::new() };
        for (form, pattern) in forms.iter_mut().zip([&fast, &plain]) {
            let _ = write!(
                form,
                "<xsl:template {priority} match=\"{pattern}\">{number}<xsl:text> </xsl:text>{}</xsl:template>",
                if number % 3 == 0 { "<xsl:next-match/>" } else { "" }
            );
        }
    }
    let [fast, plain] = forms.map(|form| form + "</xsl:stylesheet>");
    (fast, plain)
}

/// What ends before all items were looked at.
const EARLY: &[&str] = &["some ", "every ", "exists(", "empty(", "boolean(", ")[1]", "subsequence("];

/// Queries cannot have more than this in either form.
const MAX_STEPS: u64 = 3_000_000;

struct Setting {
    documents: Vec<Node>,
}

/// A document with rows; some have several values of a key, and some have none.
fn document(rng: &mut Rng, rows: usize) -> Option<Node> {
    let mut text = String::from("<r n='7'>");
    for id in 0..rows {
        let name = rng.pick(&["a", "a", "b"]);
        let _ = write!(text, "<{name} j='{id}'");
        if rng.below(8) > 0 {
            let _ = write!(text, " i='{}'", rng.pick(VALUES));
        }
        if rng.below(8) > 0 {
            let _ = write!(text, " n='{}'", rng.below(14));
        }
        let _ = write!(text, " d='20{:02}-0{}-11'>", rng.below(9), 1 + rng.below(3));
        for _ in 0..rng.below(4) {
            let value = if rng.below(2) == 0 { rng.pick(VALUES).to_owned() } else { rng.below(14).to_string() };
            let _ = write!(text, "<c>{value}</c>");
        }
        if rng.below(5) == 0 {
            let _ = write!(text, "<a j='n{id}' i='{}' n='{}'/>", rng.pick(VALUES), rng.below(14));
        }
        let _ = write!(text, "</{name}>");
    }
    text.push_str("</r>");
    Document::parse(&text).ok().map(|d| d.root())
}

const PROLOG: &str = "declare namespace map = 'http://www.w3.org/2005/xpath-functions/map'; declare variable $d := .; declare variable $yes := exists($d/r); \
    declare variable $as := $d/r/a; declare variable $bs := $d/r/b; declare variable $one := $d/r/a[1]; \
    declare variable $none := (); declare variable $shuffled := for $a in $d//a order by $a/@d, $a/@j return $a; \
    declare variable $numbers := (5, 3, 3, 1.5, 7 to 30, xs:double('NaN'), 2e0, xs:float('0.1'), 0.1); \
    declare variable $strings := ('5', '3', 'x', '', 'a5', (1 to 20) ! string(.)); \
    declare variable $mixed := (1 to 20) ! (if (. mod 2) then string(.) else <x>{.}</x>); \
    declare variable $untyped := $d//@i/data(); declare variable $doubles := (1 to 30) ! (. div 2e0); \
    declare variable $rows := $d/r/* ! map { 'j': string(@j), 'i': string(@i), 'n': (if (@n) then xs:integer(@n) else ()), \
        'u': @i/data(), 'c': array { c/data() }, 'm': map { 'i': string(@i), 'j': 'm' || @j }, 'b': exists(c) }; \
    declare variable $array := array { $rows }; \
    declare variable $table := map { 'rows': $array, 'list': $rows, 'nested': [$array, 5] }; \
    declare function local:id($n) { $n ! (if (. instance of node()) then concat(name(), @j, '=', string()) \
        else if (. instance of map(*)) then concat('map', ?j) else string(.)) }; \
    declare function local:key($n) { string($n/@n) }; \
    declare function local:typed($n as node()) as xs:string? { $n/@i }; \
    declare function local:input($n as node()) as element()* { $n/r/a }; \
    declare function local:find($ns, $k) { $ns[string(.) = $k] ! local:id(.) }; ";

/// An operand for an item.
fn operand(rng: &mut Rng, keys: &[&str], of: &str) -> String {
    let key = rng.pick(keys);
    if of == "." && rng.below(2) == 0 {
        key.replace("V/", "").replace("V?", "?").replace('V', ".")
    } else {
        key.replace('V', of)
    }
}

/// Conditions for `x` and `y`, in the form for variables and in that for a predicate.
fn condition(rng: &mut Rng, (xs, ys): (&[&str], &[&str]), depth: usize) -> (String, String) {
    if depth > 0 && rng.below(3) == 0 {
        let (a, b) = (condition(rng, (xs, ys), depth - 1), condition(rng, (xs, ys), depth - 1));
        let op = rng.pick(&["and", "and", "and", "or"]);
        let form = |a: String, b: String| format!("({a} {op} {b})");
        return (form(a.0, b.0), form(a.1, b.1));
    }
    let x = match rng.below(12) {
        0 => rng
            .pick(&[
                "'5'",
                "5",
                "3.0",
                "()",
                "('3', '4')",
                "(3, 'x')",
                "$numbers",
                "$d//@n",
                "'x'",
                "max($d//a/xs:integer(@n))",
                "$d/r/a/@i",
                "/r/b/c",
                "count(/r/a)",
                "min($d/r/b/@n)",
                "avg(/r/a/@n) * 1.2",
                "$as/c",
                "distinct-values($d/r/a/@i)",
                "$d/r/b/@n/string()",
                "/r/a[3]/@n",
            ])
            .to_owned(),
        _ => operand(rng, xs, "$x"),
    };
    let y = rng.pick(ys);
    let op = rng.pick(OPERATORS);
    let here = operand(rng, &[y], ".");
    let there = y.replace('V', "$y");
    let (form, swap) = (rng.below(16), rng.below(2) == 0);
    let of = |y: String| {
        let compared = if swap { format!("{y} {op} {x}") } else { format!("{x} {op} {y}") };
        match form {
            0 => format!("not({compared})"),
            1 => format!("exists({y}[{}])", compared.replace(&y, ".")),
            2 => format!("boolean({compared})"),
            _ => compared,
        }
    };
    (of(there), of(here))
}

impl Setting {
    fn run(&self, query: &str, document: usize) -> Result<(String, u64), Error> {
        let limits = EvaluationLimits::default().max_steps(MAX_STEPS);
        let query = Query::builder().compile(query)?;
        let run = Execution::new(&query).source(self.documents[document].clone()).limits(limits);
        let outcome = run.max_stack_bytes(8 << 20).run()?;
        let mut text = String::new();
        for item in outcome.value().iter() {
            let _ = write!(text, "{} ", nimloth::serialize_adaptive(item));
        }
        Ok((text, outcome.steps()))
    }

    /// The message for a stylesheet without the rules that a problem does not need.
    fn reduced(&self, (with, without): (&str, &str), document: usize) -> Option<String> {
        const RULE: &str = "<xsl:template ";
        let (mut a, mut b): (Vec<&str>, Vec<&str>) = (with.split(RULE).collect(), without.split(RULE).collect());
        let check = |a: &[&str], b: &[&str]| self.check_rules((&a.join(RULE), &b.join(RULE)), document).err();
        // The last one has the end of the stylesheet.
        for i in (2..a.len().min(b.len()).saturating_sub(1)).rev() {
            let (rule, plain) = (a.remove(i), b.remove(i));
            if check(&a, &b).is_none() {
                a.insert(i, rule);
                b.insert(i, plain);
            }
        }
        check(&a, &b).map(|message| format!("{message}: {}", a.join(RULE)))
    }

    /// Whether a stylesheet has the same result with and without an index for its rules.
    fn check_rules(&self, (with, without): (&str, &str), document: usize) -> Result<(bool, bool), String> {
        let run = |text: &str| {
            let sheet = Stylesheet::builder().compile(&Document::parse(text)?.root())?;
            let limits = EvaluationLimits::default().max_steps(MAX_STEPS);
            let run = Transformation::new(&sheet).source(self.documents[document].clone()).limits(limits).run();
            let steps = run.steps();
            Ok((run.into_result()?.principal().serialize()?, steps))
        };
        match (run(with), run(without)) {
            (Ok((a, fast)), Ok((b, slow))) if a == b => Ok((true, fast < slow)),
            (Ok((a, _)), Ok((b, _))) => Err(format!("{a} instead of {b}")),
            (Err(a), Err(b)) if Error::code(&a) == Error::code(&b) => Ok((false, false)),
            (Err(e), _) | (_, Err(e)) if e.category() == ErrorCategory::Limit => Ok((false, false)),
            (Err(a), b) => Err(format!("{a} instead of {b:?}")),
            (Ok(_), Err(e)) => Err(format!("a result instead of {e}")),
        }
    }

    /// The result of the query with and without indexes; whether it had one and an index helped.
    /// Where the evaluation `ends_early`, which errors it finds depends on the order.
    fn check(&self, (with, without): (&str, &str), ends_early: bool, document: usize) -> Result<(bool, bool), String> {
        match (self.run(with, document), self.run(without, document)) {
            (Ok(a), Ok(b)) if a.0 == b.0 => Ok((true, a.1 < b.1)),
            (Ok(a), Ok(b)) => Err(format!("{} instead of {}", a.0, b.0)),
            (_, Err(e)) if e.category() == ErrorCategory::Limit => Ok((false, false)),
            (Err(a), Ok(_)) if ends_early && a.category() != ErrorCategory::Limit => Ok((false, false)),
            (Err(a), Ok(b)) => Err(format!("{a} instead of {}", b.0)),
            (_, Err(_)) => Ok((false, false)),
        }
    }
}

pub fn run(iterations: usize, seed: u64) -> usize {
    start_watch();
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(seed);
    let mut documents = Vec::new();
    for rows in [0, 1, 5, 12, 18, 24, 30, 40] {
        documents.extend(document(&mut rng, rows));
    }
    let setting = Setting { documents };
    let (mut problems, mut checked, mut faster) = (0, 0, 0);
    for _ in 0..iterations {
        let input = |rng: &mut Rng| match rng.below(12) {
            0 | 1 => (rng.pick(ATOMS), ATOM_KEYS),
            2 | 3 => (rng.pick(MAPS), MAP_KEYS),
            _ => (rng.pick(NODES), NODE_KEYS),
        };
        let ((xs, x_keys), (ys, y_keys)) = (input(&mut rng), input(&mut rng));
        let (with, predicate) = condition(&mut rng, (x_keys, y_keys), 2);
        let hidden = |c: &str| format!("(if ($yes) then boolean({c}) else false())");
        let mut shape = rng.pick(SHAPES).to_owned();
        let mut with = with;
        // Parts of the condition as variables of their own.
        for (name, part) in [("$kk", "$y/@n"), ("$ll", "$x/@i"), ("$mm", "string($y/@i)"), ("$nn", "$y/c")] {
            if shape.contains(" where C") && with.contains(part) && rng.below(4) == 0 {
                with = with.replace(part, name);
                shape = shape.replace(" where C", &format!(" let {name} := {part} where C"));
            }
        }
        let ends_early = EARLY.iter().any(|early| shape.contains(early));
        let query = |condition: &str, predicate: &str| {
            let mut text = String::from(PROLOG);
            for c in shape.split_inclusive(['I', 'J', 'C', 'P', 'R']) {
                let Some(kind) = c.chars().last() else { continue };
                let value = match kind {
                    'I' => xs,
                    'J' => ys,
                    'C' => condition,
                    'P' => predicate,
                    'R' => "<p>{local:id($x), local:id($y)}</p>",
                    _ => {
                        text.push_str(c);
                        continue;
                    }
                };
                text.push_str(&c[..c.len() - 1]);
                text.push_str(value);
            }
            text
        };
        let (mut fast, mut slow) = (query(&with, &predicate), query(&hidden(&with), &hidden(&predicate)));
        let mut ends_early = ends_early;
        let are_rules = rng.below(16) == 0;
        if are_rules {
            (fast, slow) = rules(&mut rng);
        } else if rng.below(4) == 0 {
            ((fast, slow), ends_early) = (beside(&mut rng), true);
        }
        let document = rng.below(setting.documents.len());
        let start = Instant::now();
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((start, fast.clone()));
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if are_rules {
                setting.check_rules((&fast, &slow), document)
            } else {
                setting.check((&fast, &slow), ends_early, document)
            }
        }));
        let text = fast.trim_start_matches(PROLOG);
        match outcome {
            Ok(Err(message)) => {
                problems += 1;
                let reduced = if are_rules { setting.reduced((&fast, &slow), document) } else { None };
                let message: String = message.chars().take(600).collect();
                println!("JOIN {message} [document {document}]: {}", reduced.as_deref().unwrap_or(text));
            }
            Ok(Ok(_)) if start.elapsed() > Duration::from_secs(10) => {
                problems += 1;
                println!("SLOW {:?} [document {document}]: {text}", start.elapsed());
            }
            Ok(Ok((ran, helped))) => {
                checked += usize::from(ran);
                faster += usize::from(helped);
            }
            Err(_) => {
                problems += 1;
                println!("PANIC [document {document}]: {text}");
            }
        }
    }
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    println!("{checked} joins checked, {faster} of them with fewer steps because of an index");
    problems
}
