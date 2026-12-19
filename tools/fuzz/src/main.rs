//! A dependency-free mutation fuzzer for the XML parser and the XPath
//! engine. Every input must either succeed or fail with an `Error`; a panic
//! is a bug. Slow inputs are reported too.
//!
//! Usage: `cargo run --release -p nimloth-fuzz -- [ITERATIONS] [SEED]`, or
//! `-- schema [ITERATIONS] [SEED]` for XML Schema only (a run without it
//! spends a tenth of the iterations there), and `-- xinclude`, `-- xslt`,
//! `-- streaming`, `-- xquery` and `-- schematron` in the same way for inclusions, stylesheets,
//! documents that are processed while they are read, queries, and rules of Schematron. `-- joins` compares the results
//! of joins with and without indexes. `-- steps` checks that a step limit bounds the time of
//! expensive operations.

#![forbid(unsafe_code)]

mod joins;
mod schema;
mod schematron;
mod steps;
mod streaming;
mod xinclude;
mod xquery;
mod xslt;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nimloth::{
    Axis, Document, DocumentReader, Error, ErrorCategory, Evaluation, EvaluationLimits, NodeKind, ParseOptions,
    ResourceResolver, Sequence, StreamedDocument, WorkBudget, XPath, XmlVersion, serialize_adaptive,
};

/// xorshift64* pseudo-random generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const XML_SEEDS: &[&str] = &[
    "<?xml version='1.0' encoding='UTF-8'?><a x='1' xmlns:p='urn:p'><p:b>t&amp;<![CDATA[c]]></p:b><!--c--><?pi d?></a>",
    "<!DOCTYPE a [<!ENTITY e 'v<b/>'><!ATTLIST a d CDATA 'x'>]><a>&e;&#65;&#x42;</a>",
    "<?xml version='1.1'?><a xmlns:p='urn:p' x='\u{85}'><p:b>&#1;\r\u{85}</p:b><c xmlns:p=''>\u{2028}</c></a>",
    "<r><s id='1'><t>one</t></s><s id='2'/></r>",
    "<!DOCTYPE a [<!ELEMENT a (b|c?,(d+|b)*)><!ELEMENT b (#PCDATA|c)*><!ATTLIST a i ID #IMPLIED r IDREFS #IMPLIED>%x;]><a i='k' r='k l'> <b>t<c/></b><d/></a>",
];

/// External DTD subsets and entities, for [`Fuzzed`].
const DTD_SEEDS: &[&str] = &[
    "<?xml encoding='utf-8'?><!ENTITY % n 'a'><!ENTITY % t 'CDATA'><!ATTLIST %n; y %t; 'd' z (p|q) 'p'><!ENTITY e 'x%n;'>",
    "<!ENTITY % i 'INCLUDE'><![%i;[<!ENTITY e '<b/>'><![IGNORE[<!ENTITY f ''><![ ]]>]]>]]><!ENTITY f '&e;&e;'>",
    "<!ENTITY % b 'CDATA'><!ENTITY % m 'ANY> <![INCLUDE[ <!ATTLIST a x'><!ELEMENT a %m; %b; ''>]]><!ENTITY % p 'ANY> <![IGNORE[ <![ '><!ELEMENT b %p; ]]>]]><!ENTITY e ''>",
    "<!ENTITY % m SYSTEM 'm'>%m;<!ENTITY e SYSTEM 'e'><!ENTITY % p '&#37;m;'>%p;<!ELEMENT a (%m;|b)*>",
    "<b xml:base='x'>t&f;</b><?p d?>&f;",
];

