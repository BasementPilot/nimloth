//! Queries: compiling and running them must end with a result or an error,
//! and a limit of steps must not change the outcome in another way.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nimloth::xquery::{Execution, ModuleFunction, Query, QueryBuilder};
use nimloth::xslt::TransformFunction;
use nimloth::{Document, Error, ErrorCategory, EvaluationLimits, Node, Resources, XmlVersion};

use crate::{CURRENT, Rng, mutate, start_watch};

/// Declarations that the prologs are made of. Together they are valid.
const DECLARATIONS: &[&str] = &[
    "declare boundary-space preserve;",
    "declare copy-namespaces no-preserve, inherit;",
    "declare construction strip;",
    "declare default order empty greatest;",
    "declare default element namespace 'urn:d';",
    "declare default collation 'http://www.w3.org/2013/collation/UCA?strength=primary';",
    "declare decimal-format local:d decimal-separator = ',' grouping-separator = '.';",
    "import module namespace m = 'urn:m';",
    "import schema namespace s = 'urn:s';",
    "declare variable $v as xs:integer := local:f(2);",
    "declare variable $w external := <w a='{$v}'>{. , $v}</w>;",
    "declare %private variable $u := function($x) { $x, $v };",
    "declare function local:f($n as xs:integer) as xs:integer { if ($n le 0) then 1 else local:f($n - 1) * 2 };",
    "declare %public function local:g($x) { try { $x/* } catch * { $err:code, local:f(1) } };",
    "declare context item := document { <a n='1'>x<b n='2'>y</b><b/><c>1<d/></c></a> };",
    "declare option output:method 'html'; declare option output:indent 'yes';",
];

const BODIES: &[&str] = &[
    "for $x at $i in //b, $y in 1 to 3 let $z := ($x, $y) where $y != $i order by $y descending, $x empty least return <r i='{$i}'>{$z}</r>",
    "for $x allowing empty in //zz group by $k := string($x), $l := 1 return <g k='{$k}'>{count($x)}</g>",
    "for $x in (1 to 9, 'a', 1.5) group by $k := $x instance of xs:integer count $n return ($n, $k, $x)",
    "for tumbling window $w in 1 to 9 start $s at $p previous $q when $s mod 3 = 1 end $e next $n when $n > 5 return [$w, $p, $q, $e, $n]",
    "for sliding window $w in //* start at $s when true() only end at $e when $e - $s = 1 return <w>{$w}</w>",
    "<a xmlns:p='urn:p' p:b=\"{1, 2}{{'x'}}&lt;&#65;\" c=''>{attribute e { 1 }} <p:d/>{.//b}<![CDATA[<]]><!--c--><?p i?>{'z', //@n ! string()}</a>",
    "element { 'x' || 1 } { attribute { QName('urn:q', 'q:a') } { 'v' }, namespace r { 'urn:r' }, text { 't' }, comment { 'c' } }",
    "document { <a/>, processing-instruction p { 'x' } }/node()/name()",
    "switch (count(//b)) case 1 return 'one' case 2 case 3 return 'some' default return 'many'",
    "typeswitch (//b) case $x as element(b)+ return $x[1] case xs:string | xs:integer return 1 default $d return $d",
    "try { error(xs:QName('local:e'), 'd', <x/>) } catch local:e | *:x { $err:code, $err:description, $err:value, $err:line-number }",
    "``[a`{1 to 3}`b`{//b}`]``",
    "(# local:x y #) { unordered { //c/(d, text()) } }",
    "map { 'a': <b/>, 'f': function($x) { <c>{$x}</c> } }?f(1)",
    "validate lax { <a>{//b}</a> }, validate type xs:integer { <i>5</i> }",
    "load-xquery-module('urn:m')?functions?*?1(3)",
    "let $m := load-xquery-module('urn:m') return $m?variables?*",
    "transform(map { 'stylesheet-node': document { <xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/> }, 'source-node': . })?output",
    "fold-left(1 to 5, (), function($a, $b) { <n>{$a}</n> })",
    "(for $x in //b return $x)[last()], (//b, <q/>) ! name(), some $x in //* satisfies $x/@n = 2",
    "copy-of(.)",
    "<a xmlns:p='urn:p'>{'&#1;&#x85;', parse-json('\"\\u0007\"')}<b xmlns:p=''>{codepoints-to-string((7, 8232))}<p:c xmlns:p='v'/></b></a>/b/*",
    "(/a, /*) ! serialize(., map { 'method': 'adaptive' })",
];

