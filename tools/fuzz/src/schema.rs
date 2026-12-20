//! Fuzzing of XML Schema.
//!
//! Content models are checked against an independent oracle: occurrence
//! ranges are unrolled and the positions of the resulting expression form
//! an automaton (Glushkov's construction). Validity, unique particle
//! attribution and restriction must agree with it. Schemas and documents
//! that use every feature are mutated to look for panics and slow inputs.
//! What the schema reader accepts must be valid against the schema for
//! schema documents, and what it calls malformed must not be.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fmt::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use nimloth::{
    Document, DocumentReader, Node, NodeKind, ParseOptions, Schema, StreamedDocument, ValidationOptions, WorkBudget,
};
use nimloth_xdm::node::construct::XSLT;
use nimloth_xsd::{NodeValidation, ValidationCodes, Violation};

use crate::Rng;

const NAMES: [&str; 3] = ["a", "b", "c"];

/// A random particle. Leaves are numbered to tell particles apart.
#[derive(Clone, Debug)]
struct Particle {
    min: usize,
    max: Option<usize>,
    term: Term,
}

#[derive(Clone, Debug)]
enum Term {
    Element(usize),
    Any,
    Sequence(Vec<Particle>),
    Choice(Vec<Particle>),
}

fn occurs(rng: &mut Rng) -> (usize, Option<usize>) {
    match rng.below(10) {
        0..=3 => (1, Some(1)),
        4 | 5 => (0, Some(1)),
        6 => (0, None),
        7 => (1, None),
        8 => {
            let min = rng.below(3);
            (min, Some(min + rng.below(3)))
        }
        _ => (2, None),
    }
}

fn particle(rng: &mut Rng, depth: usize, wildcards: bool) -> Particle {
    let (min, max) = occurs(rng);
    let term = if depth == 0 || rng.below(3) == 0 {
        if wildcards && rng.below(6) == 0 { Term::Any } else { Term::Element(rng.below(NAMES.len())) }
    } else {
        let items = (0..1 + rng.below(3)).map(|_| particle(rng, depth - 1, wildcards)).collect();
        if rng.below(2) == 0 { Term::Sequence(items) } else { Term::Choice(items) }
    };
    Particle { min, max, term }
}

/// Whether the particle contains a choice without any alternative: what
/// follows it can never be reached.
fn is_dead(p: &Particle) -> bool {
    match &p.term {
        Term::Element(_) | Term::Any => false,
        Term::Sequence(items) => items.iter().any(is_dead),
        Term::Choice(items) => items.iter().all(|i| i.max == Some(0)) || items.iter().any(is_dead),
    }
}

fn group(rng: &mut Rng, depth: usize, wildcards: bool) -> Particle {
    loop {
        let p = particle(rng, depth, wildcards);
        if matches!(p.term, Term::Sequence(_) | Term::Choice(_)) && !is_dead(&p) {
            return p;
        }
    }
}

/// A variation that often is a restriction of `p`.
fn vary(rng: &mut Rng, p: &Particle) -> Particle {
    let mut p = p.clone();
    match rng.below(8) {
        0 => (p.min, p.max) = occurs(rng),
        1 if p.max.is_none_or(|m| m > p.min) => p.min += 1,
        2 => p.max = Some(p.max.map_or(p.min + 1, |m| m.max(p.min + 1) - 1).max(p.min)),
        _ => {}
    }
    match &mut p.term {
        Term::Choice(items) => {
            if items.len() > 1 && rng.below(3) == 0 {
                let i = rng.below(items.len());
                items.remove(i);
            }
            *items = items.iter().map(|i| vary(rng, i)).collect();
        }
        Term::Sequence(items) => {
            if rng.below(8) == 0 {
                let i = rng.below(items.len());
                items.remove(i);
            }
            *items = items.iter().map(|i| vary(rng, i)).collect();
        }
        Term::Any if rng.below(2) == 0 => p.term = Term::Element(rng.below(NAMES.len())),
        _ => {}
    }
    p
}

fn render(p: &Particle, out: &mut String) {
    let max = p.max.map_or_else(|| "unbounded".to_owned(), |m| m.to_string());
    let occurs = format!("minOccurs='{}' maxOccurs='{max}'", p.min);
    let _ = match &p.term {
        Term::Element(n) => write!(out, "<xs:element name='{}' {occurs}/>", NAMES[*n]),
        Term::Any => write!(out, "<xs:any processContents='skip' {occurs}/>"),
        Term::Sequence(items) | Term::Choice(items) => {
            let name = if matches!(p.term, Term::Choice(_)) { "choice" } else { "sequence" };
            let _ = write!(out, "<xs:{name} {occurs}>");
            for i in items {
                render(i, out);
            }
            write!(out, "</xs:{name}>")
        }
    };
}