const DTD_FRAGMENTS: &[&str] = &[
    "(",
    ")",
    "|",
    ",",
    "*",
    "#PCDATA",
    "<!ELEMENT a ",
    "<!NOTATION n PUBLIC 'x'>",
    "%",
    "%n;",
    "%m;",
    "%p;",
    "%i;",
    "&#37;",
    "&e;",
    "&f;",
    "<![",
    "INCLUDE",
    "IGNORE",
    "[",
    "]]>",
    "'",
    "\"",
    ">",
    "<!ENTITY ",
    "% ",
    "SYSTEM 'm'",
    "PUBLIC '-' 'e'",
    "<!ATTLIST a ",
    "<!--",
    "-->",
    "<?xml encoding='utf-8'?>",
    " ",
];

/// Gives the same text for every external entity.
struct Fuzzed(String);

impl ResourceResolver for Fuzzed {
    fn load(&self, _: &str, _: Option<&str>) -> nimloth::Result<Option<Vec<u8>>> {
        Ok(Some(self.0.clone().into_bytes()))
    }
}

/// Validation must give the same document as the parser, and only accept what
/// that accepts, except for references to undeclared entities.
fn check_validation(text: &str, options: &ParseOptions) {
    let parsed = Document::parse_with(text, options);
    match (parsed, Document::validate_dtd(text.as_bytes(), options, 10)) {
        (Ok(parsed), Ok(validation)) => {
            assert!(parsed.to_xml() == validation.document().to_xml(), "another document: {text}");
        }
        (Err(e), Ok(validation)) => {
            let undeclared = validation.violations().iter().any(|v| v.constraint == "Entity Declared");
            assert!(e.code().local_name() == "NMLT0002" && undeclared, "{e}: {text}");
        }
        (Ok(_), Err(e)) => assert!(e.code().local_name() == "NMLT0002", "{e}: {text}"),
        (Err(_), Err(_)) => {}
    }
}

/// Reading a document in pieces must have the same result.
fn check_reader(text: &str, options: &ParseOptions) {
    let read = || {
        let input = std::io::Cursor::new(text.as_bytes().to_vec());
        let reader = DocumentReader::new(Box::new(input), options)?;
        let document = StreamedDocument::open(Box::new(reader), None, None)?;
        document.root().keep();
        document.check()?;
        Ok::<_, Error>(nimloth::serialize_node(document.root()))
    };
    let whole = Document::parse_bytes(text.as_bytes(), options).map(|d| d.to_xml()).map_err(|e| e.to_string());
    assert!(read().map_err(|e| e.to_string()) == whole, "another result in pieces: {text}");
}

/// Leaving out white space in element content changes nothing else.
fn check_element_whitespace(text: &str, options: &ParseOptions) {
    let skipping = options.clone().skip_element_whitespace(true);
    match (Document::parse_with(text, options), Document::parse_with(text, &skipping)) {
        (Ok(all), Ok(skipped)) => {
            let same = skipped.to_xml() == all.to_xml();
            assert!(same || text.contains("<!DOCTYPE"), "another document without a DTD: {text}");
            let rest = |document: &Document| {
                let nodes = document.root().axis(Axis::Descendant);
                let kept = nodes.filter(|n| n.kind() != NodeKind::Text || !n.string_value().trim().is_empty());
                kept.map(|n| (n.kind(), n.name().cloned(), n.string_value().replace([' ', '\t', '\r', '\n'], "")))
                    .collect::<Vec<_>>()
            };
            assert!(rest(&all) == rest(&skipped), "lost more than white space: {text}");
        }
        (all, skipped) => {
            assert!(all.err().map(|e| e.to_string()) == skipped.err().map(|e| e.to_string()), "another error: {text}");
        }
    }
}