const FRAGMENTS: &[&str] = &[
    "for $x in ",
    "let $x := ",
    " return ",
    " where ",
    " order by ",
    " group by $k := ",
    " count $n ",
    " at $p ",
    " allowing empty ",
    " as xs:string ",
    " as element(b)* ",
    " collation 'x' ",
    " stable ",
    "<a>",
    "</a>",
    "<a b='",
    "<a b=\"{",
    "{",
    "}",
    "{{",
    "/>",
    "<!--",
    "-->",
    "<?x ",
    "?>",
    "<![CDATA[",
    "]]>",
    "``[",
    "]``",
    "`{",
    "}`",
    "(#",
    "#)",
    "(:",
    ":)",
    "try { ",
    " } catch * { ",
    "switch (",
    "typeswitch (",
    " case ",
    " default ",
    "validate { ",
    "element ",
    "attribute a { ",
    "namespace p { ",
    "document { ",
    "text { ",
    "function($x) { ",
    "local:f(",
    "local:g(",
    "m:f(",
    "$v",
    "$w",
    "$u",
    "$x",
    "$m:v",
    "//b",
    "/",
    ".",
    "1",
    "'",
    "\"",
    "&amp;",
    "&#x",
    "&#x1;",
    " xmlns:p=''",
    "\u{85}",
    "\r",
    ";",
    ",",
    "(",
    ")",
    "=",
    "*",
    "%",
    "declare variable $x := ",
    "declare function local:f() { ",
    "declare namespace p = ",
    "import module ",
];

const HEADER: &str = "xquery version '3.1'; declare namespace err = 'http://www.w3.org/2005/xqt-errors'; \
     declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; ";

const MODULE: &str = "module namespace m = 'urn:m'; import module namespace k = 'urn:k'; \
     declare variable $m:v := <v>{k:f(2)}</v>; declare function m:f($x) { $x, $m:v, function() { $x } };";

const OTHER: &str = "module namespace k = 'urn:k'; import module namespace m = 'urn:m'; \
     declare function k:f($n) { if ($n = 0) then 0 else k:f($n - 1) + 1 };";

const SCHEMA: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:s'>\
     <xs:element name='e' type='xs:int'/></xs:schema>";

/// What the queries can refer to.
struct Setting {
    source: Node,
    builder: QueryBuilder,
    resources: Arc<Resources>,
}

fn setting() -> Option<Setting> {
    let source =
        Document::parse("<a n='1'>x<b n='2'>y</b><b n='1'><c/><d/></b> <c><b/></c><!--k--><?l m?></a>").ok()?;
    let schema = Document::parse(SCHEMA).ok()?;
    let builder = Query::builder().module("urn:m", None, MODULE).module("urn:k", None, OTHER).schema(&schema.root());
    let mut resources = Resources::new();
    resources.set_transformer(Some(Arc::new(TransformFunction::new())));
    resources.set_module_loader(Some(Arc::new(ModuleFunction::of(builder.clone()))));
    let resources = Arc::new(resources);
    Some(Setting { source: source.root(), builder: builder.resources(Arc::clone(&resources)), resources })
}

const MAX_STEPS: u64 = 300_000;

fn is_limit(e: &Error) -> bool {
    e.category() == ErrorCategory::Limit
}

impl Setting {
    /// The result as text, and the steps.
    fn run(&self, query: &Query, max_steps: u64) -> Result<(String, u64), Error> {
        let limits =
            EvaluationLimits::default().max_steps(max_steps).max_sequence_length(100_000).max_string_length(1 << 20);
        let run = Execution::new(query).source(self.source.clone()).resources(Arc::clone(&self.resources));
        let outcome = run.limits(limits).max_stack_bytes(8 << 20).run()?;
        Ok((outcome.serialize().unwrap_or_else(|e| e.to_string()), outcome.steps()))
    }

