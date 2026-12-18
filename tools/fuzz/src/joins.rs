//! Joins: a random query must have the same result with and without the indexes that replace the
//! comparison of every pair (ADR 0029). A condition behind an `if` has none. Errors may get lost,
//! as XPath 3.1 §2.3.4 allows; an index must not add any, except where the plain evaluation ends
//! before it gets to the item with the error.

use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use nimloth::xquery::{Execution, Query};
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

const PROLOG: &str = "declare variable $d := .; declare variable $yes := exists($d/r); \
    declare variable $as := $d/r/a; declare variable $bs := $d/r/b; declare variable $one := $d/r/a[1]; \
    declare variable $none := (); declare variable $shuffled := for $a in $d//a order by $a/@d, $a/@j return $a; \
    declare variable $numbers := (5, 3, 3, 1.5, 7 to 30, xs:double('NaN'), 2e0, xs:float('0.1'), 0.1); \
    declare variable $strings := ('5', '3', 'x', '', 'a5', (1 to 20) ! string(.)); \
    declare variable $mixed := (1 to 20) ! (if (. mod 2) then string(.) else <x>{.}</x>); \
    declare variable $untyped := $d//@i/data(); declare variable $doubles := (1 to 30) ! (. div 2e0); \
    declare function local:id($n) { $n ! (if (. instance of node()) then concat(name(), @j, '=', string()) else string(.)) }; \
    declare function local:key($n) { string($n/@n) }; \
    declare function local:typed($n as node()) as xs:string? { $n/@i }; \
    declare function local:input($n as node()) as element()* { $n/r/a }; \
    declare function local:find($ns, $k) { $ns[string(.) = $k] ! local:id(.) }; ";

/// An operand for an item.
fn operand(rng: &mut Rng, keys: &[&str], of: &str) -> String {
    let key = rng.pick(keys);
    if of == "." && rng.below(2) == 0 { key.replace("V/", "").replace('V', ".") } else { key.replace('V', of) }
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
        let limits = EvaluationLimits { max_steps: MAX_STEPS, ..Default::default() };
        let query = Query::builder().compile(query)?;
        let run = Execution::new(&query).source(self.documents[document].clone()).limits(limits);
        let outcome = run.max_stack_bytes(8 << 20).run()?;
        let mut text = String::new();
        for item in outcome.value().iter() {
            let _ = write!(text, "{} ", nimloth::serialize_adaptive(item));
        }
        Ok((text, outcome.steps()))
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
        let input = |rng: &mut Rng| {
            if rng.below(6) == 0 { (rng.pick(ATOMS), ATOM_KEYS) } else { (rng.pick(NODES), NODE_KEYS) }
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
        let (fast, slow) = (query(&with, &predicate), query(&hidden(&with), &hidden(&predicate)));
        let document = rng.below(setting.documents.len());
        let start = Instant::now();
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((start, fast.clone()));
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| setting.check((&fast, &slow), ends_early, document)));
        let text = fast.trim_start_matches(PROLOG);
        match outcome {
            Ok(Err(message)) => {
                problems += 1;
                let message: String = message.chars().take(600).collect();
                println!("JOIN {message} [document {document}]: {text}");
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