/// A document that refers to external entities, all with the text `entity`.
fn parse_with_entity(entity: &str, options: &ParseOptions) {
    let resolver: Arc<dyn ResourceResolver> = Arc::new(Fuzzed(entity.to_owned()));
    let options = options.clone().resolver(Some(resolver));
    for document in [
        "<!DOCTYPE a SYSTEM 'd'><a>&e;&f;</a>",
        "<!DOCTYPE a [<!ENTITY % n SYSTEM 'n'><!ENTITY f 'f'>%n;]><a x='&f;'>&e;</a>",
        "<!DOCTYPE a [<!ENTITY e SYSTEM 'e'><!ENTITY f 'f'>]><a>&e;</a>",
    ] {
        let skipping = options.clone().skip_unknown_entities(true);
        let complete = Document::parse_with(document, &options);
        // Leaving out entities only matters where some are not known.
        let expected = match (&complete, Document::parse_with(document, &skipping)) {
            (Ok(complete), Ok(skipping)) => {
                skipping.skipped_entities().next().is_none() && complete.to_xml() == skipping.to_xml()
            }
            (Ok(_), Err(_)) => false,
            (Err(e), Ok(_)) => e.code().local_name() == "NMLT0002",
            (Err(_), Err(_)) => true,
        };
        assert!(expected, "different without unknown entities: {document}");
        let Ok(document) = complete else { continue };
        // What was parsed can be written and read again.
        let text = nimloth::serialize_node(&document.root());
        assert!(Document::parse(&text).is_ok(), "{text}");
        document.root().children().for_each(|n| drop(n.base_uri()));
    }
}

const XML_FRAGMENTS: &[&str] = &[
    "<",
    ">",
    "</",
    "/>",
    "&",
    ";",
    "&#",
    "&#x",
    "<![CDATA[",
    "]]>",
    "<!--",
    "-->",
    "<?",
    "?>",
    "'",
    "\"",
    "=",
    "xmlns",
    "xmlns:p",
    ":",
    "<!DOCTYPE",
    "<!ENTITY",
    "%",
    "&e;",
    "\u{0}",
    "\u{FFFF}",
    "\u{1F600}",
    "\r\n",
    "a",
];

const XPATH_SEEDS: &[&str] = &[
    "//*/namespace::*[name()]/..",
    "(//b/namespace-node(), /*/@*)[last()]",
    "//book[@price > 20]/title",
    "for $x in 1 to 5 return $x * $x",
    "(//book)[last()]/ancestor::*[1]",
    "some $a in //author satisfies starts-with($a, 'P')",
    "sum(//book/@price) div count(//book)",
    "string-join(for $b in //book return $b/@id, '-')",
    "xs:decimal('1.5') + 2.5e0 idiv 1",
    "if (.) then 'x' || 1 else ()",
    "//shelf ! (book except book[1]) | /library",
    "subsequence(reverse(1 to 100), 2.5, 3)",
    "'a' cast as xs:integer?",
    "-(1 to 3)[. instance of xs:integer] = 2",
    "xs:dateTime('2002-10-09T11:00:00.5Z') - xs:dateTime('1999-01-01T00:00:00-05:00')",
    "xs:date('2000-01-31') + xs:yearMonthDuration('P1M') - xs:dayTimeDuration('PT36H')",
    "adjust-time-to-timezone(xs:time('24:00:00'), xs:dayTimeDuration('-PT14H'))",
    "xs:duration('P1Y2M3DT4H5M6.789S') = xs:yearMonthDuration('P14M')",
    "parse-ietf-date('Wed, 06 Jun 1994 07:29:35 GMT') - current-dateTime()",
    "xs:base64Binary(xs:hexBinary('0FA1')) || xs:NMTOKENS('a b')[2]",
    "123456789012345678901234567890 * -98765432109876543210.5 idiv 7",
    "let $f := function($x as xs:integer) as xs:integer { $x * 2 } return for-each(1 to 3, $f)",
    "map { 'a': [1, 2], 'b': map { 'c': () } }?a?2 + map:size(map:merge((map{1:2}, map{1:3})))",
    "fold-left(1 to 5, [], function($a, $x) { array:append($a, $x) })?*",
    "sort((3, 1, 2), (), function($x) { -$x }) ! string(?)(.)",
    "function-lookup(xs:QName('fn:substring'), 2)('nimloth', 2) => upper-case()",
    "array:fold-right([1, 2], 0, function($m, $a) { $a + $m }) || apply(concat#2, ['x', 'y'])",
    "filter(1 to 10, function($n) { $n mod 2 = 0 }) => sum()",
    "matches('abcabc', '^(a(b)c)+\\1?$', 'i') and replace('aXbX', '(x)', '[$1]', 'i') = tokenize('a b', ' ')",
    "analyze-string('2024-05-06', '(\\d+)-(\\d+)')//*:group[@nr = 2] ! string()",
    "format-dateTime(current-dateTime(), '[H01]:[m01] [ZN,6] [z]', 'en', (), 'Europe/Paris') || format-time(xs:time('12:00:00Z'), '[H] [ZN]', (), (), 'us')",
    "format-number(1234.5678, '#,##0.00;(#)') || format-integer(42, 'Ww;o') || format-date(current-date(), '[D1o] [MNn] [Y]')",
    "parse-json('{\"a\": [1, {\"b\": null}]}')?a?2 => serialize(map{'method': 'json'})",
    "parse-json('{a: [1, /* b */ ''c'',], $d: \"e\"} // f', map{'liberal': true()}) => serialize(map{'method': 'json'})",
    "xml-to-json(json-to-xml('[1, \"x\", {\"k\": true}]')) || serialize(parse-xml('<a b=\"1\"><c/></a>'), map{'indent': true()})",
    "normalize-unicode('e\u{301}', 'NFC') || encode-for-uri('a b/é') || path(parse-xml('<a><b/></a>')//b)",
    "sort(('cha', 'ca', 'ä'), 'http://www.w3.org/2013/collation/UCA?lang=cs;reorder=Cyrl,Latn')",
    "compare('Straße', 'STRASSE', 'http://www.w3.org/2013/collation/UCA?strength=primary') + random-number-generator(1)?number",
];

