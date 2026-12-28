//! Documents that are processed while they are read, and results that are
//! written while they are made (§2.10, §18, ADR 0031).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{BASE, compile, compile_with, document, gives};
use nimloth_functions::Resources;
use nimloth_xdm::{Error, ErrorCategory};
use nimloth_xpath::EvaluationLimits;
use nimloth_xslt::{Outcome, Stylesheet, Transformation};

const MODE: &str = "<xsl:mode streamable='yes'/>";

/// The results that were written, by URI.
#[derive(Clone, Default)]
struct Files(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

struct File(Files, String);

impl Write for File {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.0.lock().unwrap().entry(self.1.clone()).or_default().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Files {
    fn open(&self) -> impl Fn(Option<&str>) -> std::io::Result<Box<dyn Write>> + Send + Sync + 'static + use<> {
        let files = self.clone();
        move |uri| {
            let name = uri.map_or("", |u| u.strip_prefix(BASE).unwrap_or(u)).to_owned();
            files.0.lock().unwrap().entry(name.clone()).or_default();
            Ok(Box::new(File(files.clone(), name)))
        }
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        self.0.lock().unwrap().get(name).cloned().unwrap_or_else(|| panic!("{name} was not written"))
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.bytes(name)).unwrap()
    }
}

/// Texts that can only be read piece by piece, as `http://example.com/{name}`.
fn readers(list: &[(&str, &str)]) -> Arc<Resources> {
    let mut resources = Resources::new();
    for (name, text) in list {
        let bytes = text.as_bytes().to_vec();
        resources.add_reader(&format!("{BASE}{name}"), move || Ok(Box::new(Cursor::new(bytes.clone()))));
    }
    Arc::new(resources)
}

fn read(declarations: &str, files: &[(&str, &str)]) -> Outcome {
    let sheet = compile(declarations).unwrap_or_else(|e| panic!("{e}\n{declarations}"));
    Transformation::new(&sheet).resources(readers(files)).source_uri(&format!("{BASE}in.xml")).run()
}

fn principal(outcome: Outcome) -> Result<String, Error> {
    outcome.into_result()?.principal().serialize()
}

/// The result is the same for a document in memory and for one that is read.
#[track_caller]
fn streams(declarations: &str, source: &str, expected: &str) {
    let declarations =
        if declarations.contains("<xsl:mode ") { declarations.to_owned() } else { format!("{MODE}{declarations}") };
    let streamed = read(&declarations, &[("in.xml", source)]);
    assert_eq!(streamed.streamed_documents(), 1, "not streamed\n{declarations}");
    assert_eq!(principal(streamed).unwrap_or_else(|e| e.to_string()), expected, "streamed\n{declarations}");
    gives(&declarations, source, expected);
}

/// The same where several branches need the same content, whether that is
/// remembered, read again, or a bit of both.
#[track_caller]
fn branches(declarations: &str, source: &str, expected: &str) {
    let declarations =
        if declarations.contains("<xsl:mode ") { declarations.to_owned() } else { format!("{MODE}{declarations}") };
    streams(&declarations, source, expected);
    let sheet = compile(&declarations).unwrap();
    for size in [0, 500, 1500, 5000] {
        let outcome = transformation(&sheet, readers(&[("in.xml", source)])).remembered_part_size(size).run();
        assert_eq!(outcome.streamed_documents(), 1);
        assert_eq!(principal(outcome).unwrap_or_else(|e| e.to_string()), expected, "{size} bytes\n{declarations}");
    }
    // Results that are written do not wait for long.
    for size in [0, 200, 5000] {
        let files = Files::default();
        let run = transformation(&sheet, readers(&[("in.xml", source)])).remembered_part_size(size);
        let result = run.write_results(files.open()).result_part_size(1).run().into_result();
        let found = result.map_or_else(|e| e.to_string(), |_| files.text(""));
        assert_eq!(found, expected, "written, {size} bytes\n{declarations}");
    }
    // Where it cannot be read again.
    let mut resources = Resources::new();
    resources.add_reader_once(&format!("{BASE}in.xml"), Cursor::new(source.as_bytes().to_vec()));
    let outcome = transformation(&sheet, Arc::new(resources)).remembered_part_size(0).run();
    assert_eq!(principal(outcome).unwrap_or_else(|e| e.to_string()), expected, "once\n{declarations}");
}

/// The same for the content of a template for the document node.
#[track_caller]
fn streams_content(content: &str, source: &str, expected: &str) {
    streams(&format!("<xsl:template match='/'>{content}</xsl:template>"), source, expected);
}

const BOOKS: &str = "<s><b y='1' c='x'><t>One</t><p>3</p></b><b y='1'><t>Two</t><p>4</p></b><b y='2' c='y'><t>Three<i>!</i></t><p>5</p></b></s>";

#[test]
fn template_rules() {
    streams(
        "<xsl:mode streamable='yes' on-no-match='shallow-copy'/><xsl:template match='p'/><xsl:template match='@y'><xsl:attribute name='z' select='.'/></xsl:template>",
        "<s><b y='1'><t>One</t><p>3</p><!--c--><?x y?></b></s>",
        "<s><b z=\"1\"><t>One</t><!--c--><?x y?></b></s>",
    );
    for (behaviour, expected) in [
        ("deep-copy", &*BOOKS.replace('\'', "\"")),
        ("shallow-skip", "[One][Two][Three!]"),
        ("text-only-copy", "[One]3[Two]4[Three!]5"),
        ("deep-skip", ""),
    ] {
        let mode = format!(
            "<xsl:mode streamable='yes' on-no-match='{behaviour}'/><xsl:template match='t'>[{{.}}]</xsl:template>"
        );
        streams(&mode, BOOKS, expected);
    }
    // Rules with predicates, parameters, and the next match.
    streams(
        "<xsl:template match='/'><xsl:apply-templates select='s/b'><xsl:with-param name='n' select='7'/></xsl:apply-templates></xsl:template>\
         <xsl:template match='b'>-{t}</xsl:template><xsl:template match='b[@c]' priority='1'><xsl:param name='n'/>{$n}{position()}<xsl:next-match/></xsl:template>",
        BOOKS,
        "71-One-Two73-Three!",
    );
}

#[test]
fn expressions() {
    for (expression, expected) in [
        ("sum(s/b/p)", "12"),
        ("avg(s/b/p)", "4"),
        ("max(s/b/p/xs:integer(.))", "5"),
        ("count(//*)", "11"),
        ("string-join(//t, '|')", "One|Two|Three!"),
        ("data(s/b/@c)", "x y"),
        ("s/b[2]/t", "Two"),
        ("(s/b/t)[2]/string()", "Two"),
        ("head(s/b/t)", "One"),
        ("exists(s/b[@y = '2'])", "true"),
        ("s/b/copy-of()[p > 3]/t", "Two Three!"),
        ("s/b/snapshot()/concat(name(..), @y)", "s1 s1 s2"),
        ("for $b in s/b/copy-of() return string($b/@y)", "1 1 2"),
        ("outermost(//*[self::t or self::i])", "One Two Three!"),
        ("//t/ancestor::b/@y/string()", "1 1 2"),
        ("name(s)", "s"),
        ("//text()[. = ('3', '5')]", "35"),
        ("//p = 4", "true"),
        ("s/(b | x)/p", "3 4 5"),
        ("string(.)", "One3Two4Three!5"),
        // What is selected has nodes in it that are selected too.
        ("//*[self::b or self::t or self::i]/copy-of()/name()", "b t b t b t i"),
    ] {
        streams_content(&format!("<xsl:value-of select=\"{expression}\"/>"), BOOKS, expected);
    }
    // Nested elements: what is done with one needs its content in memory, and
    // others are found in it.
    let nested = "<d n='1'><d n='2'><d n='3'>x</d></d><d n='4'/></d>";
    streams_content(
        "<xsl:copy-of select='//d[@n > 1]'/>",
        nested,
        "<d n=\"2\"><d n=\"3\">x</d></d><d n=\"3\">x</d><d n=\"4\"/>",
    );
    streams_content("<xsl:for-each select='d/descendant-or-self::*[2]'><a>{.}</a></xsl:for-each>", nested, "<a>x</a>");
    streams_content(
        "<xsl:for-each select='*'><xsl:copy-of select='descendant-or-self::*[@n ne \"2\"]/copy-of()/@n/string()'/></xsl:for-each>",
        nested,
        "1 3 4",
    );
}

#[test]
fn instructions() {
    streams_content("<xsl:for-each select='s/b'>{position()}{@y}{t};</xsl:for-each>", BOOKS, "11One;21Two;32Three!;");
    // The size has to be known, so copies are collected.
    streams_content(
        "<xsl:for-each select='s/b/copy-of()'>{position()}/{last()} </xsl:for-each>",
        BOOKS,
        "1/3 2/3 3/3 ",
    );
    streams_content(
        "<xsl:iterate select='s/b'><xsl:param name='n' select='0'/><xsl:on-completion>={$n}</xsl:on-completion>\
         <xsl:next-iteration><xsl:with-param name='n' select='$n + p'/></xsl:next-iteration></xsl:iterate>",
        BOOKS,
        "=12",
    );
    streams_content(
        "<xsl:iterate select='s/b'><xsl:choose><xsl:when test='@c = \"y\"'><xsl:break/></xsl:when><xsl:otherwise>{t}</xsl:otherwise></xsl:choose></xsl:iterate>",
        BOOKS,
        "OneTwo",
    );
    streams_content(
        "<xsl:for-each-group select='s/b' group-adjacent='@y'>{current-grouping-key()}:{current-group()/p} </xsl:for-each-group>",
        BOOKS,
        "1:3 4 2:5 ",
    );
    streams_content(
        "<xsl:for-each-group select='s/b' group-starting-with='b[@c]'>{count(current-group())}</xsl:for-each-group>",
        BOOKS,
        "21",
    );
    streams_content(
        "<xsl:for-each-group select='s/b' group-ending-with='b[@c]'>{count(current-group())}</xsl:for-each-group>",
        BOOKS,
        "12",
    );
    streams_content(
        "<xsl:for-each-group select='s/b/copy-of()' group-by='@y'>{current-grouping-key()}:{count(current-group())}/{last()} </xsl:for-each-group>",
        BOOKS,
        "1:2/2 2:1/2 ",
    );
    streams_content(
        "<xsl:fork><xsl:sequence select='sum(s/b/p)'/><xsl:sequence select='string-join(s/b/t)'/></xsl:fork>",
        BOOKS,
        "12 OneTwoThree!",
    );
    streams_content(
        "<xsl:variable name='m' select='map { \"a\": sum(//p), \"b\": count(//t) }'/>{$m?a}-{$m?b}",
        BOOKS,
        "12-3",
    );
    streams_content("<xsl:try>{s/b/p ! (. idiv 0)}<xsl:catch>caught</xsl:catch></xsl:try>", BOOKS, "caught");
}