/// The positions of an unrolled content model.
#[derive(Default)]
struct Automaton {
    /// Per position: the particle and the element name (`None`: any).
    positions: Vec<(usize, Option<usize>)>,
    follow: Vec<BTreeSet<usize>>,
}

/// What the construction needs to know about a part of the expression.
#[derive(Clone)]
struct Part {
    nullable: bool,
    first: BTreeSet<usize>,
    last: BTreeSet<usize>,
}

impl Part {
    fn empty() -> Part {
        Part { nullable: true, first: BTreeSet::new(), last: BTreeSet::new() }
    }
}

impl Automaton {
    fn join(&mut self, a: &Part, b: &Part) -> Part {
        for l in &a.last {
            self.follow[*l].extend(&b.first);
        }
        let mut out = Part { nullable: a.nullable && b.nullable, first: a.first.clone(), last: b.last.clone() };
        if a.nullable {
            out.first.extend(&b.first);
        }
        if b.nullable {
            out.last.extend(&a.last);
        }
        out
    }

    /// Adds `p`; `number` counts the leaves of the original model.
    fn add(&mut self, p: &Particle, number: &mut usize) -> Part {
        let start = *number;
        let mut out = Part::empty();
        for _ in 0..p.min {
            *number = start;
            let next = self.term(&p.term, number);
            out = self.join(&out, &next);
        }
        match p.max {
            None => {
                *number = start;
                let mut repeated = self.term(&p.term, number);
                for l in &repeated.last {
                    self.follow[*l].extend(&repeated.first);
                }
                repeated.nullable = true;
                out = self.join(&out, &repeated);
            }
            Some(max) => {
                // x{0,3} is (x(x(x)?)?)?
                let mut optional = Part::empty();
                for _ in p.min..max {
                    *number = start;
                    let inner = self.term(&p.term, number);
                    optional = self.join(&inner, &optional);
                    optional.nullable = true;
                }
                out = self.join(&out, &optional);
            }
        }
        if p.max == Some(0) {
            self.skip(&p.term, number);
        }
        out
    }

    fn skip(&self, term: &Term, number: &mut usize) {
        match term {
            Term::Element(_) | Term::Any => *number += 1,
            Term::Sequence(items) | Term::Choice(items) => items.iter().for_each(|i| self.skip(&i.term, number)),
        }
    }

    fn term(&mut self, term: &Term, number: &mut usize) -> Part {
        match term {
            Term::Element(_) | Term::Any => {
                let name = match term {
                    Term::Element(n) => Some(*n),
                    _ => None,
                };
                self.positions.push((*number, name));
                self.follow.push(BTreeSet::new());
                *number += 1;
                let set = BTreeSet::from([self.positions.len() - 1]);
                Part { nullable: false, first: set.clone(), last: set }
            }
            Term::Sequence(items) => {
                let mut out = Part::empty();
                for i in items {
                    let next = self.add(i, number);
                    out = self.join(&out, &next);
                }
                out
            }
            Term::Choice(items) => {
                let mut out = Part { nullable: false, first: BTreeSet::new(), last: BTreeSet::new() };
                for i in items {
                    // maxOccurs="0" means that there is no such particle.
                    if i.max == Some(0) {
                        self.skip(&i.term, number);
                        continue;
                    }
                    let next = self.add(i, number);
                    out.nullable |= next.nullable;
                    out.first.extend(next.first);
                    out.last.extend(next.last);
                }
                out
            }
        }
    }

    fn ambiguous(&self, set: &BTreeSet<usize>) -> bool {
        set.iter().any(|i| {
            set.iter()
                .any(|j| self.positions[*i].0 != self.positions[*j].0 && self.positions[*i].1 == self.positions[*j].1)
        })
    }
}

struct Oracle {
    automaton: Automaton,
    whole: Part,
}

impl Oracle {
    fn new(p: &Particle) -> Oracle {
        let mut automaton = Automaton::default();
        let whole = automaton.add(p, &mut 0);
        Oracle { automaton, whole }
    }