const XPATH_TOKENS: &[&str] = &[
    "(",
    ")",
    "[",
    "]",
    ",",
    "$x",
    ".",
    "..",
    "/",
    "//",
    "@",
    "*",
    "+",
    "-",
    "|",
    "||",
    "=",
    "!=",
    "<",
    "<=",
    ">",
    ">=",
    "<<",
    ">>",
    "!",
    "=>",
    "?",
    ":",
    "::",
    "#",
    "{",
    "}",
    "1",
    "1.5",
    "1e3",
    "'s'",
    "\"q\"",
    "div",
    "idiv",
    "mod",
    "to",
    "and",
    "or",
    "eq",
    "ne",
    "lt",
    "is",
    "union",
    "intersect",
    "except",
    "instance of",
    "treat as",
    "cast as",
    "castable as",
    "xs:integer",
    "xs:string?",
    "element()",
    "node()",
    "text()",
    "attribute(*)",
    "child::",
    "ancestor::",
    "preceding::",
    "following-sibling::",
    "self::",
    "for $x in",
    "return",
    "let $x :=",
    "some $x in",
    "satisfies",
    "'(a|b)*?c'",
    "'[^a-z-[aeiou]]+'",
    "'\\p{Lu}{2,}'",
    "'#,##0.0#'",
    "'[Y0001]-[M01]'",
    "matches(.,",
    "replace(.,",
    "tokenize(.,",
    "format-number(.,",
    "parse-json(",
    "serialize(",
    "if (",
    ") then",
    "else",
    "count(",
    "string(",
    "substring(",
    "sum(",
    "max(",
    "concat(",
    "(:",
    ":)",
    "Q{urn:x}y",
    "book",
    "*:a",
    "p:*",
    "map{",
    "function(",
    "9999999999999999999999999999999999999999",
    "xs:date('2000-02-29')",
    "xs:time('24:00:00')",
    "xs:dayTimeDuration('-PT0.5S')",
    "xs:yearMonthDuration('P1Y')",
    "xs:gYear('-0001Z')",
    "xs:hexBinary('00')",
    "'P1D'",
    "'2000-01-01T'",
    "'+14:00'",
    "function($x) {",
    "}",
    "#1",
    "abs#1",
    "?",
    "?*",
    "?a",
    "map {",
    "[",
    "array {",
    "=> $f",
    "(?)",
    "map:get(",
    "array:size(",
    "for-each(",
];

