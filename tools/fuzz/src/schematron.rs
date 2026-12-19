//! Schemas of Schematron. What they find is compared with what XPath says about
//! every node by itself.

use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use nimloth::schematron::{Schema, Validation};
use nimloth::{Document, ErrorCategory, EvaluationLimits, Node, ParseOptions, XPath};

use crate::{Rng, mutate};

/// Patterns that match what `//` and the same text select.
const CONTEXTS: &[&str] =
    &["a", "b", "c", "*", "@x", "@*", "text()", "comment()", "node()", "a/b", "a//c", "b[@x]", "*[b]", "c[. = 't']"];
const TESTS: &[&str] = &[
    "@x",
    "b",
    "true()",
    "false()",
    "count(*) &lt; 2",
    ". = 't'",
    "$v = 1",
    "$v = count(*)",
    "../b",
    "parent::a",
    "string(.) = ''",
    "exists(self::*)",
];
const VALUES: &[&str] = &["1", "2", "count(/*/*)", "count(//c)"];
const FRAGMENTS: &[&str] = &[
    "<rule context='a'>",
    "</rule>",
    "<rule abstract='true' id='r'>",
    "<extends rule='r'/>",
    "<extends rule='q'/>",
    "<pattern is-a='p'/>",
    "<pattern is-a='p'><param name='v' value='b'/></pattern>",
    "<group>",
    "</group>",
    "<pattern>",
    "</pattern>",
    "<let name='v' value='$v'/>",
    "<let name='w' value='1'/>",
    "<assert test='$w'/>",
    "<report test='1' role='$v' flag='$w'>",
    "</report>",
    "<phase id='f'><active pattern='p'/></phase>",
    "<include href='#r'/>",
    "<include href='#p'/>",
    "<include href='x'/>",
    "<name path='..'/>",
    "<value-of select='.'/>",
    "<value-of select='1 div 0'/>",
    "<emph>",
    "</emph>",
    "<x>{1}</x>",
    "<xsl:text xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>t</xsl:text>",
    "<xsl:key xmlns:xsl='http://www.w3.org/1999/XSL/Transform' name='k' match='a' use='1'/>",
    " subject='..'",
    " subject='1'",
    " visit-each='*'",
    " visit-each='1 to 3'",
    " documents='\"#\"'",
    " id='p'",
    " id='r'",
    " abstract='true'",
    " diagnostics='d'",
    "<diagnostics><diagnostic id='d'>t</diagnostic></diagnostics>",
    "<ns prefix='p' uri='u'/>",
    "'",
    "$",
    "<",
    "{",
];

/// Puts whole fragments where they can be, so that most schemas stay
/// well-formed.
fn extend(rng: &mut Rng, text: &str) -> String {
    let mut out = text.to_owned();
    for _ in 0..=rng.below(3) {
        let fragment = rng.pick(FRAGMENTS);
        let ends: Vec<usize> = out.match_indices('>').map(|(i, _)| i).collect();
        let end = ends[rng.below(ends.len())];
        let is_attribute = fragment.starts_with(' ');
        let is_empty = out[..end].ends_with('/');
        out.insert_str(if is_attribute { end - usize::from(is_empty) } else { end + 1 }, fragment);
    }
    out
}

struct Rule {
    context: &'static str,
    value: Option<&'static str>,
    /// Whether it is a report, the test, and whether there is a message.
    checks: Vec<(bool, &'static str, bool)>,
}

struct Pattern {
    is_group: bool,
    value: Option<&'static str>,
    rules: Vec<Rule>,
}

fn maybe(rng: &mut Rng) -> Option<&'static str> {
    (rng.below(3) == 0).then(|| VALUES[rng.below(VALUES.len())])
}