#[test]
fn several_branches() {
    let run = |content: &str, expected: &str| {
        branches(&format!("<xsl:template match='/'>{content}</xsl:template>"), BOOKS, expected)
    };
    run(
        "<xsl:fork><xsl:sequence select='sum(s/b/p)'/><xsl:sequence select='s/b/t/string()'/></xsl:fork>",
        "12 One Two Three!",
    );
    // Some do not need the content, or only the start of it.
    run(
        "<xsl:fork><xsl:sequence select='1'/><xsl:sequence select='head(s/b)/t/string()'/><xsl:sequence select='2'/>\
         <xsl:sequence select='count(s/b)'/><xsl:sequence select='3'/></xsl:fork>",
        "1 One 2 3 3",
    );
    // Within each other, at the same node and at others.
    run(
        "<xsl:fork><xsl:sequence><xsl:fork><xsl:sequence select='count(//t)'/><xsl:sequence select='count(//p)'/></xsl:fork></xsl:sequence>\
         <xsl:sequence><xsl:for-each select='s/b'><xsl:fork><xsl:sequence select='string(p)'/><xsl:sequence select='string(t)'/>\
         <xsl:sequence select='count(*)'/></xsl:fork></xsl:for-each></xsl:sequence><xsl:sequence select='count(s/*)'/></xsl:fork>",
        "3 3 3 One 2 4 Two 2 5 Three! 2 3",
    );
    run(
        "<xsl:variable name='m' select=\"map { 'p': sum(s/b/p), 't': map { 'a': s/b/t/string(), 'b': count(//i) } }\"/>{$m?p, $m?t?b, $m?t?a}",
        "12 1 One Two Three!",
    );
    run(
        "<xsl:variable name='m' as='map(*)'><xsl:map><xsl:map-entry key=\"'p'\" select='max(s/b/p/number())'/>\
         <xsl:map-entry key=\"'t'\"><xsl:copy-of select='s/b[2]/t'/></xsl:map-entry></xsl:map></xsl:variable>{$m?p}<xsl:copy-of select='$m?t'/>",
        "5<t>Two</t>",
    );
    run("<xsl:for-each select='s/b'>{map { 1: string(p), 2: string(t) }?*}.</xsl:for-each>", "3 One.4 Two.5 Three!.");
    // One that only keeps the node, after others read it.
    run(
        "<xsl:for-each select='s/b'><xsl:fork><xsl:sequence><xsl:copy-of select='node()/outermost(.//i)'/></xsl:sequence>\
         <xsl:sequence>{node()}</xsl:sequence><xsl:sequence>{let $v := copy-of(t) return ($v, $v)/name()}</xsl:sequence></xsl:fork></xsl:for-each>",
        "One 3t tTwo 4t t<i>!</i>Three! 5t t",
    );
    // What only looks at the node leaves its content for what follows.
    run(
        "<xsl:for-each select='s/b'><xsl:fork><xsl:sequence><a n='{self::b/@y}{@c/../name()}'/>{t}</xsl:sequence><xsl:sequence select='1'/>\
         <xsl:sequence>{p}</xsl:sequence></xsl:fork></xsl:for-each>",
        "<a n=\"1b\"/>One13<a n=\"1\"/>Two14<a n=\"2b\"/>Three!15",
    );
    // A node that one branch copies, in which it finds others, and another one reads.
    run(
        "<xsl:fork><xsl:sequence select='copy-of(descendant-or-self::*/*)/name()'/><xsl:sequence><xsl:for-each select='s'>{count(*)}</xsl:for-each></xsl:sequence>\
         <xsl:sequence><xsl:for-each select='s/b'>{t}</xsl:for-each></xsl:sequence></xsl:fork>",
        "b t p b t p b t i p3OneTwoThree!",
    );
    // The content comes after the branches as well.
    branches(
        "<xsl:mode streamable='yes' on-no-match='shallow-copy'/><xsl:template match='b'><xsl:fork><xsl:sequence><x>{t}</x></xsl:sequence>\
         <xsl:sequence><y>{p}</y></xsl:sequence></xsl:fork></xsl:template>",
        BOOKS,
        "<s><x>One</x><y>3</y><x>Two</x><y>4</y><x>Three!</x><y>5</y></s>",
    );
    // A node is the same one each time.
    run(
        "<xsl:variable name='m' select=\"map { 1: //*/generate-id(), 2: //*/generate-id(), 3: count(//*) }\"/>\
         {deep-equal($m(1), $m(2)), count(distinct-values($m(1))) = $m(3)}",
        "true true",
    );
    run(
        "<xsl:variable name='m' select=\"map { 1: //t/generate-id(), 2: outermost(//s)/copy-of()/1, 3: //b//t/generate-id() }\"/>{deep-equal($m(1), $m(3))}",
        "true",
    );
    // Errors are found in every branch.
    let sheet =
        compile(&format!("{MODE}<xsl:template match='/'>{{map {{ 1: count(//a), 2: count(//b) }}?*}}</xsl:template>"))
            .unwrap();
    for size in [0, usize::MAX] {
        let outcome = transformation(&sheet, readers(&[("in.xml", "<a><b/><b></a>")])).remembered_part_size(size).run();
        assert_eq!(principal(outcome).unwrap_err().code().local_name(), "NMLT0003");
    }
}

#[test]
fn branches_and_accumulators() {
    let declarations = "<xsl:mode streamable='yes' use-accumulators='#all' on-no-match='shallow-skip'/>\
        <xsl:accumulator name='n' initial-value='0' streamable='yes'><xsl:accumulator-rule match='b' select='$value + 1'/></xsl:accumulator>\
        <xsl:accumulator name='sum' initial-value='0' streamable='yes'><xsl:accumulator-rule match='p/text()' select='$value + xs:integer(.)'/>\
        <xsl:accumulator-rule match='b' phase='end' select='$value * 10'/></xsl:accumulator>";
    let run = |templates: &str, expected: &str| branches(&format!("{declarations}{templates}"), BOOKS, expected);
    run(
        "<xsl:template match='/'><xsl:fork><xsl:sequence select='head(s/b)/accumulator-before(\"n\")'/><xsl:sequence select='s/b/accumulator-before(\"sum\")'/>\
         <xsl:sequence select='accumulator-after(\"sum\")'/></xsl:fork></xsl:template>",
        "1 0 30 340 3450",
    );
    // The branches for each element, and what follows.
    run(
        "<xsl:template match='b'><xsl:fork><xsl:sequence select='accumulator-after(\"sum\")'/><xsl:sequence select='t/accumulator-before(\"n\")'/>\
         <xsl:sequence select='p/copy-of()/accumulator-after(\"sum\")'/><xsl:sequence select='1'/></xsl:fork>;</xsl:template>",
        "30 1 3 1;340 2 34 1;3450 3 345 1;",
    );
}

#[test]
fn branches_of_large_documents() {
    // Neither the content nor the number of passes is too much.
    let count = 60_000;
    let item = "<e n='1'>some text of it</e>";
    for (content, expected, passes) in [
        (
            "<xsl:fork><xsl:sequence select='count(l/e)'/><xsl:sequence select='sum(l/e/@n)'/><xsl:sequence select='5'/></xsl:fork>",
            "60000 60000 5",
            1,
        ),
        ("{map { 'a': 1, 'b': count(l/e), 'c': 2 }?b}", "60000", 1),
    ] {
        let sheet = compile(&format!("{MODE}<xsl:template match='/'>{content}</xsl:template>")).unwrap();
        let (resources, total) = endless(item, Some(count));
        let outcome = transformation(&sheet, resources).remembered_part_size(20_000).run();
        assert_eq!(principal(outcome).unwrap(), expected);
        let read = total.load(Ordering::Relaxed);
        let all = item.len() * count;
        assert!(read >= passes * all && read < passes * all + all / 2, "{read} of {all}");
    }
    // So the work hardly depends on what can be remembered.
    let sheet = compile(&format!("{MODE}<xsl:template match='/'>{{map {{ 1: count(l/e), 2: count(l/e), 3: count(l/e), 4: count(l/e) }}(1)}}</xsl:template>")).unwrap();
    let steps = |size| transformation(&sheet, endless(item, Some(5000)).0).remembered_part_size(size).run().steps();
    assert!(steps(0) < steps(usize::MAX) / 10 * 11, "{} {}", steps(0), steps(usize::MAX));
}

/// Where a result goes that is only counted.
struct Counted(Arc<AtomicUsize>);

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.fetch_add(bytes.len(), Ordering::Relaxed);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn large_results_of_branches() {
    // How often the document is read: results that are too large to wait are made later.
    let (count, item) = (20_000, "<e n='1'>some text of it</e>");
    let copy = "<xsl:for-each select='l/e'><xsl:copy-of select='.'/></xsl:for-each>";
    let rules = "<xsl:apply-templates select='l'/>";
    let message = "<xsl:message>once</xsl:message>";
    for (first, second, third, passes) in [
        (copy, "{count(l/e)}", "{sum(l/e/@n)}", 1),
        (copy, copy, "{sum(l/e/@n)}", 2),
        (copy, copy, rules, 3),
        ("{count(l/e)}", "<x><xsl:copy-of select='l/e'/></x>", "1", 2),
        // What must not happen twice: the results stay in memory.
        (copy, &*format!("{message}{copy}"), rules, 2),
        (copy, rules, &*format!("{copy}{message}"), 3),
    ] {
        let sheet = compile(&format!(
            "<xsl:mode streamable='yes' on-no-match='shallow-copy'/><xsl:template match='/'><r><xsl:fork><xsl:sequence>{first}</xsl:sequence>\
             <xsl:sequence>{second}</xsl:sequence><xsl:sequence>{third}</xsl:sequence></xsl:fork></r></xsl:template>"
        ))
        .unwrap();
        let (resources, total) = endless(item, Some(count));
        let written = Arc::new(AtomicUsize::new(0));
        let sink = Arc::clone(&written);
        let open =
            move |_: Option<&str>| -> std::io::Result<Box<dyn Write>> { Ok(Box::new(Counted(Arc::clone(&sink)))) };
        let outcome = transformation(&sheet, resources).remembered_part_size(64_000).write_results(open).run();
        let messages = outcome.messages().len();
        outcome.into_result().unwrap();
        let expected = principal(transformation(&sheet, endless(item, Some(count)).0).run()).unwrap().len();
        assert_eq!(written.load(Ordering::Relaxed), expected, "{second} {third}");
        assert!(messages <= 2 && (messages > 0) == (second.contains("once") || third.contains("once")));
        let (read, all) = (total.load(Ordering::Relaxed), item.len() * count);
        assert!(read >= passes * all && read < passes * all + all / 2, "{read} of {all}: {second} {third}");
    }
}