    /// Whether the query could be run and checked.
    fn check(&self, text: &str, position: u64) -> Result<bool, String> {
        let version = if position % 2 == 1 { XmlVersion::V1_1 } else { XmlVersion::V1_0 };
        let compile = |steps| self.builder.clone().xml_version(version).max_steps(steps).compile(text);
        let compiled = compile(1_000_000);
        match (&compiled, compile(position % 2_000)) {
            (_, Err(e)) if is_limit(&e) => {}
            (Ok(_), Ok(_)) => {}
            (Err(a), Err(b)) if a.to_string() == b.to_string() => {}
            (a, b) => {
                let (a, b) = (a.as_ref().err(), b.err());
                return Err(format!("{b:?} with fewer steps for compiling instead of {a:?}"));
            }
        }
        let Ok(query) = compiled else { return Ok(false) };
        match self.run(&query, MAX_STEPS) {
            Err(e) if is_limit(&e) => Ok(false),
            Err(e) => match self.run(&query, position % 3_000) {
                Err(other) if is_limit(&other) || other.to_string() == e.to_string() => Ok(true),
                other => Err(format!("{other:?} with fewer steps instead of {e}")),
            },
            Ok((expected, spent)) => {
                match self.run(&query, spent) {
                    Ok((exact, _)) if exact == expected => {}
                    other => return Err(format!("{other:?} with {spent} steps instead of {expected}")),
                }
                if spent > 0 {
                    let fewer = position % spent;
                    match self.run(&query, fewer) {
                        Err(e) if is_limit(&e) => {}
                        other => return Err(format!("{other:?} with {fewer} of {spent} steps")),
                    }
                }
                Ok(true)
            }
        }
    }
}

/// What constructors can contain that has no parts.
const CONTENTS: &[&str] = &[
    "1",
    "'a'",
    "''",
    "()",
    "text { 't' }",
    "text { '' }",
    "attribute a { 1 }",
    "attribute b { 2 }",
    "attribute { QName('urn:z', 'z:a') } { 3 }",
    "namespace p { 'urn:p' }",
    "comment { 'c' }",
    "//b",
    "/",
    "//b/@n",
    "[1, <x/>, 'b']",
    "<p:x xmlns:p='urn:q' p:y='1'/>",
    "<x xmlns='urn:d'/>",
    "<p:x xmlns:p='urn:q' xmlns=''><c/></p:x>",
    "<q:x xmlns:q='urn:r'><x/><q:c/></q:x>",
    "<x xml:base='x/y' xml:space='preserve'/>",
    "$given",
];

/// Expressions with parts, for which there are further ones in place of `#`.
const PARTS: &[&str] = &[
    "<x>{#}</x>",
    "<x>t{#} {#}</x>",
    "<x xmlns='urn:e' xmlns:p='urn:p' p:a='1'>{#}</x>",
    "<x xmlns:q='urn:p'><q:y>{#}</q:y></x>",
    "element y { # }",
    "element { QName('urn:z', 'p:y') } { #, # }",
    "document { # }",
    "(#, #)",
    "(#, #, #)",
    "if (//b[2]) then # else #",
    "for $i in 1 to 2 return #",
    "for $i in //b return (#, $i)",
    "for $i at $p in //b order by $p descending return #",
    "for $i in 1 to 3 let $k := # group by $g := $i mod 2 return ($g, $k, #)",
    "for tumbling window $w in 1 to 4 start at $s when $s mod 2 = 1 return (#, $w)",
    "let $k := # return ($k, #)",
    "//b ! #",
    "(1, 2) ! (#, .)",
    "switch (count(//b)) case 1 return # default return #",
    "typeswitch (//b) case element(b)+ return # default return 1",
    "try { # } catch * { 'caught' }",
    "#[last()]",
    "(#)/.",
];

/// A random expression for the content of an element.
fn content(rng: &mut Rng, depth: usize) -> String {
    if depth == 0 || rng.below(5) == 0 {
        return (*rng.pick(CONTENTS)).to_owned();
    }
    let mut out = String::new();
    for (i, part) in rng.pick(PARTS).split('#').enumerate() {
        if i > 0 {
            out.push_str(&content(rng, depth - 1));
        }
        out.push_str(part);
    }
    out
}