fn patterns(rng: &mut Rng) -> Vec<Pattern> {
    let rule = |rng: &mut Rng| Rule {
        context: CONTEXTS[rng.below(CONTEXTS.len())],
        value: maybe(rng),
        checks: (0..rng.below(4))
            .map(|_| (rng.below(3) == 0, TESTS[rng.below(TESTS.len())], rng.below(4) != 0))
            .collect(),
    };
    let pattern = |rng: &mut Rng| Pattern {
        is_group: rng.below(4) == 0,
        value: maybe(rng),
        rules: (0..rng.below(5)).map(|_| rule(rng)).collect(),
    };
    (0..=rng.below(3)).map(|_| pattern(rng)).collect()
}

fn schema(global: &str, patterns: &[Pattern]) -> String {
    let variable = |value: Option<&str>| value.map(|v| format!("<let name='v' value='{v}'/>")).unwrap_or_default();
    let mut out =
        format!("<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt3'>{}", variable(Some(global)));
    for pattern in patterns {
        let name = if pattern.is_group { "group" } else { "pattern" };
        let _ = write!(out, "<{name}>{}", variable(pattern.value));
        for rule in &pattern.rules {
            let _ = write!(out, "<rule context=\"{}\">{}", rule.context, variable(rule.value));
            for (is_report, test, has_message) in &rule.checks {
                let name = if *is_report { "report" } else { "assert" };
                let _ = write!(
                    out,
                    "<{name} test=\"{test}\">{}</{name}>",
                    if *has_message { "<value-of select='$v'/>" } else { "" }
                );
            }
            out.push_str("</rule>");
        }
        let _ = write!(out, "</{name}>");
    }
    out.push_str("</schema>");
    out
}

fn content(rng: &mut Rng, depth: usize, out: &mut String) {
    for _ in 0..rng.below(4) {
        match rng.below(6) {
            0 => out.push('t'),
            1 => out.push_str("<!--c-->"),
            _ if depth > 0 => {
                let name = rng.pick(&["a", "b", "c"]);
                let _ = write!(out, "<{name}{}>", rng.pick(&["", "", " x='1'", " x='2' y=''"]));
                content(rng, depth - 1, out);
                let _ = write!(out, "</{name}>");
            }
            _ => {}
        }
    }
}

fn select(expression: &str, context: &Node, variable: &str) -> nimloth::Result<nimloth::Sequence> {
    let expression = expression.replace("&lt;", "<");
    let compiled = XPath::builder().variable("v")?.compile(&expression)?;
    let value = XPath::compile(variable)?.context().item(context.clone()).evaluate()?;
    compiled.context().item(context.clone()).variable("v", value)?.evaluate()
}

/// What the rules find, the slow way.
fn expected(global: &str, patterns: &[Pattern], document: &Document) -> nimloth::Result<Vec<String>> {
    let root = document.root();
    let mut found = Vec::new();
    let nodes: Vec<Node> = select("//(. | @*)", &root, "0")?.iter().filter_map(|i| i.as_node().cloned()).collect();
    for pattern in patterns {
        let mut matches = Vec::new();
        for rule in &pattern.rules {
            let selected = select(&format!("//{}", rule.context), &root, "0")?;
            matches.push(selected.iter().filter_map(|i| i.as_node().cloned()).collect::<Vec<_>>());
        }
        let mut visits = Vec::new();
        if pattern.is_group {
            for (rule, matches) in pattern.rules.iter().zip(&matches) {
                visits.extend(nodes.iter().filter(|n| matches.contains(n)).map(|n| (rule, n)));
            }
        } else {
            for node in &nodes {
                let first = pattern.rules.iter().zip(&matches).find(|(_, matches)| matches.contains(node));
                visits.extend(first.map(|(rule, _)| (rule, node)));
            }
        }
        for (rule, node) in visits {
            // All values are the same for every context.
            let variable = rule.value.or(pattern.value).unwrap_or(global);
            for (is_report, test, has_message) in &rule.checks {
                let is_true = select(&format!("boolean({test})"), node, variable)?;
                if is_true.first().is_some_and(|i| i.string_value().is_ok_and(|t| t == "true")) == *is_report {
                    let text = select(
                        if *has_message { "concat(path(.), ' ', $v)" } else { "concat(path(.), ' ')" },
                        node,
                        variable,
                    )?;
                    found.push(text.first().map_or(Ok(String::new()), nimloth::Item::string_value)?);
                }
            }
        }
    }
    Ok(found)
}