#[test]
fn messages_of_branches() {
    // A message that comes before the result is too large is not repeated, whatever
    // branch was reading then.
    let sheet = compile(
        "<xsl:mode streamable='yes' on-no-match='shallow-copy'/><xsl:template match='e[@n = \"2\"]'><xsl:message>{@n}</xsl:message></xsl:template>\
         <xsl:template match='/'><r><xsl:fork><xsl:sequence select='count(l/e)'/><xsl:sequence><xsl:apply-templates select='l'/></xsl:sequence>\
         <xsl:sequence><xsl:for-each select='l/e'><y>{.}</y></xsl:for-each></xsl:sequence></xsl:fork></r></xsl:template>",
    )
    .unwrap();
    let source = format!("<l><e n='2'/>{}</l>", "<e n='1'>text</e>".repeat(500));
    for size in [0, 64 * 20, usize::MAX] {
        let files = Files::default();
        let run = transformation(&sheet, readers(&[("in.xml", &source)])).remembered_part_size(size);
        let outcome = run.write_results(files.open()).run();
        assert_eq!(outcome.messages().len(), 1, "{size}");
        outcome.into_result().unwrap();
        assert_eq!(files.text("").matches("text").count(), 1000, "{size}");
    }
}

#[test]
fn results_per_branch() {
    // Documents are written while others are, in one pass.
    let sheet = compile(&format!(
        "{MODE}<xsl:template match='/'><xsl:fork><xsl:sequence><xsl:result-document href='a'><a><xsl:copy-of select='s/b[@y = 1]/t'/></a></xsl:result-document></xsl:sequence>\
         <xsl:sequence><xsl:result-document href='b'><b><xsl:for-each select='s/b'><xsl:copy-of select='p'/></xsl:for-each></b></xsl:result-document></xsl:sequence>\
         <xsl:sequence><xsl:for-each select='s/b'><g k='{{@y}}'>{{t}}</g></xsl:for-each></xsl:sequence></xsl:fork></xsl:template>"
    ))
    .unwrap();
    for size in [0, 500, usize::MAX] {
        let files = Files::default();
        let mut resources = Resources::new();
        resources.add_reader_once(&format!("{BASE}in.xml"), Cursor::new(BOOKS.as_bytes().to_vec()));
        let run = transformation(&sheet, Arc::new(resources)).remembered_part_size(size).output_uri(BASE);
        run.write_results(files.open()).result_part_size(1).run().into_result().unwrap();
        assert_eq!(files.text("a"), "<a><t>One</t><t>Two</t></a>");
        assert_eq!(files.text("b"), "<b><p>3</p><p>4</p><p>5</p></b>");
        assert_eq!(files.text(""), "<g k=\"1\">One</g><g k=\"1\">Two</g><g k=\"2\">Three!</g>");
    }
}

#[test]
fn errors_in_branches() {
    for (first, second, code) in [
        ("{s/b/error(xs:QName('f:a'))}", "{count(s/b)}", "a"),
        ("{count(s/b)}", "{s/b/error(xs:QName('f:a'))}", "a"),
        (
            "{count(s/b)}",
            "<xsl:for-each select='s/b'><xsl:sequence select=\"error(xs:QName('f:b'))\"/></xsl:for-each>",
            "b",
        ),
        (
            "<xsl:for-each select='s/b'><xsl:for-each select='t'>{xs:integer(.)}</xsl:for-each></xsl:for-each>",
            "{s/b/p}",
            "FORG0001",
        ),
        (
            "{s/b/t}",
            "<xsl:for-each select='s/b'><xsl:for-each select='t'>{xs:integer(.)}</xsl:for-each></xsl:for-each>",
            "FORG0001",
        ),
        ("{s/b/t}", "{s/b/t/xs:integer(.)}", "FORG0001"),
    ] {
        let sheet = compile(&format!(
            "{MODE}<xsl:template match='/'><r><xsl:fork><xsl:sequence>{first}</xsl:sequence><xsl:sequence>{second}</xsl:sequence><xsl:sequence>{{count(//p)}}</xsl:sequence></xsl:fork></r></xsl:template>"
        ))
        .unwrap();
        for size in [0, usize::MAX] {
            let files = Files::default();
            let run = || transformation(&sheet, readers(&[("in.xml", BOOKS)])).remembered_part_size(size);
            for outcome in [run().run(), run().write_results(files.open()).run()] {
                assert_eq!(outcome.into_result().unwrap_err().code().local_name(), code, "{first} {second}");
            }
        }
    }
    // One that is caught does not end the others.
    branches(
        &format!(
            "{MODE}<xsl:template match='/'><xsl:fork><xsl:sequence select='sum(s/b/p)'/><xsl:sequence><xsl:try><xsl:value-of select='s/b/t/xs:integer(.)'/>\
         <xsl:catch>-</xsl:catch></xsl:try></xsl:sequence><xsl:sequence select='count(s/b)'/></xsl:fork></xsl:template>"
        ),
        BOOKS,
        "12-3",
    );
    // Limits hold for all of them together.
    let sheet = compile(&format!(
        "{MODE}<xsl:template match='/'><xsl:fork><xsl:sequence select='count(l/e)'/><xsl:sequence><xsl:copy-of select='l/e'/></xsl:sequence></xsl:fork></xsl:template>"
    ))
    .unwrap();
    let limits = EvaluationLimits::default().max_steps(500_000);
    let run = transformation(&sheet, endless("<e>text</e>", None).0).remembered_part_size(0).limits(limits);
    let error = run.write_results(Files::default().open()).run().into_result().err().unwrap();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
}

#[test]
fn many_branches() {
    // More than can wait at the same time, or than the stack is large enough for.
    let sequence: String = (0..200).map(|i| format!("<xsl:sequence select='count(s/b) + {i}'/>")).collect();
    let expected = (0..200).map(|i| (i + 3).to_string()).collect::<Vec<_>>().join(" ");
    branches(
        &format!("{MODE}<xsl:template match='/'><xsl:fork>{sequence}</xsl:fork></xsl:template>"),
        BOOKS,
        &expected,
    );
    let rules: String = (0..100).map(|_| "<xsl:sequence><xsl:apply-templates select='s'/></xsl:sequence>").collect();
    branches(
        &format!(
            "<xsl:mode streamable='yes' on-no-match='shallow-skip'/><xsl:template match='p'>{{.}}</xsl:template><xsl:template match='/'><xsl:fork>{rules}</xsl:fork></xsl:template>"
        ),
        BOOKS,
        &"345".repeat(100),
    );
    // Within each other.
    let mut content = "<xsl:value-of select='.'/>".to_owned();
    for step in ["t", "b", "s"] {
        let each = format!("<xsl:sequence><xsl:for-each select='{step}'>{content}</xsl:for-each></xsl:sequence>");
        content = format!("<xsl:fork>{each}<xsl:sequence>,</xsl:sequence>{each}</xsl:fork>");
    }
    let b = |t: &str| format!("{t},{t}");
    let s = [b("One"), b("Two"), b("Three!")].concat();
    let s = format!("{s},{s}");
    branches(&format!("{MODE}<xsl:template match='/'>{content}</xsl:template>"), BOOKS, &format!("{s},{s}"));
}

#[test]
fn size_of_the_focus() {
    // `last()` is right where it is used, and elsewhere items do not wait for it.
    streams_content(
        "<xsl:for-each select='s/b/copy-of()'>{position()}{last()}{t} </xsl:for-each>",
        BOOKS,
        "13One 23Two 33Three! ",
    );
    streams_content(
        "<xsl:for-each select='s/b/copy-of()'><xsl:call-template name='t'/></xsl:for-each></xsl:template><xsl:template name='t'>{position() = last()} ",
        BOOKS,
        "false false true ",
    );
    streams_content(
        "<xsl:for-each-group select='s/b/copy-of()' group-adjacent='@y'>{last()}{current-group()/t/text()}|</xsl:for-each-group>",
        BOOKS,
        "2OneTwo|2Three|",
    );
    let sheet = compile(&format!(
        "{MODE}<xsl:template match='/'><xsl:iterate select='l/e/copy-of()'><xsl:if test='position() = 9'><xsl:break>\
         <xsl:for-each select='1 to 3'>{{last()}}</xsl:for-each></xsl:break></xsl:if></xsl:iterate></xsl:template>"
    ))
    .unwrap();
    let (resources, total) = endless("<e>text</e>", None);
    let limits = EvaluationLimits::default().max_steps(3_000_000);
    assert_eq!(principal(transformation(&sheet, resources).limits(limits).run()).unwrap(), "333");
    assert!(total.load(Ordering::Relaxed) < 1 << 20);
}

#[test]
fn accumulators() {
    let declarations = "<xsl:mode streamable='yes' use-accumulators='#all' on-no-match='shallow-skip'/>\
        <xsl:accumulator name='n' initial-value='0' streamable='yes'><xsl:accumulator-rule match='b' select='$value + 1'/></xsl:accumulator>\
        <xsl:accumulator name='sum' initial-value='0' streamable='yes'><xsl:accumulator-rule match='p/text()' select='$value + xs:integer(.)'/>\
        <xsl:accumulator-rule match='b' phase='end' select='$value * 10'/></xsl:accumulator>";
    let run = |templates: &str, expected: &str| streams(&format!("{declarations}{templates}"), BOOKS, expected);
    run(
        "<xsl:template match='b'>{accumulator-before('n')}:{accumulator-before('sum')}-{accumulator-after('sum')} </xsl:template>",
        "1:0-30 2:30-340 3:340-3450 ",
    );
    run("<xsl:template match='/'>{accumulator-before('n')}{accumulator-after('n')}</xsl:template>", "03");
    // In the middle of the content, and for nodes that are in memory.
    run("<xsl:template match='b'><xsl:apply-templates/>{accumulator-after('sum')} </xsl:template>", "30 340 3450 ");
    run("<xsl:template match='t'>{accumulator-before('n')}</xsl:template>", "123");
    run(
        "<xsl:template match='/'><xsl:for-each select='s/b/copy-of()'>{accumulator-before('n')}</xsl:for-each></xsl:template>",
        "123",
    );
    run(
        "<xsl:template match='/'><xsl:for-each select='s/b/snapshot()'>{accumulator-after('n')}</xsl:for-each></xsl:template>",
        "123",
    );
    run(
        "<xsl:template match='/'><xsl:fork><xsl:sequence select='sum(s/b/p)'/><xsl:sequence select='accumulator-after(\"n\")'/></xsl:fork></xsl:template>",
        "12 3",
    );
    // An error counts where the value is wanted.
    let wrong = "<xsl:mode streamable='yes' use-accumulators='e'/><xsl:accumulator name='e' initial-value='0' streamable='yes'><xsl:accumulator-rule match='t' select='1 div 0'/></xsl:accumulator>";
    streams(&format!("{wrong}<xsl:template match='/'>{{count(//p)}}</xsl:template>"), BOOKS, "3");
    let outcome = read(
        &format!("{wrong}<xsl:template match='/'>{{accumulator-after('e')}}</xsl:template>"),
        &[("in.xml", BOOKS)],
    );
    assert!(principal(outcome).unwrap_err().is("FOAR0001"));
}

