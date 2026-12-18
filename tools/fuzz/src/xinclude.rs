//! Documents that include others (XInclude).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nimloth::{Axis, Document, Node, ParseOptions, ResourceResolver};

use crate::{Rng, mutate};

const HREFS: &[&str] = &["a.xml", "b.xml", "d/c.xml", "../a.xml", "c.xml", "t", "none", "", "main.xml", "%", "x#y"];
const POINTERS: &[&str] = &[
    "i",
    "j",
    "element(/1)",
    "element(/1/1)",
    "element(/1/2)",
    "element(/1/1/1)",
    "element(i/1)",
    "x(y)element(j)",
    "(",
];
const PARSES: &[&str] = &["xml", "xml", "xml", "text", "text/plain", "a/b+xml", "x"];
const FRAGMENTS: &[&str] = &[
    "<xi:include href='",
    "<xi:fallback>",
    "</xi:fallback>",
    "</xi:include>",
    "<xi:other/>",
    "'/>",
    " xpointer='",
    " fragid='line=1,'",
    " set-xml-id=''",
    " encoding='latin1'",
    " xml:base='d/'",
    " xml:base=''",
    " xml:lang='de'",
    " xmlns:p='urn:r'",
    " xmlns='urn:d'",
    " xmlns=''",
    " l:k='1'",
    "element(",
    ")",
    "/1",
    "'",
    "<",
    ">",
    "t",
];

struct Files(HashMap<String, String>);

impl ResourceResolver for Files {
    fn load(&self, uri: &str, _: Option<&str>) -> nimloth::Result<Option<Vec<u8>>> {
        Ok(self.0.get(uri).map(|text| text.clone().into_bytes()))
    }
}

fn content(rng: &mut Rng, depth: usize, out: &mut String) {
    for _ in 0..rng.below(4) {
        match rng.below(8) {
            0 | 1 if depth > 0 => {
                let name = rng.pick(&["e", "p:e", "f"]);
                let _ = write!(out, "<{name}{}>", attributes(rng));
                content(rng, depth - 1, out);
                let _ = write!(out, "</{name}>");
            }
            2 => out.push_str("<?p d?>"),
            3 => out.push_str("<!--c-->"),
            4 => out.push('t'),
            _ => include(rng, depth, out),
        }
    }
}

fn attributes(rng: &mut Rng) -> String {
    let mut out = String::new();
    for attribute in [
        " xml:id='i'",
        " xml:id='j'",
        " xml:base='d/'",
        " xml:base='http://u/v/'",
        " xml:lang='en'",
        " xml:lang=''",
        " xmlns:p='urn:q'",
        " xmlns='urn:d'",
        " xmlns=''",
        " p:k='1'",
        " xmlns:p1='urn:1'",
    ] {
        let name = attribute.split('=').next().unwrap_or_default();
        if rng.below(8) == 0 && !out.contains(&format!("{name}=")) {
            out.push_str(attribute);
        }
    }
    out
}

fn include(rng: &mut Rng, depth: usize, out: &mut String) {
    let _ = write!(out, "<xi:include href='{}'", rng.pick(HREFS));
    if rng.below(3) == 0 {
        let _ = write!(out, " parse='{}'", rng.pick(PARSES));
    }
    if rng.below(3) == 0 {
        let name = rng.pick(&["xpointer", "fragid"]);
        let _ = write!(out, " {name}='{}'", rng.pick(POINTERS));
    }
    for attribute in [" set-xml-id='n'", " l:k='2'", " p:k='3'", " xml:base='d/'", " xml:lang='fr'", " set-xml-id=''"] {
        let name = attribute.split('=').next().unwrap_or_default();
        if rng.below(10) == 0 && !out.contains(&format!("{name}=")) {
            out.push_str(attribute);
        }
    }
    out.push('>');
    if depth > 0 && rng.below(4) != 0 {
        out.push_str("<xi:fallback>");
        content(rng, depth - 1, out);
        out.push_str("</xi:fallback>");
    }
    out.push_str("</xi:include>");
}