    /// Whether two particles compete (§3.8.6.4): some sequence of elements
    /// has two paths that differ only in the last particle.
    fn ambiguous(&self) -> bool {
        let mut seen = HashSet::from([self.whole.first.clone()]);
        let mut pending = vec![self.whole.first.clone()];
        while let Some(set) = pending.pop() {
            if self.automaton.ambiguous(&set) {
                return true;
            }
            let particles: BTreeSet<usize> = set.iter().map(|p| self.automaton.positions[*p].0).collect();
            for particle in particles {
                let same = set.iter().filter(|p| self.automaton.positions[**p].0 == particle);
                let next: BTreeSet<usize> = same.flat_map(|p| self.automaton.follow[*p].iter().copied()).collect();
                if seen.insert(next.clone()) {
                    pending.push(next);
                }
            }
        }
        false
    }

    fn start(&self) -> (BTreeSet<usize>, bool) {
        (self.whole.first.clone(), self.whole.nullable)
    }

    /// The positions after one more element, and whether it may be the
    /// last; name 3 stands for an undeclared element. Elements take
    /// precedence over wildcards.
    fn step(&self, candidates: &BTreeSet<usize>, letter: usize) -> Option<(BTreeSet<usize>, bool)> {
        let matching = |name: Option<usize>| -> Vec<usize> {
            candidates.iter().copied().filter(|p| self.automaton.positions[*p].1 == name).collect()
        };
        let mut matched = matching(Some(letter));
        if matched.is_empty() {
            matched = matching(None);
        }
        let accepting = matched.iter().any(|p| self.whole.last.contains(p));
        let next = matched.iter().flat_map(|p| self.automaton.follow[*p].iter().copied()).collect();
        (!matched.is_empty()).then_some((next, accepting))
    }

    /// A word that this model accepts and `other` does not.
    fn counterexample(&self, other: &Oracle) -> Option<Vec<usize>> {
        let start = (self.start(), Some(other.start()));
        let mut seen = HashSet::from([start.clone()]);
        let mut pending = VecDeque::from([(start, Vec::new())]);
        while let Some(((own, others), word)) = pending.pop_front() {
            if own.1 && !others.as_ref().is_some_and(|o| o.1) {
                return Some(word);
            }
            for letter in 0..=NAMES.len() {
                let Some(next) = self.step(&own.0, letter) else { continue };
                let pair = (next, others.as_ref().and_then(|o| other.step(&o.0, letter)));
                if seen.insert(pair.clone()) {
                    let mut word = word.clone();
                    word.push(letter);
                    pending.push_back((pair, word));
                }
            }
        }
        None
    }

    /// Whether the model accepts `word`.
    fn accepts(&self, word: &[usize]) -> bool {
        let mut state = self.start();
        for letter in word {
            match self.step(&state.0, *letter) {
                Some(next) => state = next,
                None => return false,
            }
        }
        state.1
    }
}

fn words(length: usize) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new()];
    let mut from = 0;
    for _ in 0..length {
        let to = out.len();
        for i in from..to {
            for letter in 0..=NAMES.len() {
                let mut word = out[i].clone();
                word.push(letter);
                out.push(word);
            }
        }
        from = to;
    }
    out
}

fn instance(root: &str, word: &[usize]) -> String {
    let children: String = word.iter().map(|w| format!("<{}/>", NAMES.get(*w).unwrap_or(&"z"))).collect();
    format!("<{root}>{children}</{root}>")
}

fn wrap(body: &str) -> String {
    format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{body}</xs:schema>")
}

fn is_valid(schema: &Schema, text: &str) -> Result<bool, String> {
    let document = Document::parse(text).map_err(|e| e.to_string())?;
    schema.assess(&document, &ValidationOptions::default()).map(|v| v.is_valid()).map_err(|e| e.to_string())
}

