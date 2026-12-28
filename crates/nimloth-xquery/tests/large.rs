//! Indexes and shared memory for large inputs: the results are those of the plain evaluation, and
//! the work does not grow with the square of the input.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;
use nimloth_xpath::EvaluationLimits;
use nimloth_xquery::{Execution, Query};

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

/// Splits a long test: each of these has a part of the cases, and they run side by side.
macro_rules! parts {
    ($cases:ident, $($name:ident($part:expr)),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                $cases(&$part);
            }
        )+
    };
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

parts!(
    steps_with_keys,
    steps_with_keys_from_children(["$d/r/a"]),
    steps_with_keys_from_descendants(["$d//a"]),
    steps_with_keys_from_grandchildren(["$d/r/a/a"]),
    steps_with_keys_from_all_elements(["$d/descendant-or-self::*"]),
);

fn steps_with_keys(bases: &[&str]) {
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
    for base in bases {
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
}

#[test]
fn keys_on_both_sides() {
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

parts!(
    lookups_in_loops,
    lookups_in_loops_from_the_root(["$d/r/a", "$d//a", "/r/a", "$as"]),
    lookups_in_loops_from_the_parent(["../a", "../../r/a", "../a/a", "../a/(a, c)"]),
    lookups_in_loops_with_predicates(["../a[c = '2']", "../a[2 to 30]", "../*[position() > 3]", "../a[@i = $k]"]),
    lookups_in_loops_of_others(["$mixed", "($as, $as)", "reverse(../a)", ".", "../none"]),
);

/// Loops whose condition has something of the context item or that number their items.
fn lookups_in_loops(inputs: &[&str]) {
    let conditions = [
        "$n/@i = @i",
        "@i eq $n/@i",
        "$n/@i = @none",
        "$n/@i = @i + 1",
        "$n/@i = number(@i)",
        "$n/c = @i and $n/@i = $k",
        "$n/@j > '3' and $n/@i = string(@i)",
        "$n/@i = ../a[2]/@i",
        "$n/@i = position()",
        "$n/@i = (@i, $k)",
        "$n = $n/@i",
        "$n/@i = $p",
        "$n/@i = last()",
        "$n/@i = xs:date(@i)",
        "$n/c eq @i",
        "$n/@i = $n/../b/@i",
    ];
    for input in inputs {
        for condition in conditions {
            let query = |body: &str| {
                same(&format!(
                    "let $as := $d//a, $k := '4', $p := 5 return string-join($d/r/b[position() < 9]/({body}) ! string(.), ' ')"
                ));
            };
            query(&format!("for $n in {input} where {condition} return $n/@j"));
            query(&format!("for $n in {input} where {condition} order by $n/@j return $n/@j"));
            query(&format!("for $n at $q in {input} where {condition} return ($q, $n/@j)"));
            query(&format!("for $n at $p in {input} where {condition} return ($p, $n/@j)"));
            query(&format!("for $n at $q in {input} let $z := $q where {condition} order by $z descending return $q"));
            query(&format!("for $n allowing empty in {input} where {condition} return count($n)"));
            query(&format!("for $n as element()? allowing empty at $q in {input} where {condition} return $q"));
            query(&format!("for $n as element(a) in {input} where {condition} return $n/@j"));
            query(&format!("for $n as element(b) in {input} where {condition} return $n/@j"));
            query(&format!("(for $n as element(a) in {input} where {condition} order by $n return $n/@j)[1]"));
            query(&format!("some $n in {input} satisfies ({condition})"));
            query(&format!("not(some $n in {input} satisfies ({condition} and $n/c))"));
            query(&format!("every $n in {input} satisfies ({condition})"));
            query(&format!("exists(for $n in {input} where {condition} return $n)"));
        }
    }
}

/// One index for all nodes of a path, from many parents.
#[test]
fn paths_with_keys() {
    let data = "declare variable $g := document { <r>{ for $i in 1 to 30 return
        <g n='{$i mod 3}'><h>{ for $j in 1 to $i mod 4 return <a i='{($i * $j) mod 7}' j='{$i}.{$j}'><c>{$j}</c>{
            if ($j = 2) then <h><a i='{$i mod 7}' j='{$i}i'/></h> else ()}</a>}</h></g> }</r> };
        declare function local:j($n) { string-join($n/@j, ' ') };";
    for path in [
        "$g/r/g/h/a",
        "$g//h/a",
        "$g//h//a",
        "$g/r/g[@n = '1']/h/a",
        "$g/r/g[2]/h/a",
        "$g/r/g[last()]/h/a",
        "$g//*/a",
        "$g/r/g[@n = $k]/h/a",
        "$gs/h/a",
        "$gs//a",
        "($gs | $gs/h)//a",
        "$g/r/g/h/(a | a/h/a)",
        "$one/g/h/a",
        "$g/r/g/h/a[c]",
        "$g/r/g/h/a[1]",
        "$g/r/g/h[a[2]]/a",
        "reverse($gs)/h/a",
        "($gs, $gs)/h/a",
        "$g/r/g/h/none",
    ] {
        for predicate in [
            "[@i = $k]",
            "[@i eq string($k)]",
            "[@i = $k][c = 1]",
            "[@i = $k][2]",
            "[c and @i = $k]",
            "[$k = @i]/c",
            "[@i = $k]/..",
            "[@i = ($k, 2)]",
            "[@i = $k]//a",
            "[c = $k]",
            "[@none = $k]",
            "[. = $k]",
        ] {
            same(&format!(
                "{data} let $gs := $g/r/g, $one := $g/r return for $k in (0 to 4, 1, 2) return
                 (local:j({path}{predicate}), count({path}{predicate}), exists({path}{predicate}), '|',
                  local:j(({path}{predicate})[1]), some $x in {path}{predicate} satisfies $x/@j = '5.1')"
            ));
        }
    }
    // The start decides, not the place in the program.
    assert_eq!(
        same(&format!(
            "{data} string-join(for $x in 1 to 4, $g1 in $g/r/g[position() = (3, 7, 11)] return count($g1/h/a[@i = $x]), '')"
        )),
        same(&format!(
            "{data} string-join(for $x in 1 to 4, $g1 in $g/r/g[position() = (3, 7, 11)] return count($g1/h/a[string(@i) = string($x)]), '')"
        )),
    );
}

/// Nodes with the keys `@a` <= `@b`, some of which overlap, and others that are awkward.
const RANGES: &str = "declare variable $g := document { <r>{ for $i in 1 to 60
        let $a := ($i * 37) mod 53, $b := $a + ($i mod 5) * ($i mod 7) return
        <x a='{$a}' b='{$b}' i='{$i}' h='{$a div 4}' e='{$a}e0' s='{codepoints-to-string(97 + $a mod 26)}'
            d='{xs:date('2020-02-20') + $a * xs:dayTimeDuration('P1D')}{('', 'Z', '+14:00', '-14:00')[1 + $i mod 4]}'
            t='{xs:date('2020-02-20') + $b * xs:dayTimeDuration('P1D')}' z='{if ($i mod 9 = 0) then 'NaN' else $b}'
            q='{if ($i = 40) then 'x' else $a}' n='99999999999999999999999{$a}.{$i mod 3}'>{
            if ($i mod 11 = 0) then attribute o { $a } else (), (1 to $i mod 4) ! <k>{($a + . * 9) mod 53}</k>}</x> }</r> };
        declare variable $xs := $g/r/x;
        declare function local:i($n) { string-join($n/@i, ' ') };";

parts!(
    typed_keys,
    typed_keys_equal(["=", "eq"]),
    typed_keys_not_equal(["!=", "ne"]),
    typed_keys_less(["<", "lt"]),
    typed_keys_less_or_equal(["<=", "le"]),
    typed_keys_greater([">", "gt"]),
    typed_keys_greater_or_equal([">=", "ge"]),
);