fn mutate(rng: &mut Rng, seed: &str, fragments: &[&str]) -> String {
    let mut chars: Vec<char> = seed.chars().collect();
    for _ in 0..=rng.below(4) {
        let pos = rng.below(chars.len() + 1);
        match rng.below(4) {
            0 => {
                let f: Vec<char> = rng.pick(fragments).chars().collect();
                chars.splice(pos..pos, f);
            }
            1 if pos < chars.len() => {
                let end = (pos + 1 + rng.below(6)).min(chars.len());
                chars.drain(pos..end);
            }
            2 if !chars.is_empty() => {
                let i = rng.below(chars.len());
                let c = chars[i];
                chars.insert(pos.min(chars.len()), c);
            }
            _ => {
                let f: Vec<char> = rng.pick(fragments).chars().collect();
                if pos < chars.len() {
                    chars[pos] = f.first().copied().unwrap_or('x');
                }
            }
        }
    }
    chars.into_iter().collect()
}

fn random_xpath(rng: &mut Rng) -> String {
    let n = 1 + rng.below(12);
    (0..n).map(|_| rng.pick(XPATH_TOKENS)).collect::<Vec<_>>().join(" ")
}

/// `probe KIND DEPTH STACK_KIB`: compiles and evaluates a nested expression
/// on a thread with the given stack, to measure stack use per nesting level.
fn probe(kind: &str, depth: usize, stack_kib: usize) {
    let source = match kind {
        "chain" => vec!["1"; depth].join("+"),
        "parens" => format!("{}1{}", "(".repeat(depth), ")".repeat(depth)),
        "if" => format!("{}1{}", "if (1) then ".repeat(depth), " else 0".repeat(depth)),
        "path" => format!("{}{}", "(/)".to_owned(), "/a".repeat(depth)),
        "minus" => format!("{}1", "-".repeat(depth)),
        "predicate" => format!("1{}", "[1]".repeat(depth)),
        _ => String::new(),
    };
    let handle = std::thread::Builder::new().stack_size(stack_kib * 1024).spawn(move || {
        match XPath::compile(&source).and_then(|e| e.evaluate_without_context()) {
            Ok(_) => "ok".to_owned(),
            Err(e) => format!("error {}", e.code().local_name()),
        }
    });
    match handle.map(|h| h.join()) {
        Ok(Ok(r)) => println!("{kind} depth {depth}: {r}"),
        _ => println!("{kind} depth {depth}: thread failed"),
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("probe") {
        let kind = args.next().unwrap_or_default();
        let depth = args.next().and_then(|a| a.parse().ok()).unwrap_or(10);
        let stack = args.next().and_then(|a| a.parse().ok()).unwrap_or(1024);
        probe(&kind, depth, stack);
        return;
    }
    if first.as_deref() == Some("steps") {
        let problems = steps::run();
        println!("{problems} problem(s) found");
        std::process::exit(i32::from(problems > 0));
    }
    let only = first.clone().filter(|f| {
        matches!(f.as_str(), "schema" | "schematron" | "xinclude" | "xslt" | "streaming" | "joins" | "xquery")
    });
    let mut args = first.filter(|_| only.is_none()).into_iter().chain(args);
    let iterations: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(200_000);
    let seed: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(0x5EED_1234_ABCD);
    let work = move || match only.as_deref() {
        Some("schema") => schema::run(iterations, seed),
        Some("schematron") => schematron::run(iterations, seed),
        Some("xinclude") => xinclude::run(iterations, seed),
        Some("xslt") => xslt::run(iterations, seed),
        Some("streaming") => streaming::run(iterations, seed),
        Some("joins") => joins::run(iterations, seed),
        Some(_) => xquery::run(iterations, seed),
        None => {
            let part = iterations / 10;
            let others =
                [schema::run, schematron::run, xinclude::run, xslt::run, streaming::run, xquery::run, joins::run];
            run(iterations, seed) + others.iter().map(|run| run(part, seed)).sum::<usize>()
        }
    };
    let result = if HAS_THREADS {
        std::thread::Builder::new().stack_size(64 << 20).spawn(work).map(|h| h.join())
    } else {
        Ok(Ok(work()))
    };
    match result {
        Ok(Ok(0)) => println!("no problems found"),
        Ok(Ok(n)) => {
            println!("{n} problem(s) found");
            std::process::exit(1);
        }
        _ => {
            println!("fuzzer crashed");
            std::process::exit(2);
        }
    }
}

/// Whether programs can start threads: not as WebAssembly (tools/wasm/README.md).
const HAS_THREADS: bool = !cfg!(target_family = "wasm");

/// Expressions such as `for $x in 1 to 10000000000000000000 return ()` need a
/// limit of steps to end.
const MAX_STEPS: u64 = 20_000_000;

/// An evaluation with as many steps as it takes must have the same outcome
/// as one without limit; with fewer it must report the limit, and never
/// another error or a wrong result. Nothing is checked if it takes more than
/// [`MAX_STEPS`].
fn check_steps<'a>(evaluation: impl Fn() -> Evaluation<'a>, position: u64) -> Result<(), String> {
    let render = |v: Sequence| v.iter().map(serialize_adaptive).collect::<Vec<_>>().join("\n");
    check_budget(|budget| evaluation().evaluate_within(budget).map(render), position)
}