/// Compares validity and unique particle attribution with the oracle.
fn check_model(rng: &mut Rng, words: &[Vec<usize>]) -> Result<(), String> {
    let model = group(rng, 2, true);
    let oracle = Oracle::new(&model);
    let mut body = String::new();
    render(&model, &mut body);
    let text = wrap(&format!("<xs:element name='r'><xs:complexType>{body}</xs:complexType></xs:element>"));
    let schema = match Schema::parse(&text) {
        Ok(_) if oracle.ambiguous() => return Err(format!("ambiguous model accepted: {body}")),
        Ok(s) => s,
        Err(e) if e.message().starts_with("cos-nonambig") => {
            return if oracle.ambiguous() { Ok(()) } else { Err(format!("model rejected: {e}: {body}")) };
        }
        Err(e) => return Err(format!("{e}: {body}")),
    };
    for _ in 0..40 {
        let word: Vec<usize> = if rng.below(2) == 0 {
            words[rng.below(words.len())].clone()
        } else {
            (0..rng.below(12)).map(|_| rng.below(NAMES.len())).collect()
        };
        let text = instance("r", &word);
        if is_valid(&schema, &text)? != oracle.accepts(&word) {
            return Err(format!("the oracle says {} for {text} with {body}", oracle.accepts(&word)));
        }
    }
    Ok(())
}

/// Compares the restriction check with the languages of both models.
fn check_restriction(rng: &mut Rng, accepted: &mut usize) -> Result<(), String> {
    let base = group(rng, 2, true);
    let derived = if rng.below(4) == 0 { group(rng, 2, true) } else { vary(rng, &base) };
    let (base_oracle, derived_oracle) = (Oracle::new(&base), Oracle::new(&derived));
    if is_dead(&derived) || base_oracle.ambiguous() || derived_oracle.ambiguous() {
        return Ok(());
    }
    let (mut b, mut d) = (String::new(), String::new());
    render(&base, &mut b);
    render(&derived, &mut d);
    let text = wrap(&format!(
        "<xs:complexType name='b'>{b}</xs:complexType><xs:complexType name='d'><xs:complexContent>\
         <xs:restriction base='b'>{d}</xs:restriction></xs:complexContent></xs:complexType>"
    ));
    let counterexample = derived_oracle.counterexample(&base_oracle);
    match (Schema::parse(&text), counterexample) {
        (Ok(_), Some(word)) => {
            Err(format!("restriction accepted, but {} tells them apart: {b} / {d}", instance("r", &word)))
        }
        (Ok(_), None) => {
            *accepted += 1;
            Ok(())
        }
        // Wildcards also matter for how strictly elements are bound.
        (Err(e), None) if e.message().starts_with("cos-content") && !text.contains("xs:any ") => {
            Err(format!("restriction rejected without a reason: {e}: {b} / {d}"))
        }
        (Err(e), _) if e.message().starts_with("cos-content") || e.message().starts_with("derivation-ok") => Ok(()),
        (Err(e), _) => Err(format!("{e}: {b} / {d}")),
    }
}