/// Comparisons with keys that are typed, for `=` and for an order.
fn typed_keys(operators: &[&str]) {
    let keys = [
        ("xs:integer(@a)", "xs:integer($v)"),
        ("xs:integer(@a)", "xs:decimal($v) + 0.5"),
        ("xs:integer(@a)", "xs:double($v)"),
        ("xs:integer(@a)", "xs:untypedAtomic($v)"),
        ("xs:integer(@a)", "string($v)"),
        ("xs:decimal(@h)", "$v div 4"),
        ("xs:decimal(@h)", "xs:float($v div 4)"),
        ("xs:decimal(@n)", "xs:decimal('99999999999999999999999' || $v)"),
        ("xs:decimal(@n)", "xs:double('99999999999999999999999' || $v)"),
        ("xs:double(@e)", "$v"),
        ("xs:float(@h)", "xs:double($v div 4)"),
        ("number(@z)", "$v"),
        ("number(@z)", "number('x')"),
        ("number(@q)", "$v"),
        ("number(@o)", "$v"),
        ("xs:integer(@q)", "$v"),
        ("@q", "$v"),
        ("@a", "$v"),
        ("@e", "$v"),
        ("@z", "xs:float($v)"),
        ("@s", "codepoints-to-string(97 + $v)"),
        ("@s", "xs:untypedAtomic('m')[$v > 1]"),
        ("string(@a)", "string($v)"),
        ("string(@a)", "$v"),
        ("xs:date(@d)", "xs:date('2020-02-20') + $v * xs:dayTimeDuration('P1D')"),
        ("xs:date(@d)", "xs:untypedAtomic(xs:date('2020-02-20Z') + $v * xs:dayTimeDuration('P1D'))"),
        ("@d", "xs:date('2020-02-20') + $v * xs:dayTimeDuration('P1D')"),
        ("xs:dateTime(xs:date(@d))", "xs:dateTime('2020-02-25T13:00:00Z') + $v * xs:dayTimeDuration('PT1H')"),
        ("xs:date(@d)", "xs:dateTime('2020-02-25T13:00:00Z')[$v > 0]"),
        ("xs:dayTimeDuration('PT1H') * xs:integer(@a)", "$v * xs:dayTimeDuration('PT1H')"),
        ("xs:duration('P' || $v || 'D')", "@t"),
        ("year-from-date(xs:date(@d))", "2020 + $v mod 2"),
        ("xs:gYear(xs:date(@d))", "xs:gYear('2020')[$v > 0]"),
        ("xs:boolean(xs:integer(@a) mod 2)", "$v > 20"),
        ("xs:hexBinary(string(10 + xs:integer(@a)))", "xs:hexBinary(string(10 + $v))"),
        ("xs:QName('a' || @s)", "xs:QName('ab')[$v > 0]"),
        ("k", "$v"),
        ("k", "string($v)"),
        ("k", "($v, $v + 20)"),
        ("k", "(xs:string($v), $v)"),
        ("k/xs:integer(.)", "$v"),
        ("xs:integer(k)", "$v"),
        ("xs:integer(k[1])", "$v"),
        ("xs:integer(@a) + 3", "$v"),
        ("-xs:integer(@a)", "-$v"),
        ("3 - xs:integer(@a)", "(-$v, 2)"),
        ("xs:integer(@a)", "()"),
        ("string-length(k[1])", "$v mod 3"),
        ("@none", "$v"),
        ("number(@none)", "$v"),
        (".", "string($v)"),
        ("xs:integer(k[1])", "($v to $v + 5)"),
        // There is an index when the type of the value changes.
        ("@a", "((string($v))[$v < 8], ($v)[$v >= 8])"),
        ("xs:integer(@a)", "(($v)[$v < 8], (string($v))[$v >= 8])"),
        ("xs:integer(@a)", "(($v)[$v < 8], (xs:untypedAtomic($v))[$v >= 8])"),
        ("xs:integer(@a)", "(($v)[$v < 8], (xs:untypedAtomic('x'))[$v >= 8])"),
        ("xs:date(@d)", "((xs:date('2020-03-01'))[$v < 8], ($v)[$v >= 8])"),
    ];
    for (key, value) in keys {
        for op in operators {
            for query in [
                format!("string-join(for $v in (0 to 12, 50) return local:i($g/r/x[{key} {op} {value}]), '|')"),
                format!("string-join(for $v in (0 to 12, 50) return local:i($xs[{value} {op} {key}]), '|')"),
                format!("for $v in (0 to 12, 50) return exists($g/r/x[{key} {op} {value}])"),
                format!(
                    "for $v in (0 to 12, 50) return string((for $x in $g/r/x where $x/({key}) {op} {value} return $x)[1]/@i)"
                ),
                format!("for $v in (0 to 12, 50) return count($xs[{key} {op} {value}][k])"),
                format!("for $v in (0 to 12, 50) return some $x in $xs satisfies $x/({key}) {op} {value}"),
            ] {
                same(&format!("{RANGES} {query}"));
            }
        }
    }
}

/// Keys with the types of a schema.
#[test]
fn keys_of_schemas() {
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
        <xs:simpleType name='size'><xs:restriction base='xs:integer'/></xs:simpleType>
        <xs:element name='r'><xs:complexType><xs:sequence><xs:element name='x' maxOccurs='unbounded'><xs:complexType>
        <xs:attribute name='i' type='xs:string'/><xs:attribute name='a' type='size'/><xs:attribute name='b' type='xs:decimal'/>
        <xs:attribute name='d' type='xs:date'/><xs:attribute name='l' type='xs:NMTOKENS'/>
        </xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element></xs:schema>";
    let schema = nimloth_xml::parse_str(schema, &nimloth_xml::ParseOptions::default()).unwrap();
    let builder = Query::builder().schema(&schema.root());
    let mut values = 0;
    for condition in [
        "@a = $v",
        "@a < $v",
        "@a le $v",
        "@a = string($v)",
        "@a = xs:untypedAtomic($v)",
        "@b > $v",
        "@b = $v + 0.5",
        "@a <= $v and @b > $v",
        "@b ge $v and @a lt $v + 4",
        "@d = xs:date('2020-01-01') + $v * xs:dayTimeDuration('P1D')",
        "@d > xs:date('2020-01-01') + $v * xs:dayTimeDuration('P1D')",
        "@l = string($v)",
        "@l = $v",
        "@l eq string($v)",
    ] {
        let query = |plain: &str| {
            let query = format!(
                "{plain} import schema default element namespace ''; let $g := validate {{ <r>{{ for $i in 1 to 60
                 let $a := ($i * 37) mod 53 return <x i='{{$i}}' a='{{$a}}' b='{{$a + $i mod 4 + 0.5}}' l='{{$a}} {{$i}}'
                 d='{{xs:date('2020-01-01') + $a * xs:dayTimeDuration('P1D')}}'/> }}</r> }}
                 for $v in 0 to 20 return ('|', $g/x[{condition}]/string(@i), count($g/x[{condition}]))"
            );
            common::run_with(builder.clone(), &query).unwrap_or_else(|e| e.code().local_name().to_owned())
        };
        let found = query("");
        values += usize::from(found.contains('|'));
        assert_eq!(found, query(PLAIN), "{condition}");
    }
    assert!(values >= 9, "{values}");
}

const UNIONS: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
    <xs:simpleType name='number'><xs:union memberTypes='xs:integer xs:decimal xs:double'/></xs:simpleType>
    <xs:simpleType name='numbers'><xs:list itemType='number'/></xs:simpleType>
    <xs:simpleType name='any'><xs:union memberTypes='xs:integer xs:date xs:double xs:string'/></xs:simpleType>
    <xs:element name='r'><xs:complexType><xs:sequence><xs:element name='x' maxOccurs='unbounded'><xs:complexType>
    <xs:attribute name='i'/><xs:attribute name='s' type='xs:string'/><xs:attribute name='a' type='number'/><xs:attribute name='b' type='number'/>
    <xs:attribute name='l' type='numbers'/><xs:attribute name='u' type='any'/><xs:attribute name='v' type='any'/>
    <xs:attribute name='h' type='number'/></xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element></xs:schema>";

parts!(
    mixed_keys,
    mixed_keys_of_a_path(("$g/x", 165)),
    mixed_keys_of_a_variable(("$xs", 165)),
    mixed_keys_of_all_nodes(("$all", 135)),
    mixed_keys_of_few_nodes(("$few", 135)),
);

/// Keys of several kinds: of a union, or of nodes with a type and others without. So many of the queries at least have
/// values and not errors.
fn mixed_keys((nodes, least): &(&str, usize)) {
    let schema = nimloth_xml::parse_str(UNIONS, &nimloth_xml::ParseOptions::default()).unwrap();
    let builder = Query::builder().schema(&schema.root());
    let data = "let $r := <r>{ for $i in 1 to 90 let $a := ($i * 37) mod 53, $b := $a + $i mod 6,
        $as := function($n) { ($n, $n || '.0e0', $n || '.0', $n || '.5e0', $n || '.5')[1 + $i mod 5] } return
        <x i='{$i}' s='{$a}' a='{if ($i = 77) then 'NaN' else $as($a)}' b='{$as($b)}' l='{$a} {$b}.5e0 {$b + 20}'
           u='{($a, xs:date('2020-01-01') + $a * xs:dayTimeDuration('P1D'), $a || 'e0', 'n' || $a)[1 + $i mod 4]}'
           v='{($a, $a || 'e0')[1 + $i mod 2]}'
           h='{9007199254740990 + $i mod 7}{('', '.0e0', '.5')[1 + $i mod 3]}'/> }</r>,
        $g := validate { $r }, $xs := $g/x, $all := ($xs, $r/x), $few := ($r/x[position() < 31], $xs[position() > 30])";
    let mut values = 0;
    for condition in [
        "@a = $v",
        "@a = $v + 0.5",
        "@a = xs:double($v)",
        "@a = xs:float($v) + 0.5",
        "@a = xs:untypedAtomic($v)",
        "@a = string($v)",
        "@a = ($v, $v + 0.5, xs:double($v) + 3)",
        "@a eq $v",
        "@a lt xs:double($v)",
        "@a < $v",
        "@a <= $v + 0.5",
        "@a > xs:double($v)",
        "@a >= xs:untypedAtomic($v)",
        "@a >= ($v, xs:double($v) + 0.5)",
        "@a <= $v and @b > $v",
        "@a < xs:double($v) and $v + 0.5 <= @b",
        "@b ge $v and @a lt $v + 4",
        "@a > $v and @a < 2 * $v",
        "@l = $v",
        "@l = $v + 0.5",
        "@l < $v",
        "@l > $v and @l < $v + 2",
        "@l <= $v and @a >= xs:double($v)",
        "@u = xs:untypedAtomic($v)",
        "@u = xs:untypedAtomic('n' || $v)",
        "@u = $v",
        "@u = string($v)",
        "@u > xs:untypedAtomic('3')",
        "@v = $v",
        "@v < $v",
        "@v = xs:untypedAtomic($v)",
        "@v = xs:date('2020-01-01')",
        "@a = xs:double('NaN')[$v > 0]",
        "@h = 9007199254740986 + $v",
        "@h = xs:double(9007199254740986 + $v)",
        "@h < 9007199254740986 + $v",
        "@h >= xs:double(9007199254740986 + $v)",
        "@h <= 9007199254740986 + $v and @h >= 9007199254740985 + $v",
        "@h > xs:decimal(9007199254740986 + $v) - 0.5",
        "@h = xs:untypedAtomic(9007199254740986 + $v)",
        "@s = string($v)",
        "@s < xs:untypedAtomic($v)",
        "@s = $v",
        "@s = (string($v)[$v < 8], $v[$v >= 8])",
        "number(@a) = $v",
        "xs:string(@a) = string($v)",
    ] {
        let of_x = condition.replace('@', "$x/@");
        for body in [
            format!("{nodes}[{condition}]/string(@i)"),
            format!("count({nodes}[{condition}]), string(({nodes}[{condition}])[1]/@i)"),
            format!("for $x at $p in {nodes} where {of_x} return $p"),
            format!("(for $x in {nodes} where {of_x} and $x/@i > 4 return string($x/@i))[position() < 3]"),
            format!("some $x in {nodes} satisfies ({of_x})"),
        ] {
            let query = |plain: &str| {
                let query = format!(
                    "{plain} import schema default element namespace ''; {data} for $v in 0 to 20 return ('|', {body})"
                );
                common::run_with(builder.clone(), &query).unwrap_or_else(|e| e.code().local_name().to_owned())
            };
            let found = query("");
            values += usize::from(found.contains('|'));
            assert_eq!(found, query(PLAIN), "{body}");
        }
    }
    assert!(values >= *least, "{values}");
}