/// The same for any kind of work.
fn check_budget(work: impl Fn(&WorkBudget) -> Result<String, Error>, position: u64) -> Result<(), String> {
    let render = |outcome: Result<String, Error>| outcome.unwrap_or_else(|e| e.to_string());
    let ample = WorkBudget::new(MAX_STEPS);
    let expected = render(work(&ample));
    let spent = ample.spent();
    if spent >= MAX_STEPS {
        return Ok(());
    }
    let exact = render(work(&WorkBudget::new(spent)));
    if exact != expected {
        return Err(format!("{exact} with {spent} steps instead of {expected}"));
    }
    if spent > 0 {
        let fewer = position % spent;
        let outcome = work(&WorkBudget::new(fewer));
        if !outcome.as_ref().is_err_and(|e| e.is("XPDY0130") && e.category() == ErrorCategory::Limit) {
            return Err(format!("{} with {fewer} of {spent} steps", render(outcome)));
        }
    }
    Ok(())
}

/// The input that is being worked on, and since when.
static CURRENT: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// Watches the inputs, if there are threads.
fn start_watch() {
    if HAS_THREADS {
        std::thread::spawn(watch);
    }
}

/// Ends the program with a report if an input takes far too long.
fn watch() {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let Ok(current) = CURRENT.lock() else { return };
        if let Some((start, input)) = current.as_ref() {
            if start.elapsed() > Duration::from_secs(60) {
                println!("HANG {input:?}");
                std::process::exit(1);
            }
        }
    }
}