fn compare(global: &str, patterns: &[Pattern], schema: &str, document: &Document) -> Result<(), String> {
    let schema = Schema::parse(schema).map_err(|e| format!("not compiled: {e}"))?;
    let report = schema.validate(&document.root()).map_err(|e| format!("not validated: {e}"))?;
    let found: Vec<String> = report.findings().iter().map(|f| format!("{} {}", f.location(), f.message())).collect();
    let expected = expected(global, patterns, document).map_err(|e| format!("no expectation: {e}"))?;
    if found == expected { Ok(()) } else { Err(format!("found {found:?}\ninstead of {expected:?}")) }
}

/// Anything goes, but reports must be well-formed, and limits errors.
fn check(schema: &str, document: &Document, position: u64) -> Result<bool, String> {
    let options = ParseOptions::default().document_uri("urn:s".to_owned());
    let Ok(source) = Document::parse_with(schema, &options) else { return Ok(false) };
    let Ok(schema) = Schema::builder().max_steps(1_000_000).compile(&source.root()) else { return Ok(false) };
    let run = |steps| {
        let limits = EvaluationLimits::default().max_steps(steps).max_sequence_length(100_000);
        Validation::new(&schema).limits(limits).run(&document.root())
    };
    if let Err(e) = run(position % 2000) {
        if e.category() == ErrorCategory::Limit && !e.is("XPDY0130") {
            return Err(format!("the limit is the error {e}"));
        }
    }
    let Ok(report) = run(1_000_000) else { return Ok(false) };
    let svrl = Document::from(report.to_svrl().map_err(|e| format!("no SVRL: {e}"))?);
    let again = Document::parse(&svrl.to_xml()).map_err(|e| format!("{e}: {}", svrl.to_xml()))?;
    let count = |document: &Document, name: &str| {
        let count = select(&format!("count(/*/*:{name})"), &document.root(), "0");
        count.ok().and_then(|c| c.first().and_then(|c| c.string_value().ok())).and_then(|c| c.parse::<usize>().ok())
    };
    let findings = count(&again, "failed-assert").zip(count(&again, "successful-report")).map(|(a, b)| a + b);
    if findings != Some(report.findings().len()) || count(&again, "fired-rule") != Some(report.fired_rules()) {
        return Err(format!("SVRL has something else: {}", svrl.to_xml()));
    }
    Ok(true)
}

pub fn run(iterations: usize, seed: u64) -> usize {
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(seed);
    let (mut problems, mut validated) = (0, 0);
    for i in 0..iterations {
        let mut source = "<a>".to_owned();
        content(&mut rng, 4, &mut source);
        source.push_str("</a>");
        let Ok(document) = Document::parse(&source) else { continue };
        let patterns = patterns(&mut rng);
        let global = VALUES[rng.below(VALUES.len())];
        let text = schema(global, &patterns);
        let mutated = match i % 4 {
            1 => Some(mutate(&mut rng, &text, FRAGMENTS)),
            3 => Some(extend(&mut rng, &text)),
            _ => None,
        };
        let position = rng.next();
        let start = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| match &mutated {
            Some(text) => check(text, &document, position),
            None => compare(global, &patterns, &text, &document).map(|()| true),
        }));
        let elapsed = start.elapsed();
        let problem = match outcome {
            Err(_) => "PANIC".to_owned(),
            Ok(Err(message)) => message,
            Ok(Ok(_)) if elapsed > Duration::from_secs(5) => format!("SLOW {elapsed:?}"),
            Ok(Ok(done)) => {
                validated += usize::from(done);
                continue;
            }
        };
        problems += 1;
        if problems <= 10 {
            println!("--- {problem} (Schematron, iteration {i})\n{}\n{source}", mutated.unwrap_or(text));
        }
    }
    println!("{iterations} schemas of Schematron, {validated} of them used, {problems} problem(s)");
    problems
}