#[test]
fn white_space() {
    let source = "<a> <b> x </b> <c> </c> </a>";
    streams(
        "<xsl:strip-space elements='*'/><xsl:preserve-space elements='c'/><xsl:template match='/'><xsl:copy-of select='.'/></xsl:template>",
        source,
        "<a><b> x </b><c> </c></a>",
    );
    streams_content("{count(a/node())}", source, "5");
}

#[test]
fn other_documents() {
    let files = [
        ("in.xml", "<a/>"),
        ("1.xml", "<l><e k='1'>a</e><e k='3'>c</e></l>"),
        ("2.xml", "<l><e k='2'>b</e><e k='3'>d</e></l>"),
    ];
    let run = |content: &str| read(&format!("<xsl:template match='/'>{content}</xsl:template>"), &files);
    let outcome =
        run("<xsl:source-document href='http://example.com/1.xml' streamable='yes'>{count(l/e)}</xsl:source-document>");
    // The source itself is in memory here.
    assert_eq!(outcome.streamed_documents(), 1);
    assert_eq!(principal(outcome).unwrap(), "2");
    // Several at the same time, with only one group in memory.
    let merge = "<xsl:merge><xsl:merge-source for-each-source=\"'http://example.com/1.xml', 'http://example.com/2.xml'\" select='l/e' streamable='yes'>\
        <xsl:merge-key select='@k' data-type='number'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}{current-merge-group()} </xsl:merge-action></xsl:merge>";
    let outcome = run(merge);
    assert_eq!(outcome.streamed_documents(), 2);
    assert_eq!(principal(outcome).unwrap(), "1a 2b 3c d ");
    let error = principal(run(&merge
        .replace("k='1'", "")
        .replace("<xsl:merge-key select='@k'", "<xsl:merge-key order='descending' select='@k'")))
    .unwrap_err();
    assert!(error.is("XTDE2220"), "{error}");
    let error = principal(run(
        "<xsl:source-document href='http://example.com/no.xml' streamable='yes'>{*}</xsl:source-document>",
    ))
    .unwrap_err();
    assert!(error.is("FODC0002"), "{error}");
}

#[test]
fn not_streamed() {
    // Nothing is declared to be streamable, or something breaks the rules.
    for declarations in [
        "<xsl:template match='/'>{count(//b)}</xsl:template>",
        "<xsl:mode streamable='yes'/><xsl:template match='/'>{count(//b)}<xsl:variable name='x' select='count(//t)'/></xsl:template>",
    ] {
        let outcome = read(declarations, &[("in.xml", BOOKS)]);
        assert_eq!(outcome.streamed_documents(), 0);
        assert_eq!(principal(outcome).unwrap(), "3");
    }
    // There is no global context item while a document is read (§2.10).
    let global = "<xsl:mode streamable='yes'/><xsl:variable name='v' select='name(*)'/><xsl:template match='/'>{$v}</xsl:template>";
    assert!(principal(read(global, &[("in.xml", BOOKS)])).unwrap_err().is("XPDY0002"));
}

#[test]
fn errors_of_documents() {
    for (content, text, code) in [
        ("{count(//b)}", "<a><b/></c>", "NMLT0003"),
        ("<xsl:for-each select='a/b'>{.}</xsl:for-each>", "<a><b>1</b><b>&x;</b></a>", "NMLT0003"),
        ("<xsl:copy-of select='a/b'/>", "<a><b>1</b>", "NMLT0003"),
        ("{count(//b/(1 div 0))}", "<a><b/></a>", "FOAR0001"),
    ] {
        // Also far from the start, when there are results already.
        let far = text.replacen("<a>", &format!("<a>{}", "<x>y</x>".repeat(40_000)), 1);
        for text in [text, &far] {
            let declarations = format!("{MODE}<xsl:template match='/'>{content}</xsl:template>");
            match principal(read(&declarations, &[("in.xml", text)])) {
                Ok(found) => panic!("expected {code}, got {found}\n{content}"),
                Err(e) => assert_eq!(e.code().local_name(), code, "{e}\n{content}"),
            }
        }
    }
    // Only an xsl:try around the instruction that reads the document catches it.
    let inner = "<xsl:try select='count(//b)'><xsl:catch>inside</xsl:catch></xsl:try>";
    let source = "<xsl:source-document href='http://example.com/1.xml' streamable='yes'>";
    for (content, expected) in [
        (format!("{source}{inner}</xsl:source-document>"), "err"),
        (format!("<xsl:try>{source}{inner}</xsl:source-document><xsl:catch>outside</xsl:catch></xsl:try>"), "outside"),
    ] {
        let files = [("in.xml", "<a/>"), ("1.xml", "<a><b/></c>")];
        let found = principal(read(&format!("<xsl:template match='/'>{content}</xsl:template>"), &files));
        assert_eq!(found.unwrap_or_else(|e| e.code().prefix().unwrap_or("err").replace("nmlt", "err")), expected);
    }
    let missing = read(MODE, &[]);
    assert!(principal(missing).unwrap_err().is("FODC0002"));
    let mut resources = Resources::new();
    resources.add_reader(&format!("{BASE}in.xml"), || Err(std::io::Error::other("no such luck")));
    let sheet = compile(MODE).unwrap();
    let outcome = Transformation::new(&sheet).resources(Arc::new(resources)).source_uri(&format!("{BASE}in.xml")).run();
    let error = principal(outcome).unwrap_err();
    assert!(error.is("FODC0002") && error.to_string().contains("no such luck"), "{error}");
}

/// Gives a head, then the same text again and again: `left` times, or without
/// an end, and counts what was read.
struct Endless {
    head: Vec<u8>,
    item: Vec<u8>,
    tail: Vec<u8>,
    left: Option<usize>,
    ready: Cursor<Vec<u8>>,
    total: Arc<AtomicUsize>,
}

impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let count = self.ready.read(buffer)?;
            if count > 0 {
                self.total.fetch_add(count, Ordering::Relaxed);
                return Ok(count);
            }
            let next = match (self.head.is_empty(), self.left) {
                (false, _) => std::mem::take(&mut self.head),
                (true, Some(0)) => std::mem::take(&mut self.tail),
                (true, left) => {
                    self.left = left.map(|l| l - 1);
                    self.item.clone()
                }
            };
            if next.is_empty() {
                return Ok(0);
            }
            self.ready = Cursor::new(next);
        }
    }
}

fn endless(item: &str, left: Option<usize>) -> (Arc<Resources>, Arc<AtomicUsize>) {
    let (item, total) = (item.as_bytes().to_vec(), Arc::new(AtomicUsize::new(0)));
    let mut resources = Resources::new();
    let counter = Arc::clone(&total);
    resources.add_reader(&format!("{BASE}in.xml"), move || {
        Ok(Box::new(Endless {
            head: b"<l>".to_vec(),
            item: item.clone(),
            tail: b"</l>".to_vec(),
            left,
            ready: Cursor::default(),
            total: Arc::clone(&counter),
        }))
    });
    (Arc::new(resources), total)
}

fn transformation(sheet: &Stylesheet, resources: Arc<Resources>) -> Transformation<'_> {
    Transformation::new(sheet).resources(resources).source_uri(&format!("{BASE}in.xml"))
}

#[test]
fn documents_without_end() {
    // Only as much is read as is needed.
    let item = "<e n='1'>text</e>";
    for (content, expected) in [
        (
            "<xsl:iterate select='l/e'><xsl:if test='position() = 1000'><xsl:break>{.}</xsl:break></xsl:if></xsl:iterate>",
            "text",
        ),
        ("{(l/e)[3]}", "text"),
        ("{head(l/e[5])}", "text"),
        ("{exists(l/e)}", "true"),
        ("{head(l/e/copy-of())}", "text"),
        ("{l/e = 'text'}", "true"),
        ("{boolean(l/e)}", "true"),
        ("{some $e in l/e/@n satisfies $e = '1'}", "true"),
        ("{(l/e)[$n]}", "text"),
        ("{(l/e)[$n - 1]}", "text"),
        ("{head((l/e)[position() > $n])}", "text"),
        ("{(l/e)[position() > $n][1]}", "text"),
        ("{exists((l/e)[$n to $n + 5 = position()])}", "true"),
        ("{(l/e)[position() = ($n, 2)]}", "text text"),
        (
            "<xsl:iterate select='(l/e)[position() > $n]'><xsl:if test='position() = 1000'><xsl:break>{.}</xsl:break></xsl:if></xsl:iterate>",
            "text",
        ),
    ] {
        let sheet = compile(&format!(
            "{MODE}<xsl:variable name='n' select='3'/><xsl:template match='/'>{content}</xsl:template>"
        ));
        let sheet = sheet.unwrap();
        let (resources, total) = endless(item, None);
        // Something that goes on would end with an error.
        let limits = EvaluationLimits::default().max_steps(3_000_000);
        let found = principal(transformation(&sheet, resources).limits(limits).run());
        assert_eq!(found.unwrap_or_else(|e| e.to_string()), expected, "{content}");
        assert!(total.load(Ordering::Relaxed) < 1 << 20, "{content}");
    }
    let sheet = compile(&format!("{MODE}<xsl:template match='/'>{{count(l/e)}}</xsl:template>")).unwrap();
    let limits = EvaluationLimits::default().max_steps(1_000_000);
    let error = principal(transformation(&sheet, endless(item, None).0).limits(limits).run()).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
}