const SCHEMA: &str = r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:t" elementFormDefault="qualified">
 <xs:notation name="n" public="p"/>
 <xs:simpleType name="code"><xs:restriction base="xs:string"><xs:pattern value="[A-Z]{2,3}\d*"/><xs:maxLength value="6"/></xs:restriction></xs:simpleType>
 <xs:simpleType name="sizes"><xs:list itemType="t:size"/></xs:simpleType>
 <xs:simpleType name="size"><xs:union memberTypes="xs:int xs:boolean"><xs:simpleType><xs:restriction base="xs:token"><xs:enumeration value="small"/><xs:enumeration value="big"/></xs:restriction></xs:simpleType></xs:union></xs:simpleType>
 <xs:simpleType name="few"><xs:restriction base="t:sizes"><xs:minLength value="1"/><xs:maxLength value="3"/></xs:restriction></xs:simpleType>
 <xs:simpleType name="amount"><xs:restriction base="xs:decimal"><xs:minInclusive value="0"/><xs:maxExclusive value="1000"/><xs:fractionDigits value="2"/><xs:assertion test="$value ne 13"/></xs:restriction></xs:simpleType>
 <xs:simpleType name="day"><xs:restriction base="xs:date"><xs:explicitTimezone value="optional"/><xs:minInclusive value="2000-01-01"/></xs:restriction></xs:simpleType>
 <xs:attributeGroup name="common"><xs:attribute name="id" type="xs:ID"/><xs:attribute name="ref" type="xs:IDREFS"/><xs:anyAttribute namespace="##other" processContents="lax"/></xs:attributeGroup>
 <xs:group name="body"><xs:sequence><xs:element name="code" type="t:code"/><xs:element name="size" type="t:few" minOccurs="0" maxOccurs="2"/></xs:sequence></xs:group>
 <xs:complexType name="item"><xs:sequence><xs:group ref="t:body"/><xs:element name="price" type="t:price" nillable="true" minOccurs="0"/></xs:sequence><xs:attributeGroup ref="t:common"/><xs:attribute name="kind" type="xs:NMTOKEN" default="plain" inheritable="true"/></xs:complexType>
 <xs:complexType name="price"><xs:simpleContent><xs:extension base="t:amount"><xs:attribute name="cur" type="xs:string" fixed="EUR"/></xs:extension></xs:simpleContent></xs:complexType>
 <xs:complexType name="dated"><xs:complexContent><xs:extension base="t:item"><xs:sequence><xs:element name="day" type="t:day" default="2020-02-02"/></xs:sequence><xs:assert test="t:day lt xs:date('2100-01-01')"/></xs:extension></xs:complexContent></xs:complexType>
 <xs:complexType name="short"><xs:complexContent><xs:restriction base="t:item"><xs:sequence><xs:element name="code" type="t:code"/></xs:sequence><xs:attribute name="kind" type="xs:NMTOKEN" use="required" inheritable="true"/></xs:restriction></xs:complexContent></xs:complexType>
 <xs:complexType name="bag"><xs:all><xs:element name="x" type="xs:int" maxOccurs="3"/><xs:element name="y" type="xs:QName" minOccurs="0"/><xs:any namespace="##other" processContents="lax" minOccurs="0"/></xs:all></xs:complexType>
 <xs:element name="thing" type="t:item" abstract="true"/>
 <xs:element name="dated" type="t:dated" substitutionGroup="t:thing"/>
 <xs:element name="item" type="t:item" substitutionGroup="t:thing"><xs:alternative test="@kind = 'short'" type="t:short"/><xs:alternative type="t:item"/></xs:element>
 <xs:element name="root"><xs:complexType mixed="true"><xs:openContent mode="interleave"><xs:any namespace="urn:o" processContents="skip"/></xs:openContent><xs:sequence><xs:element ref="t:thing" minOccurs="0" maxOccurs="unbounded"/><xs:element name="bag" type="t:bag" minOccurs="0"/><xs:any notQName="##defined ##definedSibling" namespace="##targetNamespace" processContents="lax" minOccurs="0"/></xs:sequence></xs:complexType>
  <xs:key name="k"><xs:selector xpath="t:item|t:dated"/><xs:field xpath="t:code"/></xs:key>
  <xs:unique name="u"><xs:selector xpath=".//t:price"/><xs:field xpath="."/><xs:field xpath="@cur"/></xs:unique>
  <xs:keyref name="r" refer="t:k"><xs:selector xpath="t:bag/t:x"/><xs:field xpath="@to"/></xs:keyref>
 </xs:element>
</xs:schema>"###;

const INSTANCE: &str = r#"<t:root xmlns:t="urn:t" xmlns:o="urn:o" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">text<t:item id="a" ref="b"><t:code>AB1</t:code><t:size>1 big true</t:size><t:price>9.50</t:price></t:item><o:x/><t:item kind="short"><t:code>ABC</t:code></t:item><t:dated id="b" o:y="z"><t:code>XY</t:code><t:price xsi:nil="true"/><t:day/></t:dated><t:item xsi:type="t:dated"><t:code>QQ</t:code><t:day>2001-01-01</t:day></t:item><t:bag><t:y>t:q</t:y><t:x>3</t:x></t:bag><t:other/></t:root>"#;

const VALUES: &[&str] = &[
    "0",
    "1",
    "-1",
    "5",
    "unbounded",
    "999999999999",
    "",
    " ",
    "a",
    "x",
    "*",
    ".",
    "@a",
    ".//t:item",
    "t:item/@id",
    "t:item",
    "t:thing",
    "t:code",
    "t:size",
    "t:sizes",
    "t:price",
    "t:body",
    "t:common",
    "t:k",
    "t:nope",
    "q:name",
    "xs:int",
    "xs:string",
    "xs:anyType",
    "xs:anySimpleType",
    "xs:anyAtomicType",
    "xs:error",
    "xs:NOTATION",
    "xs:ENTITY",
    "xs:QName",
    "xs:ID",
    "xs:IDREFS",
    "xs:dateTimeStamp",
    "true",
    "false",
    "#all",
    "extension restriction",
    "substitution",
    "##any",
    "##other",
    "##local ##targetNamespace",
    "##defined",
    "strict",
    "lax",
    "skip",
    "required",
    "prohibited",
    "optional",
    "qualified",
    "interleave",
    "suffix",
    "none",
    "[a-z",
    "(a|b)*",
    "(a*)*b",
    "\\p{Lu}{2}",
    "2000-01-01",
    "NaN",
    "INF",
    "1.50",
    "count(*) gt 1",
    "$value = 1",
    "1 to 999999999",
    "//t:item = .",
    "1.1",
    "urn:t",
    "urn:o",
    "short",
    "b a",
];