/// The same for the number of steps.
#[test]
fn work_with_mixed_keys() {
    let schema = nimloth_xml::parse_str(UNIONS, &nimloth_xml::ParseOptions::default()).unwrap();
    for body in [
        "count(for $o in $g/x, $x in $g/x where $x/@a = $o/@b return 1)",
        "count(for $o in $g/x, $x in $g/x where $x/@a <= $o/@b and $x/@b >= $o/@a return 1)",
        "count(for $o in $g/x let $b := number($o/@b) return $g/x[@a lt $b][@b gt $b])",
        "count(for $o in $g/x let $b := $o/@b return (for $x in $g/x where $x/@a >= $b return $x)[1])",
        "let $all := ($r/x, $g/x) return count(for $o in $g/x let $b := $o/@b return $all[@a = $b])",
    ] {
        let query = format!(
            "import schema default element namespace ''; let $r := <r>{{ for $i in 1 to 4000 return
             <x a='{{$i}}{{('', '.0e0')[1 + $i mod 2]}}' b='{{$i}}{{('', '.0e0')[1 + $i idiv 2 mod 2]}}'/> }}</r>,
             $g := validate {{ $r }} return {body}"
        );
        let query = Query::builder().schema(&schema.root()).compile(&query).unwrap();
        let limits = EvaluationLimits::default().max_steps(3_000_000);
        Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

/// Many nodes within a bound are found one after the other.
#[test]
fn wide_ranges() {
    let data = "let $g := <r>{(1 to 300) ! <x i='{.}' a='{(. * 37) mod 101}'>{
            (1 to . mod 3) ! <k>{(. * 41) mod 103}</k>}</x>}</r>, $xs := $g/x return";
    for key in ["xs:integer(@a)", "@a/number(.)", "xs:integer(k[1])", "k/xs:integer(.)"] {
        for op in ["<", "<=", ">", ">=", "="] {
            for query in [
                format!("string-join($g/x[{key} {op} $v]/@i, ' ')"),
                format!("string-join($xs[{key} {op} $v]/@i, ' ')"),
                format!("string-join($xs[{key} {op} $v][2]/@i, ' ')"),
                format!("string-join(($xs[{key} {op} $v])[position() < 4]/@i, ' ')"),
                format!("count($g/x[{key} {op} $v][k])"),
                format!("(for $x in $g/x where $x/({key}) {op} $v return string($x/@i))[position() < 70]"),
                format!("for $x at $p in $xs where $x/({key}) {op} $v return $p"),
                format!("$g/x[{key} {op} $v][last()]/string(@i)"),
            ] {
                same(&format!("{data} for $v in (0 to 9, 20, 50, 80, 99 to 103) return ('|', {query})"));
            }
        }
    }
}

parts!(
    ranges_of_keys,
    ranges_of_keys_between([("<=", ">"), ("<", ">=")]),
    ranges_of_keys_outside([(">", "<"), (">=", "<=")]),
    ranges_of_keys_on_one_side([("<", "<="), (">", ">=")]),
    ranges_of_keys_of_single_values([("lt", "ge")]),
);

/// Two bounds.
fn ranges_of_keys(operators: &[(&str, &str)]) {
    let pairs = [
        ("xs:integer(@a)", "xs:integer(@b)", "$v"),
        ("number(@a)", "number(@z)", "$v"),
        ("@a", "@b", "$v"),
        ("@a", "@b", "string($v)"),
        ("@a", "xs:integer(@b)", "$v"),
        ("xs:date(@d)", "xs:date(@t)", "xs:date('2020-02-20') + $v * xs:dayTimeDuration('P1D')"),
        ("xs:integer(@a)", "xs:integer(@a)", "$v"),
        ("xs:integer(@a)", "xs:integer(@o)", "$v"),
        ("k", "k", "$v"),
        ("k/xs:integer(.)", "xs:integer(@b)", "$v"),
        ("xs:integer(@b)", "k/xs:integer(.)", "($v, $v + 7)"),
        ("xs:integer(@q)", "xs:integer(@b)", "$v"),
        ("xs:integer(@b)", "@q", "$v"),
        ("xs:integer(@a)", "xs:integer(@b)", "()"),
        ("xs:integer(@a)", "xs:integer(@b)", "number('x')"),
        ("@s", "xs:integer(@b)", "($v, 'k')[. instance of xs:string]"),
    ];
    for (low, high, value) in pairs {
        for (one, other) in operators {
            let both = format!("{low} {one} {value} and {high} {other} {value}");
            let in_loop = format!("$x/({low}) {one} {value} and {value} < $x/({high}) and $x/k");
            for query in [
                format!("string-join(for $v in 0 to 55 return local:i($g/r/x[{both}]), '|')"),
                format!("string-join(for $v in 0 to 55 return local:i($xs[{both}]), '|')"),
                format!(
                    "string-join(for $v in 0 to 55 return local:i($g/r/x[{low} {one} {value}][k][{high} {other} {value}]), '|')"
                ),
                format!(
                    "string-join(for $v in 0 to 55 return local:i($xs[{low} {one} {value}][{high} {other} {value}]), '|')"
                ),
                format!("string-join(for $v in 0 to 55, $x in $g/r/x where {in_loop} return $x/@i, ' ')"),
                format!("string-join(for $v in 0 to 55, $x in $xs where {in_loop} order by $x/@s return $x/@i, ' ')"),
                format!("for $v in 0 to 55 for $x at $p in $g/r/x where {in_loop} return $p"),
                format!("for $v in 0 to 55 return some $x in $xs satisfies ({in_loop})"),
                format!(
                    "string-join(for $v in 0 to 55 return $xs[@a = string($v)]/(for $x in ../x where $x/({low}) <= number(@a) \
                         and $x/({high}) > number(@a) return $x/@i), ' ')"
                ),
            ] {
                same(&format!("{RANGES} {query}"));
            }
        }
    }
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
fn steps(query: &str, n: u64, max_steps: u64) -> Result<String, nimloth_xdm::Error> {
    let query = Query::parse(&format!("declare variable $n := {n}; {query}")).unwrap();
    Execution::new(&query).limits(EvaluationLimits::default().max_steps(max_steps)).run()?.serialize()
}

#[test]
fn work_grows_with_the_input() {
    // With every pair, these would be at least 16,000,000 steps.
    for query in [
        "let $v := (1 to $n) ! string(.) return count((1 to $n) ! string(.)[. = $v])",
        "let $v := (1 to $n) ! string(.) return count((1 to $n)[some $x in $v satisfies $x = string(current-date()[1])])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a ! (let $i := @i return $d/a[@i eq $i]))",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a for $b at $p in $d/a where $b/@i = $a/@i return $p)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r>, $s := $d/a return count(for $a in $s for $b at $p in $s where $b/@i = $a/@i order by $p return $p)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a[some $b in $d/a satisfies $b/@i = @i])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a[some $b in ../a satisfies ($b/@i = @i and not($b/c))])",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count($d/a/(for $b in ../a where $b/@i = @i return $b))",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a as element() in $d/a, $b as element(a) in $d/a where $b/@i = $a/@i order by $b/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a for $b allowing empty in $d/a where $b/@i = $a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <g><a i='{.}'/></g>}</r> return count(for $a in $d/g, $b in $d/g/a where $b/@i = $a/a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <g><a i='{.}'/></g>}</r> return count(for $a in $d/g, $b in $d/g/a where $b/@i = $a/a/@i order by $b/@i return $b)",
        "let $d := <r>{(1 to $n) ! <g><a i='{.}'/></g>}</r> return count($d/g[let $i := a/@i return exists($d/g/a[@i = $i])])",
        "let $d := <r>{(1 to $n) ! <g><a i='{.}'/></g>}</r> return count($d/g ! (let $i := a/@i return $d/g/a[@i = $i]/..))",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i order by $b/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a, $b in $d/a where $b/@i = $a/@i and $a/@i > 5 group by $k := $b/@i return $k)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r> return count(for $a in $d/a for $b in $d/a let $c := $b/@i where $a/@i = $b/@i return $c)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r>, $s := $d/a return count(for $a in $s, $b in $s where $b/@i = $a/@i return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}'/>}</r>, $s := $d/a return count(for $a in $s return $s[@i = $a/@i])",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count(for $a in $d/a, $b in $d/a where xs:integer($b/@i) = xs:integer($a/@i) return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count($d/a ! (let $i := number(@i) return $d/a[number(@i) eq $i]))",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count(for $a in $d/a, $b in $d/a where number($b/@i) <= number($a/@i) and number($b/@j) > number($a/@i) return $b)",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r>, $s := $d/a return count($s ! (let $i := xs:integer(@i) return $s[xs:integer(@i) le $i][xs:integer(@j) gt $i]))",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count($d/a[some $b in ../a satisfies (number($b/@i) <= number(@i) and number($b/@j) > number(@i))])",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count($d/a[let $i := number(@i) return exists($d/a[number(@i) > $i])])",
        "let $d := <r>{(1 to $n) ! <a i='{.}' j='{. + 1}'/>}</r> return count($d/a ! (let $i := number(@i) return (for $b in $d/a where number($b/@i) >= $i return $b)[1]))",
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