/// Of nodes that are only counted or added, none stays: there would be too many for one sequence.
#[test]
fn values_of_many_nodes() {
    for (content, expected) in [
        ("sum(l/e/@n)", "20000"),
        ("sum(data(l/e/@n))", "20000"),
        ("max(data(l/e/@n))", "1"),
        ("avg(data(l/e) ! number())", "1"),
        ("sum((l/e)[position() != $n]/@n)", "19999"),
        ("sum((l/e)[position() >= $n][position() > $n]/@n)", "19995"),
        ("sum((l/e)[position() > $n]/@n)", "19997"),
        ("sum((l/e)[position() > $n]/data(@n))", "19997"),
        ("sum(l/e ! number(@n))", "20000"),
        ("sum(l/e[position() > $n]/@n)", "19997"),
    ] {
        let sheet =
            format!("{MODE}<xsl:variable name='n' select='3'/><xsl:template match='/'>{{{content}}}</xsl:template>");
        let sheet = compile(&sheet).unwrap();
        let (resources, _) = endless("<e n='1'>1</e>", Some(20_000));
        let limits = EvaluationLimits::default().max_sequence_length(5_000);
        let found = principal(transformation(&sheet, resources).limits(limits).run());
        assert_eq!(found.unwrap_or_else(|e| e.to_string()), expected, "{content}");
    }
}

/// Remembers how much was read when a part was written.
struct Watching {
    read: Arc<AtomicUsize>,
    written: usize,
    /// How much was read when the last part was written.
    last: usize,
    /// The most that was read from one part to the next.
    behind: Arc<AtomicUsize>,
    fails_after: usize,
}