const ELEMENTS: &[&str] = &[
    "element",
    "attribute",
    "complexType",
    "simpleType",
    "sequence",
    "choice",
    "all",
    "group",
    "attributeGroup",
    "any",
    "anyAttribute",
    "restriction",
    "extension",
    "complexContent",
    "simpleContent",
    "list",
    "union",
    "assert",
    "assertion",
    "alternative",
    "key",
    "keyref",
    "unique",
    "selector",
    "field",
    "openContent",
    "pattern",
    "enumeration",
    "length",
    "minLength",
    "maxInclusive",
    "minExclusive",
    "totalDigits",
    "whiteSpace",
    "explicitTimezone",
    "annotation",
    "notation",
    "item",
    "code",
    "price",
    "bag",
    "x",
    "day",
];

const ATTRIBUTES: &[&str] = &[
    "name",
    "type",
    "ref",
    "base",
    "minOccurs",
    "maxOccurs",
    "value",
    "fixed",
    "default",
    "use",
    "mixed",
    "abstract",
    "final",
    "block",
    "nillable",
    "substitutionGroup",
    "processContents",
    "namespace",
    "notNamespace",
    "notQName",
    "targetNamespace",
    "form",
    "test",
    "xpath",
    "refer",
    "mode",
    "itemType",
    "memberTypes",
    "inheritable",
    "xpathDefaultNamespace",
    "defaultAttributesApply",
    "id",
    "kind",
    "xsi:type",
    "xsi:nil",
];

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// Serializes the tree with, on average, `1 / rarity` changes per node.
fn mutate_tree(rng: &mut Rng, node: &Node, rarity: usize, root: bool, out: &mut String) {
    if node.kind() != NodeKind::Element {
        let text = if rng.below(rarity) == 0 { rng.pick(VALUES).to_owned() } else { node.string_value() };
        out.push_str(&escape(&text));
        return;
    }
    if !root {
        match rng.below(rarity) {
            0 => return,
            1 if rarity > 1 => mutate_tree(rng, node, rarity, true, out),
            _ => {}
        }
    }
    let Some(name) = node.name() else { return };
    let name = match (name.prefix(), rng.below(rarity)) {
        (Some(p), 0) if !root => format!("{p}:{}", rng.pick(ELEMENTS)),
        _ => name.lexical(),
    };
    let _ = write!(out, "<{name}");
    for (prefix, uri) in node.in_scope_namespaces() {
        if let Some(p) = prefix.filter(|p| root && p != "xml") {
            let _ = write!(out, " xmlns:{p}=\"{uri}\"");
        }
    }
    if root {
        out.push_str(" xmlns:z=\"urn:z\"");
    }
    let mut used = HashSet::new();
    let mut put = |name: String, value: &str, out: &mut String| {
        if used.insert(name.clone()) {
            let _ = write!(out, " {name}=\"{}\"", escape(value));
        }
    };
    for a in node.attributes() {
        let Some(name) = a.name() else { continue };
        match rng.below(rarity) {
            0 => {}
            1 | 2 if rarity > 2 => put(name.lexical(), rng.pick(VALUES), out),
            _ => put(name.lexical(), &a.string_value(), out),
        }
    }
    if rng.below(rarity) == 0 {
        let name = rng.pick(ATTRIBUTES);
        // The schema itself does not declare the prefix xsi.
        if !name.contains(':') || node.lookup_namespace(Some("xsi")).is_some() {
            put(name.to_owned(), rng.pick(VALUES), out);
        }
    }
    out.push('>');
    for child in node.children() {
        mutate_tree(rng, &child, rarity, false, out);
    }
    let _ = write!(out, "</{name}>");
}

fn mutated(rng: &mut Rng, seed: &Document, rarity: usize) -> String {
    let mut out = String::new();
    if let Some(root) = seed.root().children().next() {
        mutate_tree(rng, &root, rarity, true, &mut out);
    }
    out
}