/// Forms of joins and of conditions that are the same for every item.
const FORMS: &[&str] = &[
    "for $o in $d/r/o, $k in $d/r/k let $id := $k/@id where $id = $o/@c return string($k/@f)",
    "for $o in $d/r/o for $k in $d/r/k let $id := xs:integer($k/@id), $c := xs:integer($o/@c) where $id = $c return $id",
    "for $o in $d/r/o let $x := number($o/@d) for $k in $d/r/k let $f := number($k/@f), $t := $f + 1
       where $f <= $x and $x < $t return $f",
    "for $o in $d/r/o, $k in $d/r/k where $k/@id = $o/@c or $k/z = $o/@d return string($k/@id)",
    "for $o in $d/r/o where some $k in $d/r/k satisfies ($k/@id = $o/@c or $k/z = 'q') return string($o/@c)",
    "for $o in $d/r/o return every $k in $d/r/k satisfies not($k/@id = $o/@c)",
    "for $o in $d/r/o, $k in $d/r/k where concat($k/@id, '|', $k/z) = concat($o/@c, '|', $o/@c) return string($k/@id)",
    "for $o in $d/r/o, $k in $d/r/k where 'x' || $k/z[1] = 'x' || $o/@c return string($k/@id)",
    "for $o in $d/r/o, $k in $d/r/k where $k/@id/string() = $o/@c/string() return string($k/@id)",
    "for $o in $d/r/o return $d/r/k[z/number() = $o/@c/number()]/string(@id)",
    "for $o in $d/r/o return $d/r/k/@id[. = $o/@c]/string()",
    "for $o in $d/r/o return $d/r/k[@id = $o/@c][1]/string(@id)",
    "for $o in $d/r/o return ($d/r/k)[@id = $o/@c]/string(@id)",
    "for $o in $d/r/o return ($d/r/k/z)[. = $o/@c]/string()",
    "for $o in $d/r/o, $k in ($d/r/k | $d/r/none) where $k/@id = $o/@c return string($k/@id)",
    "for $o in $d/r/o, $k in ($d/r/k, $d/r/none) where $k/@id = $o/@c return string($k/@id)",
    "let $ids := distinct-values($d/r/k/@id) for $o in $d/r/o, $i in $ids where $i = $o/@c return $i",
    "let $ids := $d/r/k/@id/xs:integer(.) for $o in $d/r/o return $ids[. = xs:integer($o/@c)]",
    "$d/r/o[@c = $d/r/k/@id]/string(@c)",
    "$d/r/o[@c = max($d/r/k/xs:integer(@id))]/string(@c)",
    "$d/r/k[@f > avg($d/r/k/@f) * 1.2]/string(@id)",
    "$d/r/k[@id eq min($d/r/o/@c) || '']/string(@id)",
];

fn form(body: &str, items: u32) -> String {
    format!(
        "declare function local:key($k) {{ string($k/@id) }};
         declare variable $yes := exists((1, 2));
         declare variable $d := document {{ <r>{{
           for $i in 1 to {items} return (<o c='{{$i * 7919 mod {items}}}' d='{{$i}}'/>,
             <k id='{{$i}}' f='{{$i}}'><z>{{$i}}</z><n>x{{$i}}</n></k>)
         }}</r> }};
         {body}"
    )
}

#[test]
fn forms_of_joins() {
    for body in FORMS {
        let found = run(&form(body, 60)).unwrap_or_else(|e| panic!("{body}: {e}"));
        let plain = run(&format!("{PLAIN} {}", form(body, 60))).unwrap();
        assert_eq!(found, plain, "{body}");
        // The work is proportional to the input, not to its square.
        let query = Query::parse(&form(&format!("count(({body}))"), 4000)).unwrap();
        let limits = EvaluationLimits::default().max_steps(2_500_000);
        Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

#[test]
fn positions_behind_keys() {
    for body in [
        "for $o in $d/r/o return $d/r/*[@id = $o/@c][1]/string(@id)",
        "for $o in $d/r/o return $d/r/*[@id = $o/@c][2]/string(@id)",
        "for $o in $d/r/o return $d/r/*[1][@id = $o/@c]/string(@id)",
        "for $o in $d/r/o return $d//*[. = $o/@c][1]/name()",
        "for $o in $d/r/o return $d//*[. = $o/@c][last()]/name()",
        "for $o in $d/r/o return $d//(z | n)[. = $o/@c][last()]/name()",
        "for $o in $d/r/o return ($d/r/k)[@id = $o/@c and position() < 9]/string(@id)",
        "for $o in $d/r/o return ($d//*)[. = $o/@c and last() > 3]/name()",
        "for $o in $d/r/o return ($d/r/k)[@id = $o/@c][@f > 5]/string(@id)",
        "for $o at $p in $d/r/o, $k at $q in ($d/r/k, $d/r/o) where $k/@id = $o/@c return $p * $q",
        "for $o in $d/r/o, $k in $d/r/k except $d/r/k[3] where $k/@id = $o/@c return string($k/@id)",
        "for $o in $d/r/o, $k in $d/r/* intersect $d/r/k where $k/@id = $o/@c return string($k/@id)",
    ] {
        let found = run(&form(body, 60)).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert_eq!(found, run(&format!("{PLAIN} {}", form(body, 60))).unwrap(), "{body}");
    }
}

/// What is kept belongs to one document, and to one value of a variable.
#[test]
fn kept_values() {
    let documents =
        "let $ds := for $n in 1 to 5 return document { <r>{ for $i in 1 to 30 return <a n='{$i * $n}'/> }</r> }";
    for (body, expected) in [
        (
            "for $d in $ds, $t in 1 to 3 return string($d/r/a[@n = max($d/r/a/xs:integer(@n))]/@n)",
            [30, 60, 90, 120, 150],
        ),
        ("for $d in $ds, $t in 1 to 3 return string($d/r/a[@n = max(/r/a/xs:integer(@n))]/@n)", [30, 60, 90, 120, 150]),
        ("for $d in $ds, $t in 1 to 3 return count($d/r/a[@n > avg($d/r/a/@n)])", [15; 5]),
    ] {
        let expected: Vec<String> = expected.iter().flat_map(|n| vec![n.to_string(); 3]).collect();
        assert_eq!(run(&format!("{documents} {body}")).unwrap(), expected.join(" "), "{body}");
    }
}

/// Keys and values are computed where the plain evaluation would not get to them. Functions of
/// the program there could call the same expression again without end, or take long.
#[test]
fn guards_of_indexes() {
    let items = "declare variable $s := for $i in 1 to 20 return <a n='{$i}'/>;";
    for (body, expected) in [
        (
            "declare function local:g($a) as xs:integer { let $n := xs:integer($a/@n) return
               if ($n <= 1) then 0 else count($s[xs:integer(@n) < 5 and xs:integer(@n) < $n and local:g(.) = $n mod 2]) };
             for $a in $s return local:g($a)",
            "0 1 1 1 3 1 3 1 3 1 3 1 3 1 3 1 3 1 3 1",
        ),
        (
            "declare function local:f($n) { count(for $x in $s where $n > 0 let $c := local:f($n - 1)
               where $x/@n = $c return $x) };
             for $i in (0, 0, 0, 0, 1) return local:f($i)",
            "0 0 0 0 0",
        ),
        (
            "declare function local:f($n) { count(for $x in $s where $n > 0 where $x/@n/number() = local:f($n - 1)
               return $x) };
             for $i in (0, 0, 0, 0, 1) return local:f($i)",
            "0 0 0 0 0",
        ),
        (
            "declare function local:f($n) { count($s[$n > 0 and @n = local:f($n - 1)]) };
             for $i in (0, 0, 0, 0, 1) return local:f($i)",
            "0 0 0 0 0",
        ),
    ] {
        assert_eq!(run(&format!("{items} {body}")).unwrap_or_else(|e| panic!("{body}: {e}")), expected, "{body}");
    }
    // A key that takes long is not computed for all items where the first ones decide.
    let slow = "declare variable $s := for $i in 1 to 20000 return <a n='{$i}'/>;
        declare function local:slow($a) { sum(for $i in 1 to 1000 return $i * 0) + xs:integer($a/@n) };
        for $i in 1 to 5 return (some $x in $s satisfies local:slow($x) = $i)";
    let query = Query::parse(slow).unwrap();
    let limits = EvaluationLimits::default().max_steps(1_000_000);
    Execution::new(&query).limits(limits).run().unwrap();
}

#[test]
fn nodes_beside_others() {
    for axis in ["preceding-sibling", "following-sibling", "preceding", "following"] {
        for test in ["a", "b", "*", "node()", "c"] {
            for nodes in ["$d//a", "$d/r/b", "$d//c", "$d//text()", "$d//@i", "($d, $d//a)"] {
                let beside = format!("{axis}::{test}");
                same(&format!("local:all({nodes}[@i = {beside}/@i])"));
                same(&format!("local:all({nodes}[{beside}/(@i, c) = (@i, c)])"));
                same(&format!("local:all({nodes}[not(string(@i) = {beside}/@i/string())])"));
                same(&format!("{nodes} ! (let $i := string(@i) return local:all({beside}[@i = $i]))"));
                same(&format!("{nodes} ! (let $i := @i return local:all({beside}[@i = $i][2]))"));
                same(&format!("{nodes} ! (let $i := @i return local:all({beside}[@i = $i][last()]))"));
                same(&format!("{nodes} ! (let $i := @i return exists({beside}[@i = $i]))"));
                let plain = format!("{nodes} ! sum(for $n in {beside} return 1)");
                assert_eq!(same(&format!("{nodes} ! count({beside})")), same(&plain), "{nodes} {beside}");
            }
        }
    }
    assert_eq!(same("count($d/r/a[@i = preceding-sibling::a/@i])"), "23");
    // Ancestors are not on the axis `preceding`.
    assert_eq!(same("count($d//a/a[@j = preceding::a/@j])"), "0");
    // Without other nodes there is nothing to compare with, and errors stay errors.
    assert_eq!(same("$d/r[@i = preceding-sibling::*/@i]"), "");
    assert_eq!(same("$d//a[xs:date(@i) = preceding-sibling::a/@i]"), "FORG0001");
    assert_eq!(same("(1 to 20)[. = preceding-sibling::a]"), "XPTY0020");
}