/// Whether content that is made in place is the same as copies of it.
fn check_contents(setting: &Setting, rng: &mut Rng) -> Result<bool, String> {
    let mut prolog = String::from(HEADER);
    for declaration in [
        "declare copy-namespaces no-preserve, inherit; ",
        "declare copy-namespaces preserve, no-inherit; ",
        "declare construction strip; ",
        "declare default element namespace 'urn:e'; ",
    ] {
        if rng.below(4) == 0 {
            prolog.push_str(declaration);
            if rng.below(2) == 0 {
                break;
            }
        }
    }
    prolog.push_str("declare variable $given := <g xmlns:g='urn:g' g:a='1'><h/></g>/h; ");
    let content = content(rng, 4);
    // The order of declarations is not part of the result.
    let show = "return (replace(serialize($made), ' xmlns(:[^=]*)?=\"[^\"]*\"', ''), $made/descendant-or-self::*/string-join((\
                name(), namespace-uri(), base-uri(), \
                for $p in sort(in-scope-prefixes(.)) return $p || '=' || namespace-uri-for-prefix($p, .)), '|'), deep-equal($made, $made/.))";
    let run = |made: &str| {
        let text = format!("{prolog}let $made := {made} {show}");
        let query = setting.builder.clone().compile(&text)?;
        setting.run(&query, MAX_STEPS)
    };
    // Declared in `w` itself, the namespace would be one of those in the constructors in it (§3.9.1.4).
    let outer = ["w", "{ QName('urn:e', 'w') }", "{ QName('urn:q', 'p:w') }"][rng.below(3)];
    let around = ["namespace z { 'urn:zz' }", "namespace q { 'urn:q' }, namespace z { 'urn:zz' }", "()"][rng.below(3)];
    let in_place = run(&format!("element {outer} {{ {around}, ({content}) }}"));
    let copied = run(&format!("(let $copied := ({content}) return element {outer} {{ {around}, $copied }})"));
    match (in_place, copied) {
        (Ok((a, _)), Ok((b, _))) if a == b => Ok(true),
        // Which of several errors is found first depends on the order.
        (Err(_), Err(_)) => Ok(false),
        (Err(e), _) | (_, Err(e)) if is_limit(&e) => Ok(false),
        (a, b) => Err(format!("{a:?} in place instead of {b:?} for {prolog}{content}")),
    }
}

pub fn run(iterations: usize, seed: u64) -> usize {
    start_watch();
    std::panic::set_hook(Box::new(|_| {}));
    let Some(setting) = setting() else {
        println!("cannot set up the check of queries");
        return 1;
    };
    let mut rng = Rng(seed);
    let (mut problems, mut checked) = (0, 0);
    for body in BODIES {
        // As they are, all of them can be compiled and run.
        let text = format!("{HEADER}{} {body}", DECLARATIONS.join(" "));
        let query = setting.builder.clone().xml_version(XmlVersion::V1_1).compile(&text);
        match query.and_then(|q| setting.run(&q, u64::MAX)) {
            Err(e) if *body != "copy-of(.)" => {
                println!("INVALID {e}: {body}");
                problems += 1;
            }
            _ => {}
        }
    }
    for _ in 0..iterations {
        let mut text = String::from(HEADER);
        for declaration in DECLARATIONS {
            match rng.below(48) {
                0 => text.push_str(&mutate(&mut rng, declaration, FRAGMENTS)),
                1..=15 => text.push_str(declaration),
                _ => {}
            }
        }
        let body = rng.pick(BODIES);
        match rng.below(4) {
            0 => text.push_str(body),
            1 => {
                // One expression in another.
                let places: Vec<usize> = body.match_indices("//b").map(|(i, _)| i).collect();
                let at = places.get(rng.below(places.len())).copied().unwrap_or(body.len());
                let (before, after) = body.split_at(at);
                let rest = after.strip_prefix("//b").map(|r| format!("({}){r}", rng.pick(BODIES)));
                text.push_str(&format!("{before}{}", rest.unwrap_or_default()));
            }
            _ => text.push_str(&mutate(&mut rng, body, FRAGMENTS)),
        }
        let position = rng.next();
        let start = Instant::now();
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((start, text.clone()));
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| setting.check(&text, position)));
        let elapsed = start.elapsed();
        let text = text.trim_start_matches(HEADER);
        match outcome {
            Ok(Err(message)) => {
                problems += 1;
                println!("XQUERY {message}: {text:?}");
            }
            Ok(Ok(_)) if elapsed > Duration::from_secs(3) => {
                problems += 1;
                println!("SLOW {elapsed:?}: {text:?}");
            }
            Ok(Ok(ran)) => checked += usize::from(ran),
            Err(_) => {
                problems += 1;
                println!("PANIC {text:?}");
            }
        }
    }
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    println!("{checked} queries checked");
    let mut compared = 0;
    for _ in 0..iterations / 4 {
        match check_contents(&setting, &mut rng) {
            Ok(both) => compared += usize::from(both),
            Err(message) => {
                problems += 1;
                println!("CONTENT {message}");
            }
        }
    }
    println!("{compared} contents of constructors compared");
    problems
}