/// Validates mutated documents. The typed copy of a valid document must be
/// valid again.
fn check_instance(schema: &Schema, text: &str) -> Result<bool, String> {
    let Ok(document) = Document::parse(text) else { return Err("the mutated document does not parse".to_owned()) };
    let Ok(validation) = schema.assess(&document, &ValidationOptions::default()) else { return Ok(false) };
    // A step limit can only lead to its error, never to another judgement.
    for max_steps in [text.len() as u64 / 40, text.len() as u64 / 8, 1_000_000] {
        match schema.assess(&document, &ValidationOptions::default().max_steps(max_steps)) {
            Err(e) if e.is("XPDY0130") => {}
            Ok(v) if v.violations() == validation.violations() => {}
            other => return Err(format!("{other:?} with {max_steps} steps instead of {validation:?}")),
        }
    }
    check_reading(schema, text, &document)?;
    check_violations(schema, text, validation.violations())?;
    if !validation.is_valid() {
        return Ok(false);
    }
    let typed = validation.into_document().map_err(|e| e.to_string())?;
    let again = Document::parse(&typed.to_xml()).map_err(|e| format!("the typed copy does not parse: {e}"))?;
    schema.validate(&again).map(|_| true).map_err(|e| format!("the typed copy is not valid: {e}"))
}

const CODES: ValidationCodes = ValidationCodes {
    invalid: "INVALID",
    undeclared: "UNDECLARED",
    typed_root: true,
    document: "DOCUMENT",
    ids: "IDS",
};

/// The nodes of a document with their types and values.
fn describe(root: &Node) -> String {
    let mut out = String::new();
    let mut open = vec![root.clone()];
    while let Some(node) = open.pop() {
        let name = node.name().map(ToString::to_string).unwrap_or_default();
        let ty = node.type_annotation().map(|t| t.describe()).unwrap_or_default();
        let value = if node.kind() == NodeKind::Document { Ok(Vec::new()) } else { node.typed_value() };
        let value = value.map_err(|e| e.code().lexical());
        out.push_str(&format!("{:?} {name} {ty} {} {value:?}\n", node.kind(), node.is_nilled()));
        open.extend(node.attributes().chain(node.children()));
    }
    out
}

/// Validation of a document while it is read must give the same one, or fail
/// if that of a document in memory does.
fn check_reading(schema: &Schema, text: &str, document: &Document) -> Result<(), String> {
    for how in [NodeValidation::Strict, NodeValidation::Lax] {
        let budget = WorkBudget::unlimited();
        let expected = schema.as_xsd().validate_node(&document.root(), &how, &CODES, &XSLT, &budget);
        let read = || {
            let input = std::io::Cursor::new(text.as_bytes().to_vec());
            let reader = DocumentReader::new(Box::new(input), &ParseOptions::default())?;
            let source = schema.as_xsd().validate_source(Box::new(reader), None, &how, &CODES, &budget)?;
            let document = StreamedDocument::open(Box::new(source), None, None)?;
            document.root().keep();
            document.check()?;
            Ok::<_, nimloth::Error>(describe(document.root()))
        };
        let expected = expected.map(|root| describe(&root));
        match (&expected, read()) {
            (Ok(expected), Ok(found)) if *expected == found => {}
            (Err(a), Err(b)) if a.code() == b.code() || [a, &b].iter().all(|e| e.is("INVALID") || e.is("IDS")) => {}
            (expected, found) => return Err(format!("{how:?}, in memory: {expected:?}\nwhile it is read: {found:?}")),
        }
    }
    Ok(())
}

/// The violations that are found while a document is read are the same, except for the order, and for identity
/// constraints once there are others.
fn check_violations(schema: &Schema, text: &str, expected: &[Violation]) -> Result<(), String> {
    let input = std::io::Cursor::new(text.as_bytes().to_vec());
    let found = schema
        .assess_reader(input, &ParseOptions::default(), &ValidationOptions::default())
        .map_err(|e| format!("only while it is read: {e}"))?;
    if found.len().max(expected.len()) >= 100 {
        return Ok(());
    }
    let is_identity = |v: &&Violation| v.rule.starts_with("cvc-identity-constraint");
    let with_others = !expected.iter().all(|v| is_identity(&v));
    let list = |violations: &[Violation]| {
        let kept = violations.iter().filter(|v| !with_others || !is_identity(v));
        let mut list: Vec<(&str, String)> = kept.map(|v| (v.rule, v.message.clone())).collect();
        list.sort();
        list
    };
    let (expected, found) = (list(expected), list(&found));
    if expected == found { Ok(()) } else { Err(format!("in memory: {expected:?}\nwhile it is read: {found:?}")) }
}