#[test]
fn positions_places_and_paths() {
    for nodes in ["$d/r/a", "$d//a", "$d/descendant::c", "($d//a)", "$d/r/*"] {
        for position in ["$i", "position() = $i", "$i = position()", "position() eq $i", "xs:double($i)"] {
            same(&format!("for $i in (0 to 90, 30) return local:all({nodes}[{position}])"));
        }
        same(&format!("for $i in (20, 20.0, 20.5, 2e1, xs:double('NaN'), -1) return local:all({nodes}[$i])"));
        same(&format!("for $i in 1 to 60 return local:all({nodes}[$i][c = '2'])"));
    }
    // Other values of the variable are conditions.
    assert_eq!(same("for $i in ('x', '', true(), false(), ()) return count($d/r/a[$i])"), "40 0 40 0");
    assert_eq!(same("for $i in (1 to 20) return count($d/r/a[position() = ($i, $i + 1)])").len(), 39);

    let data = "let $s := ($d//@i, 5, 7.0, 'x', true(), xs:date('2000-01-01'))";
    for wanted in ["5", "7", "7e0", "'5'", "xs:untypedAtomic('7')", "'x'", "true()", "xs:anyURI('x')", "2.5", "'no'"] {
        let plain = format!(
            "{data} for $n in 1 to 4, $v at $p in $s return if (exists(index-of($v, {wanted}))) then $p else ()"
        );
        assert_eq!(same(&format!("{data} for $n in 1 to 4 return index-of($s, {wanted})")), same(&plain), "{wanted}");
    }
    assert_eq!(
        same("let $s := (1 to 20, xs:double('NaN')) return (1 to 4) ! count(index-of($s, xs:double('NaN')))"),
        "0 0 0 0"
    );
    assert_eq!(same("let $s := 1 to 20 return (1, 2, 3) ! index-of($s, ())"), "XPTY0004");

    let paths = same("$d//node() ! path()");
    assert!(
        paths.starts_with("/Q{}r[1] /Q{}r[1]/Q{}a[1] /Q{}r[1]/Q{}a[1]/Q{}c[1] /Q{}r[1]/Q{}a[1]/Q{}c[1]/text()[1]"),
        "{paths}"
    );
    assert!(paths.ends_with("/Q{}r[1]/Q{}b[40]"), "{paths}");
    let mixed = "let $e := <e>{(1 to 30) ! (comment { . }, processing-instruction p { . }, processing-instruction q { . }, 't', <x/>)}</e>";
    assert_eq!(
        same(&format!("{mixed} return ($e/node() ! path())[position() > 145]")),
        "Q{http://www.w3.org/2005/xpath-functions}root()/comment()[30] Q{http://www.w3.org/2005/xpath-functions}root()/processing-instruction(p)[30] Q{http://www.w3.org/2005/xpath-functions}root()/processing-instruction(q)[30] Q{http://www.w3.org/2005/xpath-functions}root()/text()[30] Q{http://www.w3.org/2005/xpath-functions}root()/Q{}x[30]"
    );
}

#[test]
fn growing_sequences() {
    assert_eq!(
        same(
            "let $s := fold-left(1 to 500, (), function($a, $i) { ($a, $i) }) return (count($s), sum($s), $s[77], deep-equal($s, 1 to 500))"
        ),
        "500 125250 77 true"
    );
    assert_eq!(
        same(
            "let $s := fold-left(1 to 500, (), function($a, $i) { ($i, $a) }) return (count($s), $s[1], $s[500], head(tail($s)))"
        ),
        "500 500 1 499"
    );
    // Parts that are used again do not change.
    let shared = "fold-left(1 to 300, [()], function($a, $i) { array:append($a, ($a(array:size($a)), $i)) })";
    assert_eq!(
        same(&format!("let $a := {shared} return ($a(100)[last()], count($a(300)), sum($a(200)), $a(301)[150])")),
        "99 299 19900 150"
    );
    assert_eq!(
        same("declare function local:f($n) { if ($n = 0) then () else (local:f($n - 1), $n) }; sum(local:f(120))"),
        "7260"
    );
    assert_eq!(
        same(
            "declare function local:f($a as xs:integer*, $n) as xs:integer* { if ($n = 0) then $a else local:f(($a, $n), $n - 1) }; count(local:f((), 400))"
        ),
        "400"
    );
}