fn document(rng: &mut Rng) -> String {
    let mut out = format!(
        "<a xmlns:xi='http://www.w3.org/2001/XInclude' xmlns:p='urn:p' \
         xmlns:l='http://www.w3.org/2001/XInclude/local-attributes'{}>",
        rng.pick(&["", " xml:id='j'", " xml:lang='de'", " xml:base='d/'"])
    );
    content(rng, 3, &mut out);
    out.push_str("</a>");
    if rng.below(3) == 0 { mutate(rng, &out, FRAGMENTS) } else { out }
}

/// What must be the same after the result was written and read again.
fn description(node: &Node) -> String {
    let name = node.name().map(nimloth::QName::eqname).unwrap_or_default();
    let mut attributes: Vec<String> =
        node.attributes().filter_map(|a| a.name().map(|n| format!("{}={:?}", n.eqname(), a.string_value()))).collect();
    attributes.sort();
    format!("{:?} {name} {attributes:?} {:?}", node.kind(), node.in_scope_namespaces().len())
}

fn check(main: &str, options: &ParseOptions, position: u64) -> Result<bool, String> {
    crate::check_budget(
        |budget| Document::parse_within(main.as_bytes(), options, budget).map(|d| d.to_xml()),
        position,
    )?;
    let Ok(document) = Document::parse_with(main, options) else { return Ok(false) };
    let text = document.to_xml();
    let plain = ParseOptions { xinclude: false, ..options.clone() };
    let again = Document::parse_with(&text, &plain).map_err(|e| format!("{e}: the result is no document: {text}"))?;
    let nodes = |document: &Document| document.root().axis(Axis::Descendant).collect::<Vec<_>>();
    let (nodes, others) = (nodes(&document), nodes(&again));
    if nodes.len() != others.len() {
        return Err(format!("other nodes after writing: {text}"));
    }
    for (node, other) in nodes.iter().zip(&others) {
        let xi = Some("http://www.w3.org/2001/XInclude");
        if node.name().is_some_and(|name| name.is(xi, "include") || name.is(xi, "fallback")) {
            return Err(format!("not included: {text}"));
        }
        if description(node) != description(other) {
            return Err(format!("{} became {}: {text}", description(node), description(other)));
        }
        if node.kind() == nimloth::NodeKind::Element && node.base_uri() != other.base_uri() {
            return Err(format!("the base URI {:?} became {:?}: {text}", node.base_uri(), other.base_uri()));
        }
    }
    Ok(true)
}

pub fn run(iterations: usize, seed: u64) -> usize {
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(seed);
    let (mut problems, mut included) = (0, 0);
    for i in 0..iterations {
        let main = document(&mut rng);
        let names = ["a.xml", "b.xml", "c.xml", "d/c.xml", "t", "main.xml", "d/a.xml"];
        let files: HashMap<String, String> =
            names.iter().map(|name| (format!("http://t/{name}"), document(&mut rng))).collect();
        let options = ParseOptions {
            resolver: Some(Arc::new(Files(files.clone()))),
            document_uri: Some("http://t/main.xml".to_owned()),
            xinclude: true,
            ..ParseOptions::default()
        };
        let position = rng.next();
        let start = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| check(&main, &options, position)));
        let elapsed = start.elapsed();
        let problem = match outcome {
            Err(_) => "PANIC".to_owned(),
            Ok(Err(message)) => message,
            Ok(Ok(_)) if elapsed > Duration::from_secs(5) => format!("SLOW {elapsed:?}"),
            Ok(Ok(done)) => {
                included += usize::from(done);
                continue;
            }
        };
        problems += 1;
        if problems <= 10 {
            println!("--- {problem} (XInclude, iteration {i})\n{main}\n{files:#?}");
        }
    }
    println!("{iterations} documents with inclusions, {included} without error, {problems} problem(s)");
    problems
}