/// A schema that contains the schema for schema documents.
const SCHEMAS: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
  <xs:import namespace='http://www.w3.org/2001/XMLSchema'/></xs:schema>";

/// Compares the judgement of the schema reader with validation against the
/// schema for schema documents.
fn check_syntax(schemas: &Schema, text: &str, outcome: &Result<Schema, nimloth::Error>) -> Result<(), String> {
    let Ok(document) = Document::parse(text) else { return Ok(()) };
    let Ok(validation) = schemas.assess(&document, &ValidationOptions::default()) else { return Ok(()) };
    let violations: Vec<String> = validation.violations().iter().map(ToString::to_string).collect();
    match outcome {
        // Assertions without a test and unknown `##` words are rejected,
        // although the types of the schema for schemas allow them.
        Err(e) if e.message().contains("attribute 'test'") || e.message().contains("unexpected '##") => Ok(()),
        Err(e) if validation.is_valid() && e.message().starts_with("s4s-") => {
            Err(format!("the schema for schemas accepts this schema, the reader does not: {e}"))
        }
        // The published schema disagrees with the prose of the specification
        // about constraints with `ref` and `notQName` in open content.
        Ok(_) => match violations
            .iter()
            .find(|v| !v.contains("xs:identityConstraint has no value") && !v.contains("attribute notQName"))
        {
            Some(v) => Err(format!("the schema for schemas rejects this schema, the reader does not: {v}")),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

/// Runs the checks; returns the number of problems.
pub fn run(iterations: usize, seed: u64) -> usize {
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(seed);
    let words = words(5);
    let (Ok(schema_seed), Ok(instance_seed), Ok(schema)) =
        (Document::parse(SCHEMA), Document::parse(INSTANCE), Schema::parse(SCHEMA))
    else {
        println!("the seeds are not valid: {:?}", Schema::parse(SCHEMA).err());
        return 1;
    };
    if let Err(e) = schema.validate(&instance_seed) {
        println!("the seed document is not valid: {e}");
        return 1;
    }
    let schemas_schema = match Schema::parse(SCHEMAS) {
        Ok(s) => s,
        Err(e) => {
            println!("the schema for schemas is not valid: {e}");
            return 1;
        }
    };
    let mut problems = 0;
    let (mut restrictions, mut schemas, mut valid) = (0, 0, 0);
    for i in 0..iterations {
        let mut input = String::new();
        let start = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| match i % 4 {
            0 => check_model(&mut rng, &words),
            1 => check_restriction(&mut rng, &mut restrictions),
            2 => {
                let rarity = 60 + rng.below(400);
                input = mutated(&mut rng, &schema_seed, rarity);
                let parsed = Schema::parse(&input);
                if let Ok(document) = Document::parse(&input) {
                    let build = |budget: &WorkBudget| Schema::builder().schema(&document).build_within(budget);
                    crate::check_budget(|budget| build(budget).map(|_| String::new()), rng.next())?;
                }
                check_syntax(&schemas_schema, &input, &parsed)?;
                if let Ok(s) = parsed {
                    schemas += 1;
                    let rarity = 10 + rng.below(100);
                    input.push_str("\n\n");
                    let text = mutated(&mut rng, &instance_seed, rarity);
                    input.push_str(&text);
                    valid += usize::from(check_instance(&s, &text)?);
                }
                Ok(())
            }
            _ => {
                let rarity = 20 + rng.below(100);
                input = mutated(&mut rng, &instance_seed, rarity);
                check_instance(&schema, &input).map(|ok| valid += usize::from(ok))
            }
        }));
        let elapsed = start.elapsed();
        let problem = match outcome {
            Err(_) => "PANIC".to_owned(),
            Ok(Err(message)) => message,
            Ok(Ok(())) if elapsed > Duration::from_secs(1) => format!("SLOW {elapsed:?}"),
            Ok(Ok(())) => continue,
        };
        problems += 1;
        println!("[schema {i}] {problem}\n{input}");
        if problems >= 20 {
            break;
        }
    }
    println!("schemas: {restrictions} restrictions, {schemas} mutated schemas and {valid} mutated documents accepted");
    problems
}