fn run(iterations: usize, seed: u64) -> usize {
    start_watch();
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(seed);
    let mut problems = 0;
    let docs: Vec<Document> = XML_SEEDS.iter().filter_map(|s| Document::parse(s).ok()).collect();
    let library = Document::parse(
        "<library><shelf><book id='b1' price='42'><title>A</title><author>P</author></book>\
         <book id='b2' price='7'><title>B</title></book></shelf></library>",
    )
    .ok();
    let limits = EvaluationLimits::default().max_sequence_length(100_000).max_string_length(1 << 20);
    let options = ParseOptions::default().max_entity_expansions(1000).max_expanded_bytes(1 << 20);
    let slow = Duration::from_millis(500);
    for i in 0..iterations {
        let (kind, input) = if i % 8 == 0 {
            let seed_dtd = DTD_SEEDS[rng.below(DTD_SEEDS.len())];
            ("entity", mutate(&mut rng, seed_dtd, DTD_FRAGMENTS))
        } else if i % 2 == 0 {
            let seed_doc = XML_SEEDS[rng.below(XML_SEEDS.len())];
            ("xml", mutate(&mut rng, seed_doc, XML_FRAGMENTS))
        } else if rng.below(2) == 0 {
            let seed_expr = XPATH_SEEDS[rng.below(XPATH_SEEDS.len())];
            ("xpath", mutate(&mut rng, seed_expr, XPATH_TOKENS))
        } else {
            ("xpath", random_xpath(&mut rng))
        };
        let start = Instant::now();
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((start, input.clone()));
        }
        let capped = Cell::new(false);
        // Half of them follow XML 1.1.
        let version = if input.len() % 2 == 1 { XmlVersion::V1_1 } else { XmlVersion::V1_0 };
        let expression = || XPath::builder().xml_version(version);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if kind == "xml" {
                check_validation(&input, &options);
                check_element_whitespace(&input, &options);
                check_reader(&input, &options);
                let position = rng.next();
                check_budget(
                    |budget| {
                        Document::validate_dtd_within(input.as_bytes(), &options, 10, budget)
                            .map(|v| format!("{:?}", v.violations()))
                    },
                    position,
                )?;
                let position = rng.next();
                check_budget(
                    |budget| Document::parse_within(input.as_bytes(), &options, budget).map(|d| d.to_xml()),
                    position,
                )
            } else if kind == "entity" {
                parse_with_entity(&input, &options);
                Ok(())
            } else if let Ok(expr) = expression().compile(&input) {
                let position = rng.next();
                check_budget(|budget| expression().compile_within(&input, budget).map(|e| e.explain()), position)?;
                // What depends on the time or on chance differs between two
                // runs.
                if !input.contains("current-") && !input.contains("random-number") {
                    let position = rng.next();
                    check_steps(|| expr.context().limits(limits.clone()), position)?;
                    if let Some(doc) = docs.first() {
                        check_steps(|| expr.context().document(doc).limits(limits.clone()), position)?;
                    }
                }
                // Every value has the static type, and what was compiled can be analyzed.
                let expected = expr.static_type();
                let check_type = |result: nimloth::Result<Sequence>| {
                    let fits = result.as_ref().map_or(true, |value| expected.matches(value));
                    if fits { Ok(()) } else { Err(format!("a value is not of the static type {expected}")) }
                };
                expr.function_uses().map_err(|e| format!("no uses of functions: {e}"))?;
                let budget = WorkBudget::new(MAX_STEPS);
                if let Some(doc) = &library {
                    check_type(expr.context().document(doc).limits(limits.clone()).evaluate_within(&budget))?;
                }
                capped.set(budget.spent() >= MAX_STEPS);
                for d in &docs {
                    let budget = WorkBudget::new(MAX_STEPS);
                    check_type(expr.context().document(d).limits(limits.clone()).evaluate_within(&budget))?;
                }
                Ok(())
            } else {
                Ok(())
            }
        }));
        let elapsed = start.elapsed();
        if outcome.is_err() {
            problems += 1;
            println!("PANIC [{kind}] {input:?}");
        } else if let Ok(Err(message)) = outcome {
            problems += 1;
            println!("STEPS {message} [{kind}] {input:?}");
        } else if elapsed > slow && !capped.get() {
            problems += 1;
            println!("SLOW {elapsed:?} [{kind}] {input:?}");
        }
    }
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    problems
}