#[test]
fn work_beside_others_grows_with_the_input() {
    let data = "declare variable $r := document { <r>{ for $i in 1 to 4000 return <o id='{$i}' g='{$i mod 50}'><c/></o> }</r> };";
    for (query, expected) in [
        ("count($r/r/o[not(@g = preceding-sibling::o/@g)])", "50"),
        ("count($r/r/o[following-sibling::o/@g = @g])", "3950"),
        ("sum($r/r/o/count(preceding::c))", "7998000"),
        ("sum($r/r/o/count(following::c))", "7998000"),
        ("sum($r/r/o/count(following-sibling::o))", "7998000"),
        ("sum(for $i in 1 to 4000 return xs:integer($r/r/o[$i]/@id))", "8002000"),
        ("sum(for $i in 1 to 4000 return xs:integer($r/r/o[position() = $i]/@id))", "8002000"),
        ("sum($r/r/o ! index-of($r/r/o/@id, @g))", "98000"),
        ("count($r//c ! path())", "4000"),
    ] {
        let limits = EvaluationLimits::default().max_steps(1_000_000);
        let compiled = Query::builder().compile(&format!("{data} {query}")).unwrap();
        let outcome = Execution::new(&compiled).limits(limits).run().unwrap_or_else(|e| panic!("{query}: {e}"));
        let value = outcome.value().iter().map(|i| i.string_value().unwrap().to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(value, expected, "{query}");
    }
}

/// Modules with many declarations: neither the time nor the memory grows with their square.
#[test]
fn many_declarations() {
    let start = std::time::Instant::now();
    let many = |declare: &dyn Fn(usize) -> String| (0..6_000).map(declare).collect::<String>();
    let functions = many(&|i| format!("declare function local:f{i}($x) {{ $x + {i} }};\n"));
    assert_eq!(run(&format!("{functions} local:f5999(1)")).unwrap(), "6000");
    let variables = many(&|i| format!("declare variable $v{i} := {i};\n"));
    assert_eq!(run(&format!("{variables} $v5999")).unwrap(), "5999");
    let namespaces = many(&|i| format!("declare namespace p{i} = 'u{i}';\n"));
    assert_eq!(run(&format!("{namespaces} namespace-uri-from-QName(xs:QName('p7:a'))")).unwrap(), "u7");
    for (head, again, code) in [
        (&functions, "declare function local:f7($y) { 1 };", "XQST0034"),
        (&variables, "declare variable $v7 := 1;", "XQST0049"),
        (&namespaces, "declare namespace p7 = 'x';", "XQST0033"),
    ] {
        assert!(run(&format!("{head}{again} 1")).unwrap_err().is(code), "{code}");
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// Of a predicate that asks for nodes, the first one is enough, whatever axes lead there.
#[test]
fn predicates_that_ask_for_nodes() {
    let data = |n: u64| {
        format!(
            "declare variable $d := document {{ <a>{{ (1 to {n}) ! <b i='{{.}}'><c/></b> }}</a> }}; declare variable $b := $d/a/b;"
        )
    };
    for (predicate, all) in [
        ("following-sibling::b", "1999"),
        ("preceding-sibling::b", "1999"),
        ("preceding::b", "1999"),
        ("following::c", "1999"),
        ("../b", "2000"),
        ("ancestor::a/b", "2000"),
        ("following-sibling::b/c", "1999"),
        ("./following-sibling::b/c", "1999"),
        ("../../a/b", "2000"),
        ("following-sibling::b[c]/@i", "1999"),
    ] {
        for path in ["$d/a/b[P]", "$b[P]", "$d//b[P]", "for $x in $b[P] return $x", "$b[@i][P]"] {
            let path = path.replace('P', predicate);
            let query = |n| format!("{} string(count(({path})/@i))", data(n));
            assert_eq!(steps(&query(2_000), 2_000, 400_000).unwrap(), all, "{path}");
        }
    }
    // The values are those of the whole evaluation.
    let small = "declare variable $d := <a><b/><c><b/><b><c/></b>t</c><b x='1'><c><c/></c></b></a>;";
    let axes =
        ["", "../", "../../", "self::b/", "following-sibling::*/", "ancestor::*/", "preceding::*/", "descendant::*/"];
    for first in axes {
        for next in ["b", "c", "c//c", "*/c", "@x", "following-sibling::c", "ancestor::c", "b/..", "c[1]", "*[2]"] {
            let predicate = format!("{first}{next}");
            let found = |p: &str| {
                run(&format!("{small} string-join($d/descendant-or-self::node()[{p}]/count(preceding::node()), ' ')"))
            };
            assert_eq!(found(&predicate).unwrap(), found(&format!("count({predicate}) > 0")).unwrap(), "{predicate}");
        }
    }
    // Numbers are still positions, and what is no node an error or a value.
    assert_eq!(
        run(&format!("{small} count($d//b[1]), count($d//b[count(c)]), count(($d//b)[last()])")).unwrap(),
        "2 0 1"
    );
    assert_eq!(run(&format!("{small} count($d//b[c/2]), count($d//b[c/string()])")).unwrap(), "2 0");
}

/// XPath 3.1 §3.3.1.1: a path gives nodes in the order of the document, and each of them once, also as a key.
#[test]
fn sequences_behind_the_variable_of_a_join() {
    let documents = "declare variable $d := document { <r>{ for $i in 1 to 60 return
        <a><b>{$i mod 3}</b><c>{$i mod 5}</c></a> }</r> }; ";
    let found = |query: &str| run(&format!("{documents}{query}")).unwrap_or_else(|e| panic!("{query}: {e}"));
    for (condition, values, expected) in [
        ("count($x/(b, b)) = $y", "1, 2", "60 0"),
        ("count($x/(b, b)) = $y", "2, 1", "0 60"),
        ("$x/(b, b) eq $y", "'0', '1'", "20 20"),
        ("string-join($x/(c, b)) = $y", "'01', '10'", "4 4"),
        ("$x/(b, b)/string-length(.) = $y", "1", "60"),
        ("count($x/(b, .)) = $y", "1, 2", "0 60"),
        ("count($x/(b ! (., .))) = $y", "1, 2", "60 0"),
        ("count($x ! (b, b)) = $y", "1, 2", "0 60"),
        ("count($x/(if (true()) then (b, b) else ())) = $y", "1, 2", "60 0"),
    ] {
        let join = format!("for $y in ({values}) return count(for $x in $d/r/a where {condition} return $x)");
        assert_eq!(found(&join), expected, "{condition}");
        // An index comes into being when the same is asked for several times.
        let some = |values: &str| {
            format!("string-join(for $y in ({values}) return string(some $x in $d/r/a satisfies {condition}), ' ')")
        };
        let once: Vec<String> = values.split(", ").map(|value| found(&some(value))).collect();
        let (many, all) = ([values; 8].join(", "), vec![once.join(" "); 8].join(" "));
        assert_eq!(found(&some(&many)), all, "{condition}");
    }
}

/// What every turn of a loop needs, however it is written: the first form is kept or looked up, the second
/// one is not. The work of the first does not grow with the square of the input.
#[test]
fn values_that_every_turn_needs() {
    for (body, plain) in [
        ("for $o in $d/r/o return $o/count(//o)", "for $o in $d/r/o return $o/count((//o, ()))"),
        ("for $o in $d/r/o return count($d//k)", "for $o in $d/r/o return count(($d//k, ()))"),
        ("for $o in $d/r/o return $o/count(../o)", "for $o in $d/r/o return $o/count((../o, ()))"),
        ("$d//z/count(../../k/z)", "$d//z/count((../../k/z, ()))"),
        ("$d//z/sum(ancestor::r//@f)", "$d//z/sum((ancestor::r//@f, ()))"),
        ("$d//z/avg(ancestor::*[2]/k/@f)", "$d//z/avg((ancestor::*[2]/k/@f, ()))"),
        ("for $o in $d/r/o return $o/sum(../k/@id)", "for $o in $d/r/o return $o/sum((../k/@id, ()))"),
        ("for $o in $d/r/o return $o/max(../../r/k/@f)", "for $o in $d/r/o return $o/max((../../r/k/@f, ()))"),
        ("for $o in $d//(o | z) return $o/count(../*)", "for $o in $d//(o | z) return $o/count((../*, ()))"),
        ("let $s := $d/r/k for $o in $d/r/o return avg($s/@f)", "for $o in $d/r/o return avg(($d/r/k/@f, ()))"),
        (
            "let $s := $d/r/k for $o in $d/r/o return count($s[@f > 9]/z)",
            "for $o in $d/r/o return count(($d/r/k[@f > 9]/z, ()))",
        ),
        (
            "let $s := $d/r/k/xs:integer(@f) return $s[. eq max($s)]",
            "let $s := $d/r/k/xs:integer(@f) return $s[. eq max(($s, ()))]",
        ),
        (
            "for $o in $d/r/o return count($o/preceding-sibling::*)",
            "for $o in $d/r/o return count(($o/preceding-sibling::*, ()))",
        ),
        (
            "for $o in $d/r/o return count($o/following-sibling::k)",
            "for $o in $d/r/o return count(($o/following-sibling::k, ()))",
        ),
        ("for $o in $d//z return count($o/preceding::n)", "for $o in $d//z return count(($o/preceding::n, ()))"),
        ("for $i in 1 to count($d//k) return string(($d//k)[$i]/@id)", "$d//k/string(@id)"),
        ("for $i in 1 to count($d//k) return string(($d//k)[$i + 1]/@id)", "($d//k/string(@id)[. != '1'], '')"),
        ("let $s := $d//k for $i in 1 to count($s) return string($s[@f > 0][$i]/@id)", "$d//k/string(@id)"),
        (
            "let $s := $d//k for $i in 1 to count($s) - 1 return $s[position() = ($i, $i + 1)][2]/string(@id)",
            "$d//k[position() > 1]/string(@id)",
        ),
        (
            "let $s := $d//k for $i in 1 to count($s) return exists($s[position() > $i])",
            "$d//k ! (position() < last())",
        ),
        (
            "let $s := $d//k for $i in 1 to count($s) return string($s[position() >= $i][position() <= 2][1]/@id)",
            "$d//k/string(@id)",
        ),
        ("for $i in 1 to 20 return string($d/r/k[position() > $i][1]/@id)", "(2 to 21) ! string()"),
        ("$d//k/@id = $d//o/string(@d)", "true()"),
        ("$d//k/@id/concat('y', .) = $d//o/string(@d)", "false()"),
    ] {
        let found = run(&form(body, 60)).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert_eq!(found, run(&form(plain, 60)).unwrap(), "{body}");
        let query = Query::parse(&form(&format!("count(({body}))"), 4000)).unwrap();
        let limits = EvaluationLimits::default().max_steps(1_500_000);
        Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

/// Values in maps and arrays are not gone through when they are stored or found.
#[test]
fn long_values_in_maps() {
    let groups = "fold-left(1 to N, map {}, function($m, $i) { map:put($m, $i mod 3, ($m($i mod 3), $i)) })";
    let programs = [
        (format!("let $m := {groups} return (map:keys($m) ! count($m(.)), $m(1)[last()], $m?2[1])"), "34 33 33 100 2"),
        (
            "let $a := fold-left(1 to N, [()], function($a, $i) { array:put($a, 1, ($a(1), $i)) }) return $a?1[last()]"
                .to_owned(),
            "100",
        ),
        ("let $m := map { 'k': 1 to N } return sum(for $i in 1 to N return $m?k[$i])".to_owned(), "5050"),
        ("let $m := map { 'k': 1 to N } return sum(for $i in 1 to N return $m?('k')[$i])".to_owned(), "5050"),
        ("let $m := map { 7: 1 to N } return sum(for $i in 1 to N return $m?7[$i])".to_owned(), "5050"),
        ("let $a := [0, 1 to N] return sum(for $i in 1 to N return $a?2[$i])".to_owned(), "5050"),
        ("let $a := [0, 1 to N] return sum(for $i in 1 to N return $a?(xs:untypedAtomic('2'))[$i])".to_owned(), "5050"),
        ("count((1 to N) ! map:entry('k', $s)) + count($s)".to_owned(), "200"),
    ];
    let prolog = |n: &str| {
        format!(
            "declare namespace array = 'http://www.w3.org/2005/xpath-functions/array'; declare variable $s := 1 to {n};"
        )
    };
    for (program, expected) in programs {
        assert_eq!(run(&(prolog("100") + &program.replace('N', "100"))).unwrap(), expected, "{program}");
    }
    // Looking up is as strict and as empty as before.
    for (program, expected) in [
        ("count(map { 'a': () }?a)", "0"),
        ("count(map { 'a': 1 }?b)", "0"),
        ("map { 'a': (1, 2) }?('a', 'a')", "1 2 1 2"),
        ("(map { 'a': 1 }, map { 'a': 2 })?a", "1 2"),
        ("[(), (1, 2)]?2", "1 2"),
    ] {
        assert_eq!(run(program).unwrap(), expected, "{program}");
    }
    for (program, code) in [
        ("[1]?2", "FOAY0001"),
        ("[1]?a", "XPTY0004"),
        ("[1]?('a')", "XPTY0004"),
        ("[1]?(0)", "FOAY0001"),
        ("(1)?a", "XPTY0004"),
        ("map { 'a': 1 }?(map {})", "FOTY0013"),
    ] {
        assert!(run(program).unwrap_err().is(code), "{program}");
    }
}

/// The first items of a value that could be kept are enough where no others are needed: neither the work for the
/// others nor their errors count, however often it is evaluated.
#[test]
fn first_items_of_values_that_could_be_kept() {
    // The last item cannot be compared.
    let items = "declare variable $s := ((1 to 300) ! string(), 4); declare variable $t := true();
        declare variable $big := (1 to 1000000) ! 7; ";
    for (body, expected) in [
        ("for $i in 1 to 3 return head($s[. != '1'][$i])", "2 3 4".to_owned()),
        ("sum(for $i in 1 to 2000 return xs:integer(head($s[. != '1'][$i mod 9 + 1])))", "11995".to_owned()),
        ("count(for $i in 1 to 2000 return head($s[. != '1'][$t]))", "2000".to_owned()),
        ("count(for $i in 1 to 2000 return $s[. != '1'][position() > $i mod 9][1])", "2000".to_owned()),
        ("(for $i in 1 to 2000 return exists($s[. != '1'][position() > $i mod 9]))[2000]", "true".to_owned()),
        (
            "(for $i in 1 to 2000 return exists($s[. != '1'][position() > $i mod 9 and position() < 200]))[9]",
            "true".to_owned(),
        ),
    ] {
        let found = run(&format!("{items} {body}")).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert_eq!(found, expected, "{body}");
    }
    // The error is still there where the last item is needed, also after that.
    for body in [
        "count($s[. != '1'][$t])",
        "(for $i in 1 to 2000 return head($s[. != '1'][$i mod 9 + 1])), count($s[. != '1'])",
        "for $i in 1 to 3 return $s[. != '1'][300 + $i]",
        "for $i in 1 to 3 return count($s[. != '1'][position() > $i])",
    ] {
        assert!(run(&format!("{items} {body}")).unwrap_err().is("XPTY0004"), "{body}");
        let caught = format!("for $j in 1 to 3 return try {{ {body} }} catch * {{ 'caught' }}");
        assert_eq!(run(&format!("{items} {caught}")).unwrap(), "caught caught caught", "{body}");
    }
    let steps = |body: &str| {
        let query = Query::parse(&format!("{items} {body}")).unwrap();
        let limits = EvaluationLimits::default().max_steps(5_000_000);
        let all = Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
        all.steps()
    };
    let least = steps("count($big)");
    for body in [
        "for $i in 1 to 5 return $big[. = 7][$i]",
        "for $i in 1 to 5 return $big[. = 7][$i + 1]",
        "for $i in 1 to 5 return $big[. = 7][position() > $i][1]",
        "for $i in 1 to 5 return exists($big[. = 7][position() > $i])",
    ] {
        let more = steps(body) - least;
        assert!(more < 1_000, "{body}: {more}");
    }
}

/// Lookups that select a place among the nodes that they find, that compare something of a parent, or that are in maps
/// and arrays: each takes about the same time however much there is to search. What is in `#(` and `)#` is hidden in a
/// function for the comparison, and an empty sequence is added to what is in `~(` and `)~`.
#[test]
fn lookups_of_places_parents_and_entries() {
    let prolog = "declare namespace map = 'http://www.w3.org/2005/xpath-functions/map'; \
        declare function local:hidden($c) { boolean($c) }; \
        let $d := document { <r>{ for $i in 1 to N return <g id='{$i}' k='{$i idiv 4}' l='{$i mod 3}'><x id='{$i}'/>\
            <x id='{$i + 1}' b=''/><h><x id='{$i}'/></h></g> }</r> }, \
        $rows := (1 to N) ! map { 'id': ., 'k': . idiv 4, 'name': 'n' || ., 'in': map { 'id': . + 1 } }, \
        $m := map { 'rows': array { $rows }, 'list': $rows }, $a := array { $rows }, $five := string($rows[5]?id) return ";
    for body in [
        "for $g in $d//g return $d//x[#(@id = $g/@id)#][1]/../concat(name(), @id)",
        "for $g in $d//g return $d//x[#(@id = $g/@id)#][last()]/concat(name(..), ../@id)",
        "for $g in $d//g return $d/r/g[#(@k = $g/@k)#][2]/@id/string()",
        "for $g in $d//g return $d//x[#(@id = $g/@id)#][@b]/../@id/string()",
        "for $g in $d//g return $d//x[@id][#(@id = $g/@id)#][position() = last()]/string(@id)",
        "for $g in $d//g return $d//x/@id[#(. = $g/@id)#][1]/name(..)",
        "for $g in $d//g return string($d//g[@l = '1'][#(@k = $g/@k)#][1]/@id)",
        "for $g in $d//g return count($d//x[#(@id = $g/@id)#][position() < 3])",
        "for $g in $d//g return count($d//x[#(../@id = $g/@id)#])",
        "for $g in $d//g return $d//x[#(ancestor::g/@id = $g/@id)#]/@id/string()",
        "for $g in $d//g return $d//x[#(parent::g/@id eq $g/@id)#][last()]/@id/string()",
        "for $g in $d//g, $x in $d//x where #($x/../@id = $g/@id)# return string($x/@id)",
        "for $g in $d//g return $rows[#(?id = xs:integer($g/@id))#]?name",
        "for $g in $d//g return $m?rows?*[#(?id = xs:integer($g/@id))#]?name",
        "for $g in $d//g return $a?*[#(?in?id = xs:integer($g/@id))#][1]?name",
        "for $x in $m?rows?*, $y in $m?list where #($x?id = $y?in?id)# return $y?name",
        "for $x in $rows, $y in $rows where #(map:get($y, 'k') eq $x?id)# return $y?name",
        "for $x in $rows where some $y in $m?rows?* satisfies #($y?k = $x?id)# return $x?name",
        "for $x in $rows return $x?id idiv max(~($m?rows?*?id)~)",
        "for $x in $rows return count(~($rows?k)~) - count(~($a?*?in?id)~)",
        "for $g in $d//g return count(~($g/../g)~)",
        // Values that depend on a parent do not take the place of others, nor do steps from ever new nodes.
        "$d//x[../@l = '0'][#(@id = max(~($d//x/@id/number())~))#]/@id/string()",
        "$d//x/(count(~(../x/@id)~) + count(~(../h/x)~) + sum(~(//g/@l)~) + count(~(../../../r/g)~) + max(~($rows?id)~))",
        "$d//g/(count(x[#(@id = $five)#]), $d//x[#(@id = $five)#][1]/string(@id))",
    ] {
        let fast = body.replace("#(", "(").replace(")#", ")").replace("~(", "(").replace(")~", ")");
        let plain = body.replace("#(", "local:hidden(").replace(")#", ")").replace("~(", "((), ").replace(")~", ")");
        let small = |body: &str| run(&(prolog.replace('N', "60") + body)).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert!(!small(&fast).trim().is_empty(), "{body}");
        assert_eq!(small(&fast), small(&plain), "{body}");
        let query = Query::parse(&(prolog.replace('N', "4000") + &format!("count(({fast}))"))).unwrap();
        let limits = EvaluationLimits::default().max_steps(3_000_000);
        Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

/// An index for what several predicates and lookups say has the errors of the plain evaluation.
#[test]
fn errors_behind_lookups() {
    let prolog = "let $rows := ((1 to 40) ! map { 'id': ., 'k': 'a' }, map { 'id': 'x' }), $a := array { $rows }, \
        $three := $rows[3]?id, $k := $rows[1]?k return ";
    for (body, expected) in [
        // The last one is no number, which matters if it is looked at.
        ("(1 to 9) ! (try { count($rows[?id = $three]) } catch err:XPTY0004 { 'e' })", "e e e e e e e e e"),
        ("(1 to 9) ! (try { $rows[?id = $three][1]?id } catch err:XPTY0004 { 'e' })", "3 3 3 3 3 3 3 3 3"),
        ("(1 to 5) ! count($rows[?k = $k])", "40 40 40 40 40"),
        ("(1 to 5) ! count($a?*[?none = $k])", "0 0 0 0 0"),
        (
            "for $i in 1 to 5 return try { count(($rows, 5)[?id = 'x' || $i]) } catch * { local-name-from-QName($err:code) }",
            "XPTY0004 XPTY0004 XPTY0004 XPTY0004 XPTY0004",
        ),
        (
            "for $i in 1 to 5 return try { count($a?rows[?id = $i]) } catch * { local-name-from-QName($err:code) }",
            "XPTY0004 XPTY0004 XPTY0004 XPTY0004 XPTY0004",
        ),
        (
            "for $i in 1 to 5 return try { count($a?99?*[?id = $i]) } catch * { local-name-from-QName($err:code) }",
            "FOAY0001 FOAY0001 FOAY0001 FOAY0001 FOAY0001",
        ),
        (
            "for $i in 1 to 5 return try { sum($a?*?k) } catch * { local-name-from-QName($err:code) }",
            "FORG0006 FORG0006 FORG0006 FORG0006 FORG0006",
        ),
    ] {
        assert_eq!(run(&(prolog.to_owned() + body)).unwrap_or_else(|e| panic!("{body}: {e}")), expected, "{body}");
    }
}

/// Loops in which something that was calculated is needed again only after other things.
#[test]
fn work_that_is_needed_again_later() {
    let prolog = "declare function local:hidden($c) { boolean($c) }; \
        let $d := document { <r>{ for $i in 1 to 30 return <m n='{$i}'>{ for $j in 1 to N return <x id='{$j}'/> }</m>, \
            <s>{ for $i in 1 to N return (if ($i mod 10 = 1) then <h1 t='{$i mod 3}'/> else (), <h2 t='{$i mod 3}'/>, <p k='{$i}'/>) }</s> }</r> }, \
        $ids := $d/r/s/p[@k mod 2 = 0], $m := $d/r/m, $s := $d/r/s return ";
    for (body, steps) in [
        // One node after the other, and then the first again.
        ("for $i in 1 to 60, $g in $m return count($g/x[#(@id = $i)#])", 4_000_000),
        ("for $i in 1 to 60, $g in $m[position() < 13] return count($g/x[#(@id = $i)#])", 2_000_000),
        // The same nodes for each comparison.
        ("$d/r/m[1]/x[#(@id = $ids/@k)#]/@id/string()", 1_000_000),
        ("$d/r/m[1]/x[#($ids/@k = @id)#]/@id/string()", 1_000_000),
        ("for $x in $d/r/m[1]/x where #($ids/@k = $x/@id)# return string($x/@id)", 1_000_000),
        // A condition inside of a condition.
        ("for $x in $s/p return count($s/p[@k][exists(self::p[#(@k = $x/@k)#])])", 1_000_000),
        ("for $x in $s/p return count($d/r/m[1]/x[self::x[#(@id = $x/@k)#]])", 1_000_000),
        ("for $x in $s/p, $y in $d/r/m[1]/x/@id where exists($y/..[#(@id = $x/@k)#][1]) return string($y)", 1_000_000),
        // The same nodes as long as a variable is the same.
        (
            "for $v in ('0', '1', '0', '1') return count($d/r/m[1]/x[@id = $s/h2[#(@t = $v)#]/following-sibling::p[1]/@k])",
            2_000_000,
        ),
        ("let $v := '1' return sum($s/p ! count($s/h2[#(@t = $v)#]))", 1_000_000),
        ("$d/r/m[1]/x[#(@id = max(parent::m/x/@id))#]/@id/string()", 1_000_000),
        // Numbers that are not integers.
        ("let $n := $s/p ! number(@k) return count($n[#(. = $n)#])", 1_000_000),
        ("let $n := $s/p ! (xs:decimal(@k) div 8) return count($n[#(. = $n)#])", 1_000_000),
        ("let $n := $s/p ! number(@k) return sum($n ! index-of($n, .))", 1_000_000),
        // Numbers of several levels.
        (
            "$s/p/concat(count(preceding-sibling::h1), '.', count(preceding-sibling::h2), '.', count(preceding-sibling::p))",
            1_000_000,
        ),
        ("$d//(m | p)/concat(count(preceding-sibling::m), '.', count(../preceding-sibling::m))", 1_000_000),
        // Siblings with a constant.
        ("$s/p/preceding-sibling::h2[#(@t = '0')#][1]/following-sibling::p[1]/@k/string()", 3_000_000),
        ("$s/p[last()]/preceding-sibling::h1[#(@t = '1')#]/count(preceding-sibling::h2[#(@t = '2')#])", 3_000_000),
        // The next one is found without all of the others.
        ("$s/p/preceding-sibling::h2[#(@t = '0')#][1]/@t/string()", 1_000_000),
        ("$s/p/following-sibling::h2[#(@t = ('0', '7'))#][1]/@t/string()", 1_000_000),
        // The lists of a year in turn.
        ("sum(for $i in 1 to N, $g in $m[position() < 13] return if (#($g/x/@id = $i)#) then $i else 0)", 2_000_000),
        ("for $x in $s/p, $g in $m[position() < 13] return count($x[#(@k = $g/x/@id)#])", 2_000_000),
    ] {
        let fast = body.replace("#(", "(").replace(")#", ")");
        let plain = body.replace("#(", "local:hidden(").replace(")#", ")");
        let small =
            |body: &str| run(&(prolog.to_owned() + body).replace('N', "60")).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert!(!small(&fast).trim().is_empty(), "{body}");
        assert_eq!(small(&fast), small(&plain), "{body}");
        let query = Query::parse(&format!("{prolog} count(({fast}))").replace('N', "2000")).unwrap();
        let limits = EvaluationLimits::default().max_steps(steps);
        Execution::new(&query).limits(limits).run().unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

/// Values that are other ones for long, and then the same again.
#[test]
fn paths_with_variables_that_seldom_repeat() {
    let prolog = "declare function local:hidden($c) { boolean($c) }; \
        let $d := document { <r>{ for $i in 1 to 400 return <a k='{$i mod 200}' n='{$i}'/> }</r> } return ";
    for values in ["1 to 400", "(1 to 90)[. mod 3 = 0], (1 to 300) ! 7", "(1 to 100), (1 to 200) ! (. mod 5), 1 to 100"]
    {
        let query = |open: &str| {
            let path = format!("$d/r/a[{open}@k = $v)]/@n");
            run(&format!(
                "{prolog} string-join(for $v in ({values}) return concat(sum({path}), ':', ({path})[1]), ' ')"
            ))
            .unwrap()
        };
        assert_eq!(query("("), query("local:hidden("), "{values}");
    }
    // Then it is work that is done once.
    let query =
        format!("{prolog} sum(for $v in ((1 to 200), (1 to 5000) ! 7) return count($d/r/a[@k = $v or @n = $v]))");
    let limits = EvaluationLimits::default().max_steps(1_000_000);
    assert!(Execution::new(&Query::parse(&query).unwrap()).limits(limits).run().is_ok());
}

/// What is kept for a path with variables is for these values, and not for others that look alike.
#[test]
fn paths_with_variables_that_change() {
    let prolog = "declare function local:hidden($c) { boolean($c) }; declare variable $unused := error(); \
        let $d := document { <r>{ for $i in 1 to 60 return <a k='{$i mod 7}' n='{$i}'/> }<b k='1.0'/><b k='x'/></r> } return ";
    for (values, path) in [
        ("'1', '2', '1', '1.0', '1'", "$d//*[H(@k = $v)]/@n"),
        ("'1', xs:untypedAtomic('1'), 1, '1', 1, 1e0", "$d//a[H(@k = $v)]/@n"),
        ("xs:untypedAtomic('1.0'), 1, xs:untypedAtomic('1.0'), 1.0, 1e0, 1", "$d//a[H(@k = $v)]/@n"),
        ("1, 2, 1, true(), 1, false()", "$d//a[H(boolean($v) and @k = '1')]/@n"),
        ("$d//b, $d//b, $d//a[1], $d//b[1], $d//a[1]", "$d//a[H(@k = $v/@k)]/@n"),
        ("map { 'k': 1 }, map { 'k': 2 }, map { 'k': 1 }", "$d//a[H(@k = $v?k)]/@n"),
        ("[1, 2], [2, 3], [1, 2]", "$d//a[H(@k = $v?*)]/@n"),
        ("xs:double('NaN'), 1, xs:double('NaN'), 0e0, -0e0", "$d//a[H(@k = $v)]/@n"),
        ("1, 2, 1, 2", "$d//a[H(@k = string($v))][position() = $v]/@n"),
    ] {
        for body in ["count($d//a[@n = P])", "sum($d//a ! count(P))", "string-join($d//a[@n = P][1]/@n)"] {
            let query = |marker: &str| {
                let path = path.replace("H(", marker);
                format!("{prolog} for $v in ({values}) return {}", body.replace('P', &path))
            };
            let plain = run(&query("local:hidden(")).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert_eq!(run(&query("(")).unwrap_or_else(|e| panic!("{path}: {e}")), plain, "{body} {path}");
        }
    }
    // The variable is only looked at if a node needs it.
    for body in [
        "$d//a[@n = $d//c[@k = $unused]/@n]",
        "$d//a ! count($d//c[@k = $unused])",
        "$d//c[@n = $d//a[@k = $unused]/@n]",
    ] {
        assert_eq!(run(&format!("{prolog} sum({body} ! number(.))")).unwrap(), "0", "{body}");
    }
    let failing = format!("{prolog} $d//a[@n = $d//a[@k = $unused]/@n]");
    assert_eq!(run(&failing).unwrap_err().code().local_name(), "FOER0000");
}

/// Long lists of values with types, or of several kinds of numbers, are compared as pairs would be.
#[test]
fn lists_of_typed_values() {
    let schema = nimloth_xml::parse_str(UNIONS, &nimloth_xml::ParseOptions::default()).unwrap();
    let builder = Query::builder().schema(&schema.root());
    let data = "import schema default element namespace ''; declare function local:hidden($c) { boolean($c) }; \
        let $r := <r>{ for $i in 1 to 40 let $a := ($i * 37) mod 23 return
            <x i='{$i}' s='{$a}' a='{$a}{('', '.0e0', '.0', '.5e0', '.5')[1 + $i mod 5]}' b='{$a}{('e0', '.5e0')[1 + $i mod 2]}' l='{$a} {$i}'
               u='{($a, xs:date('2020-01-01') + $a * xs:dayTimeDuration('P1D'), 'n' || $a)[1 + $i mod 3]}'
               h='{9007199254740990 + $i mod 7}{('', '.5', '.0e0')[1 + $i idiv 16]}'/> }</r>,
        $g := validate { $r }, $xs := $g/x, $all := ($xs, $r/x) return ";
    let mut values = 0;
    for list in [
        "$xs/@s",
        "$xs/@a",
        "$xs/@b",
        "$xs/@l",
        "$xs/@u",
        "$xs/@h",
        "$xs[@i < 16]/@h, $xs[@i < 9]/@s/xs:integer(.)",
        "$all/@s",
        "$all/@a",
        "$r/x/@b",
        "$xs/@b/xs:double(.)",
        "$xs/@b/xs:decimal(string(number(.)))",
        "$xs/@b/xs:float(.)",
        "$xs/@i/xs:integer(.), 0.5, 7.0",
        "$xs/@b/xs:double(.), xs:double('NaN')",
        "$xs/@s, xs:double('NaN')",
        "$xs/@h/xs:decimal(string(xs:decimal(.)))",
        "$xs/@s/xs:integer(.), -0e0",
        "$xs/@b/xs:double(.), -0e0",
        "$xs/@a/xs:date('2020-01-01')",
    ] {
        for wanted in [
            "@s",
            "@a",
            "@b",
            "@l",
            "@u",
            "@h",
            "xs:double(@b)",
            "xs:float(@b)",
            "xs:decimal(string(number(@b)))",
            "xs:integer(@s)",
            "string(@s)",
            "xs:untypedAtomic(@b)",
            "xs:double(@h)",
            "xs:integer(@h) + 1",
            "0",
            "0e0",
            "xs:double('NaN')",
            "xs:date('2020-01-01')",
        ] {
            for body in [
                format!("string-join($xs[#(({wanted}) = $n)#]/@i, ' ')"),
                format!("string-join($r/x[#($n = ({wanted}))#]/@i, ' ')"),
                format!("string-join($xs ! (for $w in data({wanted}) return INDEX), ' ')"),
            ] {
                let query = |open: &str, index: &str| {
                    let body = body.replace("#(", open).replace(")#", ")").replace("INDEX", index);
                    common::run_with(builder.clone(), &format!("{data} let $n := ({list}) return {body}"))
                        .unwrap_or_else(|e| e.code().local_name().to_owned())
                };
                let found = query("(", "string-join(index-of($n, $w), ',')");
                let plain = "string-join(for $v at $p in data($n) return if (exists(index-of(($v), $w))) then string($p) else (), ',')";
                assert_eq!(found, query("local:hidden(", plain), "{list}: {body}");
                values += usize::from(!found.starts_with("XP") && !found.starts_with("FO"));
            }
        }
    }
    assert!(values >= 700, "{values}");
}

/// Conditions around a step with predicates that do not need one of its nodes.
#[test]
fn conditions_that_do_not_need_a_node() {
    let prolog = "declare function local:hidden($c) { boolean($c) }; \
        let $d := document { <r>{ for $i in 1 to 60 return <a n='{$i}'><c k='{$i mod 7}'/></a> }</r> } \
        for $v in ('1', '2', '9', '3', '1') return ";
    for body in [
        "count($d/r/a[exists(boolean(c[H(@k = $v)]))])",
        "count($d/r/a[exists(exists(c[H(@k = $v)]))])",
        "count(for $a in $d/r/a where exists(boolean($a/c[H(@k = $v)])) return $a)",
        "count($d/r/a[not(c[H(@k = $v)])])",
        "count($d/r/a[empty(c[H(@k = $v)])])",
        "count($d/r/a[count(c[H(@k = $v)]) = 0])",
        "count($d/r/a[boolean(boolean(c[H(@k = $v)]))])",
        "count($d/r/a[boolean(exists(c[H(@k = $v)]))])",
        "count($d/r/a[c[H(@k = $v)] or @n = '5'])",
        "count($d/r/a[(c, c[H(@k = $v)])])",
        "count($d/r/a[c[H(@k = $v)]/..])",
        "count($d/r/a[c[not(H(@k = $v))]])",
    ] {
        let query = |marker: &str| {
            run(&(prolog.to_owned() + &body.replace("H(", marker))).unwrap_or_else(|e| panic!("{body}: {e}"))
        };
        assert_eq!(query("("), query("local:hidden("), "{body}");
    }
}