/// Expressions that are evaluated in an endless loop. `$s` is a string of a
/// megabyte, `$d` a document with 100,000 elements, `$n` are 100,000
/// integers. See [`crate::steps`].
const OPERATIONS: &[&str] = &[
    "<e>{$d}</e>",
    "<e>{$d/*/*}</e>",
    "<e>{$n}</e>",
    "<e a='{$s}'/>",
    "<e a='{$n}'/>",
    "<e/>",
    "<e xmlns:p='urn:p'><p:f/></e>",
    "document { $d }",
    "element { 'e' || $i } { $s }",
    "attribute a { $n }",
    "text { $s }",
    "comment { $s }",
    "processing-instruction p { $s }",
    "namespace p { $s }",
    "``[`{$s}`]``",
    "``[`{$n}`]``",
    "for $x in $n order by -$x return $x",
    "for $x in $d/*/* order by $x/@a, $x return 1",
    "for $x in 1 to 10 order by $s return $x",
    "for $x in $n group by $k := $x mod 1000 return count($x)",
    "for $x in $n group by $k := $s return count($x)",
    "for $x in $n, $y in $n where $x = -$y return $x",
    "for $x in $n count $c where $c = 0 return $x",
    "for tumbling window $w in $n start when true() end $e when $e mod 10 = 0 return count($w)",
    "for tumbling window $w in $n start when true() end when false() return 1",
    "for sliding window $w in 1 to 1000 start when true() end when false() return count($w)",
    "for sliding window $w in $n start $x when $x = 1 end when false() return 1",
    "switch ($s) case 'x' return 1 case $s return 2 default return 3",
    "typeswitch ($n) case xs:string* return 1 case xs:integer* return 2 default return 3",
    "typeswitch ($d//*) case element(f)* return 1 default return 3",
    "try { $d//zz, error() } catch * { $err:code }",
    "try { error(xs:QName('local:e'), $s, $n) } catch * { $err:value }",
    "local:deep(50)",
    "local:copy($d/*/*[1])",
    "local:typed($n)",
    "validate lax { $d }",
    "validate lax { <e xml:id='{$s}'/> }",
    "some $x in $n satisfies $x = 0",
    "load-xquery-module('urn:m')?functions",
    "serialize(<e>{$s}</e>)",
];

const HELPERS: &str = "declare variable $s := string-join((1 to 350000) ! 'ab '); declare variable $n := 1 to 100000; \
     declare variable $d := .; declare function local:deep($n) { if ($n = 0) then 0 else 1 + local:deep($n - 1) }; \
     declare function local:copy($e as element()) as element() { element { node-name($e) } { $e/@*, $e/* ! local:copy(.) } }; \
     declare function local:typed($n as xs:integer*) as xs:double* { $n }; ";

/// Measures every operation; returns the number of problems.
pub fn expensive(steps: u64, allowed: Duration) -> usize {
    let elements = "<e a='1'><f/></e>".repeat(100_000);
    let (Some(mut setting), Ok(source)) = (setting(), Document::parse(&format!("<r>{elements}</r>"))) else {
        println!("cannot set up the step check of queries");
        return 1;
    };
    setting.source = source.root();
    let verbose = std::env::args().any(|a| a == "-v");
    let mut problems = 0;
    for operation in OPERATIONS {
        let text = format!("{HEADER}{HELPERS} count(for $i in 1 to 1000000000 return ({operation}))");
        let query = match setting.builder.clone().compile(&text) {
            Ok(query) => query,
            Err(e) => {
                println!("INVALID {operation}: {e}");
                problems += 1;
                continue;
            }
        };
        let start = Instant::now();
        let limits = EvaluationLimits::default().max_steps(steps).max_sequence_length(5_000_000);
        let run = Execution::new(&query).source(setting.source.clone()).resources(Arc::clone(&setting.resources));
        let outcome = run.limits(limits).run().map_or_else(|e| e.to_string(), |_| "finished".to_owned());
        let elapsed = start.elapsed();
        let outcome = outcome.lines().next().unwrap_or_default().to_owned();
        if elapsed > allowed || !outcome.contains("steps") {
            problems += 1;
            println!("SLOW {elapsed:?} ({outcome}): {operation}");
        } else if verbose {
            println!("{elapsed:?} ({outcome}): {operation}");
        }
    }
    problems
}