impl Write for Watching {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.written > self.fails_after {
            return Err(std::io::Error::other("the disk is full"));
        }
        let read = self.read.load(Ordering::Relaxed);
        self.behind.fetch_max(read.saturating_sub(self.last), Ordering::Relaxed);
        self.last = read;
        self.written += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn results_of_any_size() {
    let copy = "<xsl:mode streamable='yes' on-no-match='shallow-copy'/>";
    let element = format!(
        "{MODE}<xsl:template match='/'><l><xsl:for-each select='l/e'><xsl:copy-of select='.'/></xsl:for-each></l></xsl:template>"
    );
    let stream = "<xsl:mode streamable='yes'/>";
    let rows = "<xsl:for-each select='l/e'><tr><td><xsl:value-of select='@n'/></td></tr></xsl:for-each>";
    let html = format!(
        "{stream}<xsl:template match='/'><html><head/><body><table>{rows}</table></body></html></xsl:template>"
    );
    let data = "map { 'list': array { l/e ! map { 'n': string(@n), 't': 'some text' } } }";
    let json = |output: &str, body: &str| {
        format!("{stream}<xsl:output {output}/><xsl:template match='/'>{body}</xsl:template>")
    };
    let sequence = format!("<xsl:sequence select=\"{data}\"/>");
    let map = "<xsl:map><xsl:for-each select='l/e'><xsl:map-entry key='position()' select=\"map { 'n': string(@n) }\"/></xsl:for-each></xsl:map>";
    let items = "<xsl:for-each select='l/e'><xsl:sequence select=\"map { 'n': string(@n), 't': 'some text' }\"/></xsl:for-each>";
    let strings = "<xsl:for-each select='l/e'><xsl:sequence select='string(@n)'/><p/></xsl:for-each>";
    let sheets = [
        (copy, Some(60_000), usize::MAX),
        (&*element, Some(60_000), usize::MAX),
        (copy, None, 2_000_000),
        (&html, Some(25_000), usize::MAX),
        (
            &json("method='html' version='4.01' doctype-public='x'", &format!("<html>{rows}</html>")),
            Some(25_000),
            usize::MAX,
        ),
        (&json("method='json'", &sequence), Some(25_000), usize::MAX),
        (&json("method='json' indent='yes'", &sequence), None, 2_000_000),
        (&json("method='json' build-tree='yes'", &format!("<r>{rows}</r>")), Some(25_000), usize::MAX),
        (&json("method='json'", map), Some(25_000), usize::MAX),
        (&json("method='adaptive'", items), Some(25_000), usize::MAX),
        (&json("item-separator='-'", strings), Some(25_000), usize::MAX),
        (&json("method='xml' build-tree='no'", strings), Some(25_000), usize::MAX),
    ];
    for (declarations, left, fails_after) in sheets {
        let sheet = with_output(declarations).unwrap();
        let (resources, total) = endless("<e n=\"1\">some text</e>", left);
        let behind = Arc::new(AtomicUsize::new(0));
        let (read, most) = (Arc::clone(&total), Arc::clone(&behind));
        let open = move |_: Option<&str>| -> std::io::Result<Box<dyn Write>> {
            Ok(Box::new(Watching {
                read: Arc::clone(&read),
                written: 0,
                last: 0,
                behind: Arc::clone(&most),
                fails_after,
            }))
        };
        let outcome = transformation(&sheet, resources).write_results(open).run();
        match outcome.into_result() {
            Ok(results) => assert!(left.is_some() && results.principal().is_written()),
            Err(e) => assert!(left.is_none() && e.to_string().contains("the disk is full"), "{e}"),
        }
        let (total, behind) = (total.load(Ordering::Relaxed), behind.load(Ordering::Relaxed));
        assert!(total > 500_000 && behind < 400_000, "{behind} of {total} bytes were in memory");
    }
}

/// The results of a transformation that writes them in parts, and whether the
/// principal one was.
#[track_caller]
fn written(declarations: &str, source: &str) -> Files {
    let sheet = with_output(declarations).unwrap_or_else(|e| panic!("{e}\n{declarations}"));
    let expected = Transformation::new(&sheet).source(document("in.xml", source).root()).output_uri(BASE).run();
    let expected = expected.into_result().unwrap();
    for size in [1, 2, 3, 1024] {
        let files = Files::default();
        let run = Transformation::new(&sheet).source(document("in.xml", source).root()).output_uri(BASE);
        let results = run.write_results(files.open()).result_part_size(size).run().into_result().unwrap();
        for result in [expected.principal()].into_iter().chain(expected.secondary()) {
            let name = result.uri().map_or("", |u| u.strip_prefix(BASE).unwrap());
            let whole = result.to_bytes().unwrap();
            assert_eq!(
                String::from_utf8_lossy(&files.bytes(name)),
                String::from_utf8_lossy(&whole),
                "{size} {declarations}"
            );
            assert!(files.bytes(name) == whole, "{size} {declarations}");
        }
        assert!(results.principal().is_written() && results.secondary().iter().all(|r| r.is_written()));
        // The same as text in memory.
        let run = Transformation::new(&sheet).source(document("in.xml", source).root()).output_uri(BASE);
        let results = run.text_results(true).result_part_size(size).run().into_result().unwrap();
        assert_eq!(results.secondary().len(), expected.secondary().len());
        let pairs = expected.secondary().iter().zip(results.secondary());
        for (tree, text) in [(expected.principal(), results.principal())].into_iter().chain(pairs) {
            assert_eq!(text.serialize().unwrap(), tree.serialize().unwrap(), "text, {size} {declarations}");
            assert!(text.to_bytes().unwrap() == tree.to_bytes().unwrap(), "text, {size} {declarations}");
            assert_eq!(text.output_params().method, tree.output_params().method, "text, {size} {declarations}");
            assert_eq!(text.uri(), tree.uri());
            assert!(text.document().is_none() && text.value().is_empty() && !text.is_written());
        }
        if size == 1 {
            continue;
        }
        if size == 1024 {
            return files;
        }
    }
    Files::default()
}

/// A stylesheet whose own output declaration is the only one.
fn with_output(declarations: &str) -> nimloth_xdm::Result<Stylesheet> {
    let text = common::sheet(declarations);
    let text = match declarations.contains("<xsl:output ") {
        true => text.replacen("<xsl:output omit-xml-declaration='yes' indent='no'/>", "", 1),
        false => text,
    };
    Stylesheet::builder().compile(&document("main.xsl", &text).root())
}

/// The error of a transformation that writes its results in parts.
#[track_caller]
fn write_error(declarations: &str) -> String {
    let sheet = with_output(declarations).unwrap_or_else(|e| panic!("{e}\n{declarations}"));
    let source = document("in.xml", "<a/>").root();
    let run = Transformation::new(&sheet).source(source).write_results(Files::default().open()).result_part_size(1);
    match run.run().into_result() {
        Ok(_) => panic!("no error: {declarations}"),
        Err(e) => e.code().local_name().to_owned(),
    }
}

#[test]
fn html_in_parts() {
    let table = "<table><xsl:for-each select='1 to 40'><tr><td>{.}</td><td><b>x</b> y</td></tr></xsl:for-each></table>";
    for (output, page) in [
        (
            "",
            "<html><head><title>t</title><meta http-equiv='content-type' content='x'><i/></meta><link href='&#xE4;'/></head><body>TABLE</body></html>",
        ),
        ("", "<xsl:comment>c</xsl:comment><html><head/><body><pre> <i>a</i>\n</pre><br/>TABLE</body></html>"),
        (
            "method='html'",
            "<html><head><script>if (a &lt; b) {{ c &amp;&amp; d }}</script><style>a > b</style></head>TABLE</html>",
        ),
        (
            "method='html' normalization-form='NFD'",
            "<html><script>\u{E4}<xsl:text>\u{E4}</xsl:text></script>\u{E4}<p>\u{E4}</p></html>",
        ),
        ("method='html' version='4.01' html-version='4.01'", "<html><head/><frameset><frame/></frameset></html>"),
        (
            "",
            "<html xmlns='http://www.w3.org/1999/xhtml'><head/><body>TABLE<svg xmlns='http://www.w3.org/2000/svg'><g/></svg></body></html>",
        ),
        ("method='html' doctype-system='about:legacy-compat'", "text<p> </p><p/>"),
        // White space, then text: no indentation.
        (
            "method='html'",
            "<div><p/> <xsl:sequence select='\" \"'/>x<p/></div><div xml:space='preserve'><p><q/></p></div>",
        ),
        ("indent='yes'", "<a> <b/> <c> <d/> x <e/></c><f> </f></a>"),
    ] {
        let page = page.replace("TABLE", table);
        let sheet = format!("<xsl:output {output}/><xsl:template match='/' expand-text='yes'>{page}</xsl:template>");
        written(&sheet, "<a/>");
    }
}

/// Text after so much that the start of its element was written.
#[test]
fn late_text_ends_indentation() {
    let body = "<xsl:template match='/' expand-text='yes'><a><xsl:for-each select='1 to 9000'><b><c>{.}</c></b></xsl:for-each>text<b/><b/></a></xsl:template>";
    let files = written(&format!("<xsl:output indent='yes' omit-xml-declaration='yes'/>{body}"), "<a/>");
    let text = files.text("");
    assert!(text.starts_with("<a>\n  <b>\n    <c>1</c>\n  </b>\n  <b>"), "{}", &text[..60]);
    assert!(text.ends_with("<c>9000</c>\n  </b>text<b/><b/></a>"));
}

#[test]
fn json_in_parts() {
    let list = "<xsl:sequence select=\"array {{ 1 to 9, map {{ 'a': [(), 1, 'x'], 'b': array {{ }} }}, /a }}\"/>"
        .replace("{{", "{")
        .replace("}}", "}");
    let map = "<xsl:map><xsl:map-entry key=\"'k'\" select='1 to 1'/><xsl:map-entry key='2'>LIST</xsl:map-entry>\
        <xsl:sequence select=\"map { 'x': 1, 'y': () }, map { }\"/><xsl:for-each select='3 to 9'><xsl:map-entry key='.'/></xsl:for-each>\
        <xsl:map><xsl:map-entry key=\"'n'\"><xsl:map/></xsl:map-entry></xsl:map></xsl:map>"
        .replace("LIST", &list);
    for body in [
        &*list,
        &*map,
        "",
        "<xsl:sequence select='()'/>",
        "<xsl:sequence select=\"if (a) then for $x in 1 return let $y := $x return array { $y, $x ! [.] } else 3\"/>",
        "<xsl:sequence select='[[], [()], (1 to 3) ! position()[. = 2]]'/>",
        "<r>a/b</r>",
        "<xsl:try><xsl:map><xsl:map-entry key='1' select='1 div 0'/></xsl:map><xsl:catch select='[1]'/></xsl:try>",
    ] {
        for output in ["", "indent='yes'", "encoding='UTF-16' normalization-form='NFC'", "allow-duplicate-names='yes'"]
        {
            let sheet = format!(
                "<xsl:output method='json' {output}/><xsl:template match='/' as='item()*'>{body}</xsl:template>"
            );
            written(&sheet, "<a/>");
            let sheet = format!(
                "<xsl:output name='o' method='json' {output}/><xsl:template match='/'><xsl:result-document format='o'>{body}</xsl:result-document></xsl:template>"
            );
            written(&sheet, "<a/>");
        }
    }
    let sheet = |body: &str| {
        format!(
            "<xsl:output name='o' method='json'/><xsl:template match='/'><xsl:result-document format='o'>{body}</xsl:result-document></xsl:template>"
        )
    };
    let entry = "<xsl:map-entry key='1' select='1'/>";
    for (code, body) in [
        ("SERE0023", "<xsl:sequence select='1, 2'/>".to_owned()),
        ("SERE0023", "<xsl:sequence select='[], []'/>".to_owned()),
        ("SERE0023", "<xsl:map/><xsl:map/>".to_owned()),
        ("SERE0023", "<xsl:sequence select='[1, (2, 3)]'/>".to_owned()),
        ("SERE0023", "<xsl:map><xsl:map-entry key='1' select='1, [2]'/></xsl:map>".to_owned()),
        ("SERE0022", "<xsl:sequence select=\"map { 1: 1, '1': 2 }\"/>".to_owned()),
        ("SERE0022", "<xsl:sequence select=\"map { '1': 1, 1: 2 }\"/>".to_owned()),
        ("SERE0022", "<xsl:sequence select=\"map { true(): 1, xs:QName('true'): 2 }\"/>".to_owned()),
        ("SERE0021", "<xsl:sequence select='array { true#0 }'/>".to_owned()),
        ("SERE0020", "<xsl:sequence select='array { 1 to 3, 1 div 0e0 }'/>".to_owned()),
        ("XQDY0137", "<xsl:sequence select='map { 1: 1, 1.0: 2 }'/>".to_owned()),
        ("XTDE3365", format!("<xsl:map>{entry}{entry}</xsl:map>")),
        ("XTDE3365", format!("<xsl:map>{entry}<xsl:map>{entry}</xsl:map></xsl:map>")),
        ("XTTE3375", "<xsl:map><xsl:sequence select='1'/></xsl:map>".to_owned()),
        ("FOAR0001", "<xsl:sequence select='array { 1 to 3, 1 idiv 0 }'/>".to_owned()),
    ] {
        assert_eq!(write_error(&sheet(&body)), code, "{body}");
    }
}

#[test]
fn items_in_parts() {
    let items = "<xsl:sequence select=\"1, 'a', [2, (3, map { 'k': /a })], /a\"/><b>x<c/></b><xsl:comment>c</xsl:comment>t<xsl:copy-of select='/a'/><xsl:sequence select='1 to 20'/>";
    let markup = items.replace("map { 'k': /a }", "4");
    for (output, body) in [
        ("method='adaptive'", items),
        ("method='adaptive' item-separator='; ' indent='yes'", items),
        ("method='adaptive'", ""),
        ("build-tree='no'", &markup),
        ("build-tree='no' item-separator='|' indent='yes'", &markup),
        ("method='xml' build-tree='no' item-separator='|'", &markup),
        ("method='html' build-tree='no'", &markup),
        ("method='text' build-tree='no' item-separator=''", &markup),
        ("method='xml' build-tree='no' standalone='yes' omit-xml-declaration='no'", "<b/>"),
        ("item-separator='|'", &markup),
        ("method='html' item-separator='|' indent='yes'", &markup),
        ("build-tree='no'", "<xsl:sequence select='1, 2'/>"),
        ("build-tree='no'", "<html><head/></html><p/>"),
    ] {
        let sheet = format!("<xsl:output {output}/><xsl:template match='/' as='item()*'>{body}</xsl:template>");
        written(&sheet, "<a/>");
        let sheet = format!("<xsl:output {output}/><xsl:template match='/'>{body}</xsl:template>");
        written(&sheet, "<a/>");
    }
    let sheet =
        |output: &str, body: &str| format!("<xsl:output {output}/><xsl:template match='/'>{body}</xsl:template>");
    for (code, output, body) in [
        ("SENR0001", "build-tree='no' method='xml'", "<a/><xsl:attribute name='x'/>"),
        ("SENR0001", "build-tree='no' method='xml'", "<xsl:map/>"),
        ("SEPM0004", "build-tree='no' method='xml' doctype-system='a'", "<a/><a/>"),
        ("SEPM0004", "build-tree='no' method='xml' doctype-system='a'", "<a/><xsl:sequence select='1'/>"),
        ("SEPM0004", "method='xml' doctype-system='a'", "<a/>x<a/>"),
        ("SEPM0004", "method='xml' standalone='no'", "<a/><a/>"),
        ("SEPM0004", "method='xml' standalone='no'", "<xsl:comment/>"),
        ("SERE0015", "method='html'", "<p/><xsl:processing-instruction name='p'>></xsl:processing-instruction>"),
    ] {
        assert_eq!(write_error(&sheet(output, body)), code, "{output} {body}");
    }
}

#[test]
fn serialization_in_parts() {
    let body = "<xsl:template match='/'><a xmlns:p='urn:p' p:x='1'><xsl:comment>c</xsl:comment><b/>&lt;&amp;]]&gt;\u{E4}\u{1F600}<c>x<d xmlns=''>1</d>y</c><xsl:processing-instruction name='q'>r</xsl:processing-instruction><e> </e></a></xsl:template>";
    for output in [
        "method='xml'",
        "name='o' method='xml' omit-xml-declaration='no' encoding='UTF-16'",
        "name='o' method='xml' omit-xml-declaration='no' byte-order-mark='yes'",
        "method='xml' encoding='ISO-8859-1'",
        "cdata-section-elements='c d'",
        "normalization-form='NFD'",
        "use-character-maps='m'",
        "undeclare-prefixes='yes' version='1.1'",
        "method='text'",
        "method='text' encoding='UTF-16' byte-order-mark='yes'",
        "name='o' indent='yes'",
        "doctype-system='a.dtd'",
        "name='o' omit-xml-declaration='no' standalone='yes'",
        "item-separator='-'",
        "name='o' indent='yes' cdata-section-elements='c d'",
        "indent='yes' suppress-indentation='c'",
        "method='html'",
        "method='html' indent='no' version='4.01' doctype-public='-//W3C//DTD HTML 4.01//EN' encoding='ASCII'",
        "method='xhtml'",
        "name='o' method='xhtml' omit-xml-declaration='no' doctype-system='a.dtd' cdata-section-elements='c'",
        "method='json'",
        "method='json' build-tree='yes'",
        "method='json' build-tree='yes' normalization-form='NFD'",
        "method='json' build-tree='yes' json-node-output-method='html' use-character-maps='m'",
        "method='adaptive' build-tree='yes' indent='yes'",
        "method='adaptive'",
    ] {
        let maps =
            "<xsl:character-map name='m'><xsl:output-character character='x' string='[xx]'/></xsl:character-map>";
        // A map cannot be an element, so that the content for JSON is text.
        let body =
            if output == "method='json'" { "<xsl:template match='/' as='item()*'>text</xsl:template>" } else { body };
        written(&format!("<xsl:output {output}/>{maps}{body}"), "<a/>");
        let body = body.replace("match='/'>", "match='/'><xsl:result-document format='o'>");
        let body = body.replace("</xsl:template>", "</xsl:result-document></xsl:template>");
        if let Some(output) = output.strip_prefix("name='o' ") {
            written(&format!("<xsl:output name='o' {output}/>{maps}{body}"), "<a/>");
        }
    }
    // Items at the top, and nothing at all.
    written(
        "<xsl:template match='/'>a<b/>c<xsl:sequence select='1, 2'/><xsl:copy-of select='.'/></xsl:template>",
        "<a/>",
    );
    written("<xsl:template match='/'/>", "<a/>");
    let files = written(
        "<xsl:template match='/'><xsl:for-each select='1 to 3'><xsl:result-document href='{.}.xml'><r>{.}</r></xsl:result-document></xsl:for-each><p/></xsl:template>",
        "<a/>",
    );
    assert_eq!((files.text("2.xml").as_str(), files.text("").as_str()), ("<r>2</r>", "<p/>"));
    // Within xsl:try, nothing is written of what failed.
    let attempt = "<xsl:template match='/'><a><xsl:try><xsl:sequence select='1 to 3'/><b/><xsl:sequence select='1 div 0'/><xsl:catch>c</xsl:catch></xsl:try></a>\
        <xsl:try><xsl:result-document href='r.xml'><r/></xsl:result-document><xsl:catch/></xsl:try></xsl:template>";
    let files = written(attempt, "<a/>");
    assert_eq!((files.text("").as_str(), files.text("r.xml").as_str()), ("<a>c</a>", "<r/>"));
    // Another result for the URI of one that failed.
    let files = written(
        "<xsl:template match='/'><p/><xsl:try><xsl:result-document href='r.xml'><a><b/><c/>text<xsl:sequence select='1 div 0'/></a></xsl:result-document>\
         <xsl:catch><xsl:result-document href='r.xml'><d/></xsl:result-document></xsl:catch></xsl:try></xsl:template>",
        "<a/>",
    );
    assert_eq!(files.text("r.xml"), "<d/>");
}

#[test]
fn indentation_in_parts() {
    // White space depends on what comes later: text ends it for the element that
    // it is in, after elements were written there.
    let many = "<i><j>1</j><k/></i>".repeat(700);
    for content in [
        "<a><b/><c><d>1</d><e/></c></a>",
        "<a><b/><c/>text<d><e/></d></a>",
        "<a><b><c/><d/></b><xsl:text> </xsl:text><e/></a>",
        "<a><b/><xsl:text>&#10; </xsl:text></a>",
        "<a xml:space='preserve'><b/><c xml:space='default'><d/><e/></c></a>",
        "<a><xsl:comment>c</xsl:comment><b/><xsl:processing-instruction name='p'>q</xsl:processing-instruction></a>",
        "<a><b><xsl:comment>c</xsl:comment></b><b><c/><xsl:comment>c</xsl:comment>t</b></a>",
        "<a/><b><c/></b><xsl:comment>c</xsl:comment>",
        "<a><p>x<q><r/><s/></q>y</p><p><q><r/></q></p></a>",
        "<a>{''}<b/>{''}</a>",
        "<a><b xml:id=' i  j '/><c xmlns='urn:c'><d xmlns=''/></c></a>",
        "<a><b/><xsl:value-of select=\"'&lt;x>'\" disable-output-escaping='yes'/><c/></a>",
        &format!("<a>{many}</a>"),
        &format!("<a><b>{many}</b>text<c>{many}</c></a>"),
        &format!("<a>{many}text<c>{many}</c></a>"),
    ] {
        for output in [
            "indent='yes'",
            "indent='yes' omit-xml-declaration='yes' suppress-indentation='b'",
            "indent='yes' cdata-section-elements='j b a'",
            "indent='yes' doctype-system='a.dtd'",
            "method='xhtml' indent='yes'",
            "method='html' indent='yes'",
            "indent='no'",
        ] {
            let standalone = output.contains("doctype") && content.starts_with("<a/><b>");
            if standalone {
                continue;
            }
            written(
                &format!("<xsl:output {output}/><xsl:template match='/' expand-text='yes'>{content}</xsl:template>"),
                "<a/>",
            );
        }
    }
    let files = written(
        "<xsl:output indent='yes' omit-xml-declaration='yes'/><xsl:template match='/'><a><b><c/></b><d>x<e/></d></a></xsl:template>",
        "<a/>",
    );
    assert_eq!(files.text("").trim(), "<a>\n  <b>\n    <c/>\n  </b>\n  <d>x<e/></d>\n</a>");
}

#[test]
fn pages_in_parts() {
    // The element `meta` for the encoding replaces those of the stylesheet.
    let rows = "<tr><td>1</td><td><br/><b>x</b> y</td></tr>".repeat(400);
    for head in [
        "<head/>",
        "<head><title>t</title></head>",
        "<head><meta http-equiv='Content-Type' content='text/html; charset=x'/><title>t</title></head>",
        "<head><title>t</title><meta charset='x'/><meta name='n' content='c'/></head>",
        "",
    ] {
        for body in [
            "<body><p>a<br/>b &amp; c</p></body>",
            &format!("<body><script>a &lt; b</script><table>{rows}</table></body>"),
        ] {
            for output in [
                "method='html'",
                "method='html' indent='no' version='5'",
                "method='xhtml' indent='no'",
                "method='xhtml' include-content-type='no'",
                "method='html' encoding='ISO-8859-1' escape-uri-attributes='no'",
            ] {
                let space = if output.contains("xhtml") { " xmlns='http://www.w3.org/1999/xhtml'" } else { "" };
                written(
                    &format!(
                        "<xsl:output {output}/><xsl:template match='/'><html{space}>{head}{body}</html></xsl:template>"
                    ),
                    "<a/>",
                );
            }
        }
    }
}

#[test]
fn errors_of_results() {
    let source = document("in.xml", "<a/>");
    let sheet = compile("<xsl:template match='/'><a>\u{E4}</a><xsl:result-document href='x.xml'><b/></xsl:result-document></xsl:template>").unwrap();
    let run = || Transformation::new(&sheet).source(source.root()).output_uri(BASE);
    let outcome = run().write_results(|_| Err(std::io::Error::other("read-only"))).run();
    let error = outcome.into_result().unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");
    // What was written cannot be had a second time.
    let files = Files::default();
    let results = run().write_results(files.open()).run().into_result().unwrap();
    assert!(results.principal().is_written());
    assert!(results.principal().serialize().is_err() && results.principal().to_bytes().is_err());
    // A character that the encoding does not have, in a comment (SERE0008).
    let sheet = compile("<xsl:output encoding='US-ASCII'/><xsl:template match='/'><a><xsl:comment>\u{E4}</xsl:comment></a></xsl:template>").unwrap();
    let run =
        Transformation::new(&sheet).source(source.root()).write_results(Files::default().open()).result_part_size(1);
    assert!(run.run().into_result().unwrap_err().is("SERE0008"));
    // With results as text, it is an error of the transformation, whatever the size.
    for size in [1, 1024] {
        let run = Transformation::new(&sheet).source(source.root()).text_results(true).result_part_size(size);
        assert!(run.run().into_result().unwrap_err().is("SERE0008"));
    }
    // What is written is not kept as text.
    let sheet = compile("<xsl:template match='/'><a/></xsl:template>").unwrap();
    let files = Files::default();
    let run = Transformation::new(&sheet).source(source.root()).text_results(true).write_results(files.open());
    assert!(run.run().into_result().unwrap().principal().is_written());
    assert_eq!(files.text(""), "<a/>");
}

#[test]
fn steps_of_large_results() {
    // Output that goes on after the tree was given up still counts.
    let sheet = compile(
        "<xsl:template match='/'><a><xsl:for-each select='1 to 100000000'><b/></xsl:for-each></a></xsl:template>",
    )
    .unwrap();
    let source = document("in.xml", "<a/>");
    let limits = EvaluationLimits::default().max_steps(300_000);
    let run = Transformation::new(&sheet).source(source.root()).text_results(true).limits(limits);
    let error = run.run().into_result().unwrap_err();
    assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{error}");
}

#[test]
fn reads_and_writes() {
    // A document that was streamed cannot be replaced (XTDE1500).
    let declarations = format!(
        "{MODE}<xsl:template match='/'><xsl:result-document href='in.xml'>{{count(//b)}}</xsl:result-document></xsl:template>"
    );
    let sheet = compile(&declarations).unwrap();
    let principal = compile(&format!("{MODE}<xsl:template match='/'><n>{{count(//b)}}</n></xsl:template>")).unwrap();
    for size in [1, 1024] {
        let run = transformation(&principal, readers(&[("in.xml", BOOKS)])).output_uri(&format!("{BASE}in.xml"));
        let outcome = run.write_results(Files::default().open()).result_part_size(size).run();
        assert!(outcome.into_result().unwrap_err().is("XTDE1500"));
        let run = transformation(&sheet, readers(&[("in.xml", BOOKS)])).output_uri(BASE);
        let outcome = run.write_results(Files::default().open()).result_part_size(size).run();
        assert!(outcome.into_result().unwrap_err().is("XTDE1500"));
    }
}

/// What is written in parts cannot be read before it is complete. The parts were taken for the whole.
#[test]
fn reads_what_is_being_written() {
    let read = |call: &str| {
        compile(&format!("{MODE}<xsl:template match='/'><n><xsl:copy-of select='//b'/>{{{call}}}</n></xsl:template>"))
            .unwrap()
    };
    let old = || readers(&[("in.xml", BOOKS), ("out.xml", "<old/>")]);
    for call in ["count(doc('out.xml'))", "count(document('out.xml'))", "string-length(unparsed-text('out.xml'))"] {
        let sheet = read(call);
        let run = |uri: &str| {
            let run = transformation(&sheet, old()).output_uri(&format!("{BASE}{uri}"));
            run.write_results(Files::default().open()).result_part_size(1).run().into_result()
        };
        assert!(run("out.xml").unwrap_err().is("XTDE1500"), "{call}");
        run("other.xml").unwrap_or_else(|e| panic!("{call}: {e}"));
    }
}

/// Who wants the feature gets the check of the rules for it as well (§27.5).
#[test]
fn the_feature() {
    let declarations = "<xsl:template match='/'>{system-property('xsl:supports-streaming')}<xsl:if test='true()' use-when=\"system-property('xsl:supports-streaming') = 'yes'\">!</xsl:if></xsl:template>";
    for (builder, expected) in [
        (Stylesheet::builder(), "no"),
        (Stylesheet::builder().check_streamability(true), "yes!"),
        (Stylesheet::builder().check_streamability(true).claim_streaming(false), "no"),
        (Stylesheet::builder().claim_streaming(true), "yes!"),
    ] {
        let sheet = common::compile_with(builder, declarations).unwrap();
        let source = document("in.xml", "<a/>");
        assert_eq!(principal(Transformation::new(&sheet).source(source.root()).run()).unwrap(), expected);
    }
}

#[test]
fn long_rows_of_operators() {
    let names: Vec<_> = (0..50).map(|i| format!("e{i}")).collect();
    let content: String = (0..50).rev().map(|i| format!("<e{i}/><x/>")).collect();
    let source = format!("<a n='2'>{content}</a>");
    let expected: String = (0..50).rev().map(|i| format!("<e{i}/>")).collect();
    let union = names.join(" | ");
    streams(&format!("<xsl:template match='a'><xsl:copy-of select='{union}'/></xsl:template>"), &source, &expected);
    let rules = "<xsl:template match='a'><xsl:apply-templates select='*'/></xsl:template><xsl:template match='x'/>";
    streams(&format!("{rules}<xsl:template match='{union}'><xsl:copy/></xsl:template>"), &source, &expected);

    let sum = vec!["@n"; 40].join(" + ");
    streams(&format!("<xsl:template match='a'>{{{sum}}}</xsl:template>"), &source, "80");
    streams(&format!("<xsl:template match='a'>{{count(x) + {sum}}}</xsl:template>"), &source, "130");
    // Nobody can read the content twice.
    let twice = format!("{MODE}<xsl:template match='a'>{{count(x) + {sum} + count(x)}}</xsl:template>");
    assert!(compile_with(Stylesheet::builder().check_streamability(true), &twice).unwrap_err().is("XTSE3430"));
    gives(&twice, &source, "180");
}

/// The content that several branches keep belongs to a node as well.
#[test]
fn accumulators_for_kept_content() {
    let declarations = "<xsl:mode streamable='yes' use-accumulators='#all'/>
        <xsl:accumulator name='c' streamable='yes' initial-value='0'>
          <xsl:accumulator-rule match='*' select='$value + 1'/></xsl:accumulator>
        <xsl:function name='f:ins' streamability='absorbing'><xsl:param name='n' as='element()*'/>
          <xsl:for-each select='$n'>{accumulator-before('c')}{.},</xsl:for-each></xsl:function>";
    let copy = "<xsl:sequence><xsl:copy-of select='r'/></xsl:sequence>";
    let call = "<xsl:sequence><xsl:sequence select='f:ins(r/*)'/></xsl:sequence>";
    let source = "<r><a/><b><c/></b></r>";
    for (branches, expected) in [
        (format!("{copy}{call}"), "<r><a/><b><c/></b></r>2,3,"),
        (format!("{call}{copy}"), "2,3,<r><a/><b><c/></b></r>"),
    ] {
        let sheet =
            format!("{declarations}<xsl:template match='/'><o><xsl:fork>{branches}</xsl:fork></o></xsl:template>");
        let result = principal(read(&sheet, &[("in.xml", source)])).unwrap();
        assert!(result.contains(expected), "{result}");
    }
}

/// An error in one branch is the error of the instruction.
#[test]
fn errors_in_templates_of_branches() {
    let mode = "<xsl:mode streamable='yes'/><xsl:mode name='k' streamable='yes' on-no-match='shallow-skip'/>
        <xsl:template match='c' mode='k'><v><xsl:value-of select='xs:integer(.)'/></v></xsl:template>";
    let apply = "<xsl:sequence><xsl:apply-templates select='*' mode='k'/></xsl:sequence>";
    let fork = format!("<o><xsl:fork>{apply}{apply}</xsl:fork></o>");
    let caught = format!("<xsl:try>{fork}<xsl:catch errors='*:FORG0001'><caught/></xsl:catch></xsl:try>");
    let sheet = |body: &str| format!("{mode}<xsl:template match='/'>{body}</xsl:template>");
    let run = |body: &str, text: &str| principal(read(&sheet(body), &[("in.xml", &format!("<r><c>{text}</c></r>"))]));
    assert!(run(&caught, "x").unwrap().contains("<caught/>"));
    assert!(run(&fork, "x").unwrap_err().is("FORG0001"));
    assert!(run(&fork, "1").unwrap().contains("<v>1</v><v>1</v>"));
}

/// Values that grow with every element, with a type: the time grows with their length, not its square.
#[test]
fn growing_values() {
    let start = std::time::Instant::now();
    let source = format!("<r>{}</r>", "<a/>".repeat(30_000));
    let files: &[(&str, &str)] = &[("in.xml", &source)];
    let accumulator = "<xsl:mode streamable='yes' use-accumulators='#all'/>
        <xsl:accumulator name='l' streamable='yes' as='xs:integer*' initial-value='()'>
          <xsl:accumulator-rule match='a' select='$value, 1'/></xsl:accumulator>
        <xsl:template match='r'><o><xsl:value-of select='count(a)'/>:<xsl:value-of select='count(accumulator-after(&quot;l&quot;))'/></o></xsl:template>";
    assert!(principal(read(accumulator, files)).unwrap().contains(">30000:30000<"));
    let in_memory = accumulator.replace("streamable='yes'", "");
    assert!(principal(read(&in_memory, files)).unwrap().contains(">30000:30000<"));
    let iterate = "<xsl:mode streamable='yes'/><xsl:template match='/'><xsl:iterate select='r/a'>
        <xsl:param name='v' as='xs:integer*' select='()'/>
        <xsl:on-completion><o><xsl:value-of select='count($v)'/></o></xsl:on-completion>
        <xsl:next-iteration><xsl:with-param name='v' select='$v, 1'/></xsl:next-iteration></xsl:iterate></xsl:template>";
    assert!(principal(read(iterate, files)).unwrap().contains(">30000<"));
    // Types that nothing is converted to, and those for several others.
    for (ty, item) in [("element()*", "."), ("node()*", "."), ("xs:numeric*", "1.5"), ("map(*)*", "map{}")] {
        let rules = "<xsl:template match='/'><xsl:value-of select=\"count(fold-left(r/a, (),
            function($all as TYPE, $a as node()) as TYPE { $all, $a/(ITEM) }))\"/></xsl:template>";
        let rules = rules.replace("TYPE", ty).replace("ITEM", item);
        assert!(principal(read(&rules, files)).unwrap().contains("30000"), "{ty}");
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// Text beside the only element that a document type declaration permits is an error, also for results in parts.
#[test]
fn results_that_are_no_documents() {
    for method in ["xml", "xhtml"] {
        for content in ["t<a/>", "<a/>t", "<xsl:text> </xsl:text><a/>", "<a/><b/>"] {
            let sheet = compile(&format!(
                "<xsl:output method='{method}' doctype-system='s.dtd' build-tree='no'/>\
                 <xsl:template name='xsl:initial-template'>{content}</xsl:template>"
            ))
            .unwrap();
            let run = || Transformation::new(&sheet);
            let whole = run().run().into_result().and_then(|results| results.principal().serialize());
            assert!(whole.unwrap_err().is("SEPM0004"), "{method} {content}");
            for size in [1, 1000] {
                let files = Files::default();
                let parts = run().write_results(files.open()).result_part_size(size).run().into_result();
                assert!(parts.is_err_and(|error| error.is("SEPM0004")), "{method} {content} {size}");
            }
        }
    }
}

/// `has-children` looks at the next event only: what follows can still be read.
#[test]
fn children_that_are_not_read_yet() {
    streams(
        "<xsl:template match='/'><xsl:apply-templates select='*/*'/></xsl:template>\
         <xsl:template match='*'><e n='{name()}' c='{has-children()}'><xsl:value-of select='.'/></e></xsl:template>",
        "<d><a/><b>x</b><c><i>y</i>z</c><f><!--c--></f><g></g><h> </h></d>",
        "<e n=\"a\" c=\"false\"/><e n=\"b\" c=\"true\">x</e><e n=\"c\" c=\"true\">yz</e><e n=\"f\" c=\"true\"/>\
         <e n=\"g\" c=\"false\"/><e n=\"h\" c=\"true\"> </e>",
    );
}

/// The operands of a union and the like are read before nodes are compared.
#[test]
fn operands_that_are_read() {
    for (select, expected) in [
        ("head(*) | head(b)", "<o><a/><b/></o>"),
        ("head(b) | head(*)", "<o><a/><b/></o>"),
        ("head(*) intersect head(a)", "<o><a/></o>"),
        ("head(*) except head(b)", "<o><a/></o>"),
    ] {
        streams(
            &format!("<xsl:template match='/*'><o><xsl:copy-of select='{select}'/></o></xsl:template>"),
            "<r><a/><b/></r>",
            expected,
        );
    }
}

/// A rule of an accumulator for the end of an element can ask for another accumulator there.
#[test]
fn accumulators_that_use_others_at_the_end() {
    let declarations = "<xsl:mode streamable='yes' use-accumulators='#all'/><xsl:mode name='s' streamable='yes' use-accumulators='#all'/>\
        <xsl:accumulator name='c' streamable='yes' initial-value='0'><xsl:accumulator-rule match='*' select='$value + 1'/></xsl:accumulator>\
        <xsl:accumulator name='t' streamable='yes' initial-value='()'><xsl:accumulator-rule match='b' phase='end' select=\"$value, accumulator-after('c')\"/></xsl:accumulator>\
        <xsl:template match='b' mode='s'><t>{accumulator-after('t')}</t></xsl:template>\
        <xsl:template match='/'><div><xsl:apply-templates mode='s'/></div></xsl:template>";
    streams(declarations, "<a><b>x</b></a>", "<div><t>2</t></div>");
    streams(declarations, "<a><b>x</b><c/><b><d/></b></a>", "<div><t>2</t><t>2 5</t></div>");
}

/// Copies are in memory, and their elements can be in each other: what paths find in them is in document order.
#[test]
fn paths_in_copies() {
    let source = "<d><s><s><p>1</p><s><p>2</p><b/></s><p>3</p></s><p>4</p></s><s><p>5</p></s></d>";
    for (select, expected) in [
        ("copy-of(s)//s/p", "1 2 3"),
        ("copy-of(s)//p", "1 2 3 4 5"),
        ("copy-of(s)//s//p", "1 2 3"),
        ("snapshot(s)//s//p", "1 2 3"),
        ("copy-of(.)//p[1]", "1 2 4 5"),
        ("copy-of(s)//s/string(p[1])", "1 2"),
        ("s/copy-of(.)//p[last()]", "2 3 4 5"),
        ("copy-of(s)//s/p/copy-of(.)", "1 2 3"),
        ("head(copy-of(s)//s/p)", "1"),
        ("(copy-of(s)//s/p)[2]", "2"),
        ("count(copy-of(s)//s//p)", "3"),
        ("copy-of(s)//s/(p | b)/name()", "p p b p"),
        ("copy-of(s)//s/@none", ""),
    ] {
        let content = format!("<xsl:template match='/*'><xsl:value-of select='{select}'/></xsl:template>");
        streams(&content, source, expected);
        let content =
            format!("<xsl:template match='/*'><xsl:for-each select='{select}'>[{{.}}]</xsl:for-each></xsl:template>");
        let expected: String = expected.split_ascii_whitespace().map(|item| format!("[{item}]")).collect();
        streams(&content, source, &expected);
    }
    let mixed = "<xsl:template match='/*'><xsl:value-of select='copy-of(s)//s/(p, 1)'/></xsl:template>";
    let outcome = principal(read(&format!("{MODE}{mixed}"), &[("in.xml", source)]));
    assert!(outcome.unwrap_err().is("XPTY0018"));
}
