//! Validation with schemas of ISO Schematron.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, Resources};
use nimloth_schematron::{FindingKind, Report, Schema, Validation};
use nimloth_xdm::{CancellationToken, Document, Error, ErrorCategory, Result};
use nimloth_xml::{ParseOptions, parse_str};

fn document(uri: &str, text: &str) -> Document {
    parse_str(text, &ParseOptions::default().document_uri(uri.to_owned()).line_numbers(true)).unwrap()
}

fn schema_text(attributes: &str, content: &str) -> String {
    format!("<schema xmlns='http://purl.oclc.org/dsdl/schematron' {attributes}>{content}</schema>")
}

fn compile(content: &str) -> Result<Schema> {
    Schema::parse(&schema_text("queryBinding='xslt2'", content))
}

fn run(content: &str, source: &str) -> Result<Report> {
    compile(content)?.validate(&document("urn:in", source).root())
}

fn has_code(error: &Error, code: &str) -> bool {
    error.to_string().contains(&format!("[{code}]"))
}

/// The messages, in order.
fn messages(report: &Report) -> Vec<String> {
    report.findings().iter().map(|f| f.message()).collect()
}

fn finds(content: &str, source: &str, expected: &[&str]) {
    let report = run(content, source).unwrap_or_else(|e| panic!("{content}: {e}"));
    assert_eq!(messages(&report), expected, "{content}");
}

fn fails(content: &str, code: &str) {
    let error = run(content, "<a/>").map(|r| messages(&r)).expect_err(content);
    assert!(has_code(&error, code), "{content}: {error}");
}

/// A rule with an assertion that always fails.
fn always(context: &str, message: &str) -> String {
    format!("<rule context=\"{context}\"><assert test='false()'>{message}</assert></rule>")
}

#[test]
fn assertions_and_reports() {
    let content = "<pattern><rule context='n'><assert test='. > 1' id='a'>low <value-of select='.'/></assert>\
        <report test='. > 2' id='r'>high <name/></report></rule></pattern>";
    let report = run(content, "<d><n>1</n><n>2</n><n>3</n></d>").unwrap();
    assert_eq!(messages(&report), ["low 1", "high n"]);
    let kinds: Vec<_> = report.findings().iter().map(|f| f.kind()).collect();
    assert_eq!(kinds, [FindingKind::FailedAssert, FindingKind::SuccessfulReport]);
    assert_eq!(report.findings()[1].location(), "/Q{}d[1]/Q{}n[3]");
    assert_eq!(report.findings()[0].to_string(), "a: low 1 (at /Q{}d[1]/Q{}n[1], line 1)");
    assert_eq!((report.is_valid(), report.fired_rules()), (false, 3));
    assert!(run(content, "<n>2</n>").unwrap().is_valid());
}

#[test]
fn the_first_rule_of_a_pattern_counts() {
    let rules = format!("{}{}{}", always("b[@x]", "1"), always("b", "2"), always("*", "3"));
    let source = "<a><b x=''/><b/></a>";
    finds(&format!("<pattern>{rules}</pattern>"), source, &["3", "1", "2"]);
    // Other patterns look at all nodes again, and groups apply each rule alone.
    finds(
        &format!("<pattern>{rules}</pattern><pattern>{}</pattern>", always("b", "4")),
        source,
        &["3", "1", "2", "4", "4"],
    );
    finds(&format!("<group>{rules}</group>"), source, &["1", "2", "2", "3", "3", "3"]);
}

#[test]
fn every_kind_of_node_can_be_the_context() {
    let source = "<a b='1'>t<!--c--><?p i?></a>";
    for (context, location) in [
        ("/", "/"),
        ("a", "/Q{}a[1]"),
        ("@b", "/Q{}a[1]/@b"),
        ("a/text()", "/Q{}a[1]/text()[1]"),
        ("comment()", "/Q{}a[1]/comment()[1]"),
        ("processing-instruction()", "/Q{}a[1]/processing-instruction(p)[1]"),
        ("/a | /x", "/Q{}a[1]"),
        ("//a[@b = 1]", "/Q{}a[1]"),
    ] {
        let report = run(&format!("<pattern>{}</pattern>", always(context, "m")), source).unwrap();
        let locations: Vec<_> = report.findings().iter().map(|f| f.location()).collect();
        assert_eq!(locations, [location], "{context}");
    }
}

#[test]
fn locations_are_those_of_fn_path() {
    let source =
        document("urn:in", "<a xmlns='u' xmlns:p='v'><p:b p:c='' d=''/><b/>x<p:b><!--1--><!--2--><?t?></p:b></a>");
    let content = format!("<pattern>{}</pattern>", always("node() | @* | /", "m"));
    let report = compile(&content).unwrap().validate(&source.root()).unwrap();
    assert_eq!(report.findings().len(), 11);
    for finding in report.findings() {
        let sheet = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
            <xsl:output method='text'/><xsl:template match='.'><xsl:value-of select='path(.)'/></xsl:template></xsl:stylesheet>";
        let sheet = nimloth_xslt::Stylesheet::parse(sheet).unwrap();
        let run = nimloth_xslt::Transformation::new(&sheet).source(finding.node().clone()).run();
        assert_eq!(run.into_result().unwrap().principal().serialize().unwrap(), finding.location());
    }
}

#[test]
fn namespaces_come_from_ns() {
    let ns = "<ns prefix='q' uri='urn:q'/>";
    let source = "<p:a xmlns:p='urn:q'/>";
    finds(&format!("{ns}<pattern>{}</pattern>", always("q:a", "<name/>")), source, &["p:a"]);
    fails(&format!("<pattern>{}</pattern>", always("q:a", "m")), "XPST0081");
    fails("<ns prefix='q' uri='a'/><ns prefix='q' uri='b'/>", "NMLT0006");
    fails("<ns prefix='xmlns' uri='a'/>", "NMLT0006");
}

#[test]
fn variables_of_all_levels() {
    let source = "<a><n>2</n><n>3</n></a>";
    let rule = "<rule context='n'><let name='r' value='. * $s'/><assert test='$r = 0'>\
        <value-of select='$s, $p, $r, $c/x/@y'/></assert></rule>";
    let content = format!(
        "<let name='s' value='count(//n)'/><let name='c'><x xmlns='' y='7'/></let>\
         <pattern><let name='p' value='$s + 10'/>{rule}</pattern>"
    );
    finds(&content, source, &["2 12 4 7", "2 12 6 7"]);
    // Inner ones hide those of outer levels, which keep their own values.
    let content = "<let name='x' value='1'/><let name='y' value='$x * 10'/>\
        <pattern><let name='x' value='$x + 1'/><rule context='a'><assert test='false()'><value-of select='$x, $y'/></assert>\
        </rule></pattern><pattern><rule context='a'><let name='x' value='5'/><assert test='false()'><value-of select='$x, $y'/>\
        </assert></rule></pattern><pattern><rule context='a[$x = 1]'><assert test='false()'>outer</assert></rule></pattern>";
    finds(content, source, &["2 10", "5 10", "outer"]);
    for twice in [
        "<let name='x' value='1'/><let name='x' value='1'/>",
        "<pattern><let name='x' value='1'/><let name='x' value='1'/></pattern>",
        "<pattern><rule context='a'><let name='x' value='1'/><let name='x' value='1'/></rule></pattern>",
        "<phase id='p'><let name='x' value='1'/><let name='x' value='1'/></phase>",
        // The same names with other prefixes, which can come later.
        "<let name='p:x' value='1'/><let name='q:x' value='1'/><ns prefix='p' uri='u'/><ns prefix='q' uri='u'/>",
        "<ns prefix='p' uri='u'/><ns prefix='q' uri='u'/><pattern><rule context='a'><let name='p:x' value='1'/>\
         <let name='q:x' value='1'/></rule></pattern>",
    ] {
        fails(twice, "NMLT0006");
    }
    fails("<pattern><rule context='a'><assert test='$x'/></rule></pattern>", "XPST0008");
    fails("<let name='x'/>", "NMLT0006");
}

#[test]
fn typed_variables() {
    let rule = always("a", "<value-of select='$n instance of xs:integer'/>");
    let content = |ty: &str| {
        format!(
            "<ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/><let name='n' value='/a' {ty}/><pattern>{rule}</pattern>"
        )
    };
    finds(&content("as='xs:integer'"), "<a>1</a>", &["true"]);
    finds(&content(""), "<a>1</a>", &["false"]);
    assert_eq!(run(&content("as='xs:integer'"), "<a>x</a>").unwrap_err().category(), ErrorCategory::Type);
}

#[test]
fn phases() {
    let content = format!(
        "<phase id='one'><active pattern='a'/><let name='v' value='1'/></phase>\
         <phase id='two'><active pattern='a'/><active pattern='b'/><let name='v' value='2'/></phase>\
         <let name='v' value='0'/><pattern id='a'>{}</pattern><pattern id='b'>{}</pattern>",
        always("a", "a<value-of select='$v'/>"),
        always("a", "b<value-of select='$v'/>")
    );
    let with = |attributes: &str, phase: Option<&str>| {
        let text = schema_text(&format!("queryBinding='xslt2' {attributes}"), &content);
        let mut builder = Schema::builder();
        if let Some(phase) = phase {
            builder = builder.phase(phase);
        }
        let schema = builder.compile(&document("urn:s", &text).root())?;
        assert_eq!(schema.phases(), ["one", "two"]);
        Ok::<_, nimloth_xdm::Error>(messages(&schema.validate(&document("urn:in", "<a/>").root())?).join(" "))
    };
    assert_eq!(with("", None).unwrap(), "a0 b0");
    assert_eq!(with("", Some("one")).unwrap(), "a1");
    assert_eq!(with("defaultPhase='two'", None).unwrap(), "a2 b2");
    assert_eq!(with("defaultPhase='two'", Some("#DEFAULT")).unwrap(), "a2 b2");
    assert_eq!(with("defaultPhase='two'", Some("#ALL")).unwrap(), "a0 b0");
    assert!(has_code(&with("", Some("three")).unwrap_err(), "NMLT0005"));
    assert!(has_code(&with("", Some("#ANY")).unwrap_err(), "NMLT0005"));
    assert!(has_code(&with("defaultPhase='three'", None).unwrap_err(), "NMLT0006"));
    fails("<phase id='p'><active pattern='none'/></phase>", "NMLT0006");
    fails("<phase id='p'/><phase id='p'/>", "NMLT0006");
}

#[test]
fn documents_choose_their_phase() {
    let content = format!(
        "<ns prefix='x' uri='urn:x'/><let name='kind' value='string(/*/@kind)'/>\
         <phase id='none'><active pattern='b'/></phase>\
         <phase id='one' when=\"$kind = 'one'\"><active pattern='a'/><let name='v' value='1'/></phase>\
         <phase id='two' when='x:d/b'><active pattern='a'/><active pattern='b'/><let name='v' value='2'/></phase>\
         <phase id='bad' when='error()'><active pattern='a'/><let name='v' value='3'/></phase>\
         <pattern id='a'>{}</pattern><pattern id='b'>{}</pattern>",
        always("/*", "a<value-of select='$v'/>"),
        always("/*", "b")
    );
    let text = schema_text("queryBinding='xslt2'", &content.replace("when='error()'", ""));
    let builder = || Schema::builder().phase("#ANY");
    let schema = builder().compile(&document("urn:s", &text).root()).unwrap();
    assert_eq!(schema.phase(), "#ANY");
    assert_eq!(schema.phases().len(), 4);
    let run = |source: &str| {
        let document = document("urn:in", source);
        // The condition is about the document, also if only an element is validated.
        let element = document.root().children().next().unwrap();
        let report = schema.validate(&document.root())?;
        assert_eq!(schema.validate(&element)?.phase(), report.phase());
        Ok::<_, Error>(format!("{} {}", report.phase(), messages(&report).join(" ")))
    };
    assert_eq!(run("<a kind='one'/>").unwrap(), "one a1");
    assert_eq!(run("<d xmlns='urn:x'><b xmlns=''/></d>").unwrap(), "two a2 b");
    // The first one counts.
    assert_eq!(run("<d kind='one' xmlns='urn:x'><b xmlns=''/></d>").unwrap(), "one a1");
    assert!(has_code(&run("<a/>").unwrap_err(), "NMLT0005"));
    // Conditions after one that holds are not evaluated, and errors are not hidden.
    let text = schema_text("queryBinding='xslt2'", &content);
    let schema = builder().compile(&document("urn:s", &text).root()).unwrap();
    assert_eq!(schema.validate(&document("urn:in", "<a kind='one'/>").root()).unwrap().phase(), "one");
    assert!(has_code(&schema.validate(&document("urn:in", "<a/>").root()).unwrap_err(), "FOER0000"));
    let wrong = text.replace("when='error()'", "when='1 +'");
    assert!(has_code(&builder().compile(&document("urn:s", &wrong).root()).unwrap_err(), "XPST0003"));
    // With the name of a phase, its condition does not count.
    let named = Schema::builder().phase("two").compile(&document("urn:s", &text).root()).unwrap();
    assert_eq!(messages(&named.validate(&document("urn:in", "<a/>").root()).unwrap()), ["a2", "b"]);
    let limits = EvaluationLimits::default().max_steps(5);
    let error = Validation::new(&schema).limits(limits).run(&document("urn:in", "<a kind='one'/>").root()).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
}

#[test]
fn a_phase_can_be_for_a_part_of_the_document() {
    let content = format!(
        "<phase id='p' from='/a/b'><active pattern='x'/></phase><pattern id='x'>{}</pattern>",
        always("*", "<name/>")
    );
    let text = schema_text("queryBinding='xslt3' defaultPhase='p'", &content);
    let report = Schema::parse(&text).unwrap().validate(&document("urn:in", "<a><c/><b><d/></b></a>").root()).unwrap();
    assert_eq!(messages(&report), ["b", "d"]);
}

#[test]
fn abstract_patterns() {
    let content = "<pattern abstract='true' id='t'><param name='limit' value='10'/><title>T</title>\
        <rule context='$row'><let name='n' value='count($cell)'/><assert test='$n le $limit' id='i'>\
        <value-of select='$n'/> <name path='name($cell[1])'/></assert></rule></pattern>\
        <pattern is-a='t' id='p1'><param name='row' value='tr'/><param name='cell' value='td'/><param name='limit' value='1'/></pattern>\
        <pattern is-a='t' id='p2'><param name='cell' value='li | td'/><param name='row' value='ul'/></pattern>";
    let source = format!("<a><tr><td/><td/></tr><tr><td/></tr><ul>{}</ul></a>", "<li/>".repeat(11));
    let report = run(content, &source).unwrap_err();
    // `$cell[1]` has several meanings here: parameters are text.
    assert!(report.category() != ErrorCategory::Limit);
    let content = content.replace("li | td", "li");
    let report = run(&content, &source).unwrap();
    assert_eq!(messages(&report), ["2 td", "11 li"]);
    assert_eq!(report.findings()[1].pattern_id(), Some("p2"));
    assert_eq!(report.findings()[0].test(), "$n le 1");
    assert_eq!(report.findings()[0].rule().context(), "tr");
    fails("<pattern is-a='none'/>", "NMLT0006");
    fails("<pattern abstract='true' id='t'><param name='x'/></pattern><pattern is-a='t'/>", "NMLT0006");
    fails("<pattern abstract='true' id='t'/><group is-a='t'/>", "NMLT0006");
    fails("<pattern abstract='true' id='t'/><pattern is-a='t'><rule context='a'/></pattern>", "NMLT0006");
}

#[test]
fn abstract_rules() {
    let check = "<assert test='false()'><name/></assert>";
    let content = format!(
        "<rules><rule abstract='true' id='g'><let name='v' value='1'/><assert test='$v = 2'>g</assert></rule></rules>\
         <pattern><rule abstract='true' id='l'>{check}<extends rule='g'/></rule>\
         <rule context='a'><extends rule='l'/></rule><rule context='b'><extends rule='g'/>{check}</rule></pattern>"
    );
    finds(&content, "<a><b/></a>", &["a", "g", "g", "b"]);
    fails("<pattern><rule context='a'><extends rule='x'/></rule></pattern>", "NMLT0006");
    // Those in a pattern are only for that pattern.
    fails(
        "<pattern><rule abstract='true' id='x'/></pattern><pattern><rule context='a'><extends rule='x'/></rule></pattern>",
        "NMLT0006",
    );
    fails(
        "<pattern><rule abstract='true' id='x'><extends rule='x'/></rule><rule context='a'><extends rule='x'/></rule></pattern>",
        "NMLT0006",
    );
}

#[test]
fn messages_with_elements() {
    let content = "<pattern><rule context='a'><assert test='false()' see='s' icon='i' fpi='f' xml:lang='en'>\
        An <emph>a <value-of select='@n'/></emph>, <span class='{c}'>s</span><dir value='rtl'>d</dir> \
        <x:b xmlns:x='urn:x' y='{@n}'/><xsl:value-of xmlns:xsl='http://www.w3.org/1999/XSL/Transform' select='1 + 1'/>\
        </assert></rule></pattern>";
    let report = run(content, "<a n='5'/>").unwrap();
    assert_eq!(messages(&report), ["An a 5, sd 2"]);
    let svrl = nimloth_xml::serialize_node(&report.to_svrl().unwrap().root());
    let text = "<svrl:text see=\"s\" icon=\"i\" fpi=\"f\" xml:lang=\"en\">An <svrl:emph>a 5</svrl:emph>, \
        <svrl:span class=\"{c}\">s</svrl:span><svrl:dir dir=\"rtl\">d</svrl:dir> <x:b xmlns:x=\"urn:x\" y=\"5\"/>2</svrl:text>";
    assert!(svrl.contains(text), "{svrl}");
}

#[test]
fn diagnostics_and_properties() {
    let content = "<pattern><rule context='a'><let name='v' value='3'/>\
        <assert test='false()' diagnostics='d1 d2' properties='p'>m</assert></rule></pattern>\
        <diagnostics><diagnostic id='d1' xml:lang='de'>eins <value-of select='$v'/></diagnostic>\
        <diagnostic id='d2' role='hint'>zwei</diagnostic></diagnostics>\
        <properties><property id='p' scheme='u'><value-of select='@x'/></property></properties>";
    let report = run(content, "<a x='y'/>").unwrap();
    let finding = &report.findings()[0];
    let notes: Vec<_> = finding.diagnostics().iter().map(|d| (d.id(), d.language(), d.text())).collect();
    assert_eq!(notes, [("d1", Some("de"), "eins 3".to_owned()), ("d2", None, "zwei".to_owned())]);
    assert_eq!(finding.properties()[0].text(), "y");
    let svrl = nimloth_xml::serialize_node(&report.to_svrl().unwrap().root());
    for part in [
        "<svrl:diagnostic-reference diagnostic=\"d1\"><svrl:text xml:lang=\"de\">eins 3</svrl:text></svrl:diagnostic-reference>",
        "<svrl:diagnostic-reference diagnostic=\"d2\" role=\"hint\">",
        "<svrl:property-reference property=\"p\" scheme=\"u\"><svrl:text>y</svrl:text></svrl:property-reference><svrl:text>m",
    ] {
        assert!(svrl.contains(part), "{part}\n{svrl}");
    }
    fails("<pattern><rule context='a'><assert test='1' diagnostics='x'/></rule></pattern>", "NMLT0006");
}

#[test]
fn labels_and_subjects() {
    let content = "<pattern><rule context='a' flag='rf' role='rr' subject='b'><let name='how' value=\"'warning', 'x'\"/>\
        <assert test='false()' flag='$how' role='$how' severity='$how' subject='c/@d'>1</assert>\
        <assert test='false()' flag='f g' role='Fatal' subject='none'>2</assert><assert test='false()'>3</assert>\
        </rule></pattern>";
    let report = run(content, "<a><b/><c d=''/></a>").unwrap();
    let [first, second, third] = report.findings() else { panic!() };
    assert_eq!(
        (first.flags().join("|"), first.role(), first.severity()),
        ("warning|x".into(), Some("warning x"), Some("warning x"))
    );
    assert_eq!((second.flags().join("|"), second.role(), second.severity()), ("f|g".into(), Some("Fatal"), None));
    assert_eq!((third.flags().len(), third.role()), (0, None));
    assert!(first.is_marked("WARNING") && second.is_marked("fatal") && second.is_marked("g") && !third.is_marked("rf"));
    assert_eq!((first.rule().role(), first.rule().flags().join("|")), (Some("rr"), "rf".to_owned()));
    let places: Vec<_> = report.findings().iter().map(|f| f.location()).collect();
    assert_eq!(places, ["/Q{}a[1]/Q{}c[1]/@d", "/Q{}a[1]", "/Q{}a[1]/Q{}b[1]"]);
}

#[test]
fn rules_can_visit_other_nodes() {
    let content = "<pattern><rule context='a' visit-each='tokenize(@l) ! string(.)'><assert test='. = \"x\"'>\
        <value-of select='.'/></assert></rule></pattern>";
    // Values have no place in the document, so it is that of the context.
    let report = run(content, "<d><a l='x y z'/></d>").unwrap();
    assert_eq!(messages(&report), ["y", "z"]);
    assert_eq!(report.findings()[1].location(), "/Q{}d[1]/Q{}a[1]");
    assert_eq!(report.fired_rules(), 3);
    let content = "<pattern><rule context='a' visit-each='.//n[. > 1]'><let name='v' value='. * 2'/>\
        <assert test='$v = 4'><value-of select='$v'/></assert></rule></pattern>";
    finds(content, "<a><n>1</n><b><n>2</n><n>3</n></b></a>", &["6"]);
}

#[test]
fn declarations_of_xslt() {
    let content = "<ns prefix='f' uri='urn:f'/><ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/>\
        <let name='factor' value='3'/>\
        <xsl:function xmlns:xsl='http://www.w3.org/1999/XSL/Transform' name='f:times' as='xs:integer'>\
          <xsl:param name='n' as='xs:integer'/><xsl:sequence select='$n * $factor'/></xsl:function>\
        <xsl:key xmlns:xsl='http://www.w3.org/1999/XSL/Transform' name='k' match='i' use='@id'/>\
        <pattern><rule context='r'><assert test=\"f:times(xs:integer(@n)) = 0 or not(key('k', @to))\">\
        <value-of select=\"f:times(xs:integer(@n)), key('k', @to)\"/></assert></rule></pattern>";
    finds(content, "<a><i id='1'>one</i><r n='2' to='1'/><r n='2' to='2'/></a>", &["6 one"]);
    fails("<xsl:output xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/>", "NMLT0002");
    fails(
        "<pattern><rule context='a'><xsl:if test='1' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/></rule></pattern>",
        "NMLT0002",
    );
    // What is not XSLT is for others.
    finds("<x:doc xmlns:x='urn:x'><x:p/></x:doc><pattern><x:y xmlns:x='urn:x'/></pattern>", "<a/>", &[]);
}

#[test]
fn query_bindings() {
    let run = |binding: &str, test: &str| {
        let rule = format!(
            "<pattern><rule context='a'><assert test='{test}'><value-of select='b'/></assert></rule></pattern>"
        );
        let schema = Schema::parse(&schema_text(binding, &rule))?;
        schema.validate(&document("urn:in", "<a><b>1</b><b>2</b></a>").root()).map(|r| messages(&r).join(";"))
    };
    // XPath 1.0 takes the first of several nodes, and compares text as numbers.
    for binding in ["", "queryBinding='xslt'", "queryBinding='XPath'"] {
        assert_eq!(run(binding, "b = 3").unwrap(), "1", "{binding}");
        assert_eq!(run(binding, "\"10\" > \"9\"").unwrap(), "", "{binding}");
    }
    for binding in ["queryBinding='xslt2'", "queryBinding='xpath2'", "queryBinding='xslt3'", "queryBinding='xpath31'"] {
        assert_eq!(run(binding, "b = 3").unwrap(), "1 2", "{binding}");
        assert_eq!(run(binding, "\"10\" > \"9\"").unwrap(), "1 2", "{binding}");
    }
    for binding in ["xquery31", "stx", "exslt", "other"] {
        assert!(has_code(&run(&format!("queryBinding='{binding}'"), "1").unwrap_err(), "NMLT0002"));
    }
}

fn resources(files: &[(&str, &str)]) -> Arc<Resources> {
    let mut resources = Resources::new();
    for (uri, text) in files {
        resources.add_text(uri, text.as_bytes().to_vec());
    }
    Arc::new(resources)
}

const SCH: &str = "xmlns='http://purl.oclc.org/dsdl/schematron'";

#[test]
fn inclusions() {
    let files = resources(&[
        ("http://e/inc/p.sch", &format!("<pattern {SCH} id='p'><include href='r.sch#two'/></pattern>")),
        (
            "http://e/inc/r.sch",
            &format!(
                "<x {SCH}><rule id='one' context='*'/><rule id='two' context='a'><extends href='e.sch'/></rule></x>"
            ),
        ),
        (
            "http://e/inc/e.sch",
            &format!(
                "<rule {SCH} abstract='true' id='e'><assert test='false()'>e<value-of select='$v'/></assert></rule>"
            ),
        ),
        ("http://e/lib.sch", &format!("<library {SCH}><let name='v' value='4'/><include href='inc/p.sch'/></library>")),
        ("http://e/loop.sch", &format!("<schema {SCH}><extends href='loop.sch'/></schema>")),
        ("http://e/bad.sch", "<a>"),
    ]);
    let compile = |content: &str| {
        let schema = document("http://e/main.sch", &schema_text("queryBinding='xslt2'", content));
        Schema::builder().resources(Arc::clone(&files)).compile(&schema.root())
    };
    let source = document("urn:in", "<a/>");
    let report = compile("<extends href='lib.sch'/>").unwrap().validate(&source.root()).unwrap();
    assert_eq!(messages(&report), ["e4"]);
    let report =
        compile("<let name='v' value='1'/><include href='inc/p.sch'/>").unwrap().validate(&source.root()).unwrap();
    assert_eq!(messages(&report), ["e1"]);
    for (content, code) in [
        ("<include href='none.sch'/>", "NMLT0004"),
        ("<include href='bad.sch'/>", "NMLT0003"),
        ("<include/>", "NMLT0006"),
        ("<include href='inc/r.sch#three'/>", "NMLT0006"),
        ("<extends href='inc/p.sch'/>", "NMLT0006"),
        ("<extends href='loop.sch'/>", "NMLT0006"),
        ("<pattern><include href='inc/p.sch'/></pattern>", "NMLT0006"),
    ] {
        let error = compile(content).expect_err(content);
        assert!(has_code(&error, code), "{content}: {error}");
    }
    let error = compile("\n<include href='none.sch'/>").unwrap_err();
    assert!(error.to_string().contains("line 2 of http://e/main.sch"), "{error}");
    // Errors are where the expression is, also in documents that are included.
    let rule =
        |test: &str| format!("<pattern {SCH}>\n<rule context='a'>\n<assert test='{test}'>x</assert></rule></pattern>");
    let files = resources(&[
        ("http://e/good.sch", &rule("1")),
        ("http://e/static.sch", &rule("1 +")),
        ("http://e/dynamic.sch", &rule("1 = \"x\"")),
    ]);
    let compile = |file: &str| {
        let text = schema_text("queryBinding='xslt2'", &format!("<include href='{file}.sch'/>"));
        Schema::builder().resources(Arc::clone(&files)).compile(&document("http://e/main.sch", &text).root())
    };
    let error = compile("static").unwrap_err().to_string();
    assert!(error.contains("line 3 of http://e/static.sch"), "{error}");
    let schema = compile("dynamic").unwrap();
    let error = schema.validate(&source.root()).unwrap_err().to_string();
    assert!(error.contains("line 3 of http://e/dynamic.sch"), "{error}");
    let report = Validation::new(&compile("good").unwrap()).profile(true).run(&source.root()).unwrap();
    let rule = report.profile().unwrap().entries().iter().find(|e| e.text() == "a").map(|e| (e.module(), e.line()));
    assert_eq!(rule, Some((Some("http://e/good.sch"), Some(2))));
    // Without resources there is no access.
    let error =
        Schema::builder().compile(&document("http://e/m", &schema_text("", "<include href='lib.sch'/>")).root());
    assert!(has_code(&error.unwrap_err(), "NMLT0004"));
}

#[test]
fn inclusions_that_grow_have_a_limit() {
    let mut files = Vec::new();
    for i in 0..40 {
        let next = format!("<include href='{}.sch'/>", i + 1).repeat(2);
        files.push((format!("http://e/{i}.sch"), format!("<emph {SCH}>{next}</emph>")));
    }
    for i in 0..40 {
        let next = format!("<extends href='l{}.sch'/>", i + 1).repeat(2);
        files.push((format!("http://e/l{i}.sch"), format!("<library {SCH}>{next}</library>")));
    }
    files.push(("http://e/l40.sch".to_owned(), format!("<library {SCH}/>")));
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let schema = document("http://e/main.sch", &schema_text("", "<extends href='l0.sch'/>"));
    let error = Schema::builder().resources(resources(&files)).compile(&schema.root()).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
}

#[test]
fn patterns_for_other_documents() {
    let content =
        "<pattern id='p' documents='/a/b/@href'><rule context='c'><assert test='@ok'><name/></assert></rule></pattern>";
    let schema = compile(content).unwrap();
    let source = document("http://e/x/in.xml", "<a><b href='one.xml'/><b href='../two.xml'/><c/></a>");
    let files = resources(&[("http://e/x/one.xml", "<c ok=''/>"), ("http://e/two.xml", "<d><c/></d>")]);
    let report = Validation::new(&schema).resources(files).run(&source.root()).unwrap();
    assert_eq!(messages(&report), ["c"]);
    assert_eq!(report.findings()[0].node().root().document_uri(), Some("http://e/two.xml"));
    let svrl = nimloth_xml::serialize_node(&report.to_svrl().unwrap().root());
    assert!(svrl.contains("<svrl:active-pattern id=\"p\" documents=\"http://e/two.xml\"/>"), "{svrl}");
    assert!(svrl.contains("<svrl:fired-rule context=\"c\" document=\"http://e/two.xml\"/>"), "{svrl}");
    assert!(schema.validate(&source.root()).is_err());
}

#[test]
fn the_report_in_svrl() {
    let text = schema_text(
        "queryBinding='xslt2' schemaVersion='1.2' schematronEdition='2025'",
        "<title>T  t</title><ns prefix='q' uri='urn:q'/><p>About</p><pattern id='p' role='r'><title>P</title>\
         <rule id='u' context='a'><report test='true()' id='i' flag='x y' severity='error'>m  n</report></rule></pattern>\
         <group><rule context='b'/></group>",
    );
    let report = Schema::parse(&text).unwrap().validate(&document("urn:in", "<a><b/></a>").root()).unwrap();
    let expected = "<svrl:schematron-output xmlns:svrl=\"http://purl.oclc.org/dsdl/svrl\" title=\"T t\" phase=\"#ALL\" \
        schemaVersion=\"1.2\" schematronEdition=\"2025\"><svrl:text>About</svrl:text>\
        <svrl:ns-prefix-in-attribute-values prefix=\"q\" uri=\"urn:q\"/>\
        <svrl:active-pattern id=\"p\" name=\"P\" role=\"r\"/><svrl:fired-rule id=\"u\" context=\"a\"/>\
        <svrl:successful-report id=\"i\" location=\"/Q{}a[1]\" test=\"true()\" flag=\"x y\" severity=\"error\">\
        <svrl:text>m  n</svrl:text></svrl:successful-report><svrl:active-group/><svrl:fired-rule context=\"b\"/></svrl:schematron-output>";
    assert_eq!(nimloth_xml::serialize_node(&report.to_svrl().unwrap().root()), expected);
}

#[test]
fn schemas_that_are_not_valid() {
    for content in [
        "<pattern><rule><assert test='1'/></rule></pattern>",
        "<pattern><rule context='a'><assert>x</assert></rule></pattern>",
        "<pattern><rule context='a'><assert test='1'><value-of/></assert></rule></pattern>",
        "<pattern><assert test='1'/></pattern>",
        "<rule context='a'/>",
        "<unknown/>",
        "<pattern id='p'/><pattern id='p'/>",
        "<pattern abstract='true'/>",
        "<diagnostics><property id='x'/></diagnostics>",
        "<let name='1' value='1'/>",
    ] {
        fails(content, "NMLT0006");
    }
    fails("<param name='x'/>", "NMLT0002");
    assert!(has_code(&Schema::parse("<a/>").unwrap_err(), "NMLT0006"));
    assert!(has_code(&Schema::parse(&format!("<library {SCH}/>")).unwrap_err(), "NMLT0006"));
    assert!(has_code(&Schema::parse("<schema xmlns='http://www.ascc.net/xml/schematron'/>").unwrap_err(), "NMLT0002"));
}

#[test]
fn errors_name_the_line_of_the_schema() {
    let line_of = |content: &str| run(content, "<a/>").unwrap_err().origin().and_then(|o| o.line);
    assert_eq!(line_of("\n<pattern>\n<rule context='a'>\n<assert test='1 +'/></rule></pattern>"), Some(4));
    assert_eq!(line_of("<pattern>\n<rule context='a['/></pattern>"), Some(2));
    assert_eq!(line_of("<pattern>\n\n<rule context='a'><assert\ntest='1 div 0'/></rule></pattern>"), Some(3));
}

#[test]
fn mistakes_in_attributes_are_warnings() {
    let schema = compile("<pattern>\n<rule context='a' flags='x' see='y' z:a='' xmlns:z='u'/></pattern>").unwrap();
    assert_eq!(schema.warnings(), ["the attribute 'flags' of <rule> has no effect (line 2)"]);
}

#[test]
fn limits_and_cancellation() {
    let schema =
        compile("<pattern><rule context='*'><assert test='count(//*) = 1'>m</assert></rule></pattern>").unwrap();
    let source = document("urn:in", &format!("<a>{}</a>", "<b/>".repeat(1000)));
    let run = |steps| Validation::new(&schema).limits(EvaluationLimits::default().max_steps(steps)).run(&source.root());
    assert_eq!(run(500).unwrap_err().category(), ErrorCategory::Limit);
    assert_eq!(run(u64::MAX).unwrap().findings().len(), 1001);
    let token = CancellationToken::new();
    token.cancel();
    assert!(has_code(
        &Validation::new(&schema).cancellation(token.clone()).run(&source.root()).unwrap_err(),
        "NMLT0008"
    ));
    let text = document("urn:s", &schema_text("", "<pattern><rule context='a'/></pattern>"));
    assert!(has_code(&Schema::builder().cancellation(token).compile(&text.root()).unwrap_err(), "NMLT0008"));
    assert_eq!(Schema::builder().max_steps(1).compile(&text.root()).unwrap_err().category(), ErrorCategory::Limit);
}

#[test]
fn schemas_can_be_shared_by_threads() {
    fn shared<T: Send + Sync>(_: &T) {}
    let schema = compile("<pattern><rule context='a'><assert test='false()'>m</assert></rule></pattern>").unwrap();
    let report = schema.validate(&document("urn:in", "<a/>").root()).unwrap();
    shared(&schema);
    shared(&report);
}

#[test]
fn an_element_with_its_content() {
    let source = document("urn:in", "<a><b><c/></b><c/></a>");
    let b = source.root().children().next().unwrap().children().next().unwrap();
    let report = compile(&format!("<pattern>{}</pattern>", always("*", "<name/>"))).unwrap().validate(&b).unwrap();
    assert_eq!(messages(&report), ["b", "c"]);
}

/// The ways of writing that rules for electronic invoices have: functions in the
/// default namespace, and names of rules as parameters that are whole tests.
#[test]
fn how_rules_for_invoices_are_written() {
    let content = "<ns prefix='u' uri='urn:u'/><ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/>\
        <ns prefix='cbc' uri='urn:cbc'/>\
        <function xmlns='http://www.w3.org/1999/XSL/Transform' name='u:mod' as='xs:boolean'>\
          <param name='n' as='xs:string?'/><variable name='sum' select='sum(string-to-codepoints($n) ! (. - 48))'/>\
          <choose><when test='$sum mod 2 = 0'><value-of select='true()'/></when><otherwise><value-of select='false()'/>\
          </otherwise></choose></function>\
        <let name='all' value='//cbc:ID'/><phase id='m'><active pattern='UBL'/></phase>\
        <pattern abstract='true' id='model'><rule context='$Invoice'>\
          <assert test='$BR-CO-10' flag='fatal' id='BR-CO-10'>[BR-CO-10]-Sum <value-of select='count($all)'/></assert>\
          <let name='late' value='count($BR-CO-1)'/><assert test='$late = 1' flag='warning' id='BR-CO-1'>[BR-CO-1] $late</assert>\
        </rule></pattern>\
        <pattern is-a='model' id='UBL'><param name='BR-CO-1' value='cbc:ID'/><param name='Invoice' value='/Invoice | /Note'/>\
          <param name='BR-CO-10' value='u:mod(cbc:ID) or cbc:ID = (&quot;a&quot;)'/></pattern>";
    finds(content, "<Invoice><cbc:ID xmlns:cbc='urn:cbc'>12</cbc:ID></Invoice>", &["[BR-CO-10]-Sum 1"]);
    finds(content, "<Invoice><cbc:ID xmlns:cbc='urn:cbc'>11</cbc:ID></Invoice>", &[]);
    finds(content, "<Note><ID/></Note>", &["[BR-CO-1] $late"]);
}

#[test]
fn the_last_of_two_equal_parameters_counts() {
    let content = "<pattern abstract='true' id='t'><rule context='a'><assert test='$x'>m</assert></rule></pattern>\
        <pattern is-a='t'><param name='x' value='true()'/><param name='x' value='false()'/></pattern>";
    finds(content, "<a/>", &["m"]);
    assert_eq!(
        compile(content).unwrap().warnings(),
        ["the parameter 'x' is there twice, the last value counts (line 1)"]
    );
}

#[test]
fn findings_without_a_message() {
    let content = "<pattern><rule context='a'><assert test='b'/><report test='1' diagnostics='d' properties='p'> </report>\
        <assert test='c'><value-of select='()'/></assert></rule></pattern>\
        <diagnostics><diagnostic id='d'/></diagnostics><properties><property id='p'/></properties>";
    let report = run(content, "<a/>").unwrap();
    assert!(!report.is_valid());
    assert_eq!(messages(&report), ["", "", ""]);
    assert_eq!(report.findings()[0].to_string(), "test=\"b\" (at /Q{}a[1], line 1)");
    assert_eq!((report.findings()[1].diagnostics().len(), report.findings()[1].properties().len()), (1, 1));
}

#[test]
fn the_path_of_name_is_an_expression() {
    finds(
        &format!("<pattern>{}</pattern>", always("a", "<name path='@x'/> <name path='name(*)'/>")),
        "<a x='v'><b/></a>",
        &["v b"],
    );
}

#[test]
fn declarations_cannot_hide_findings() {
    let content = "<xsl:template xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:n='urn:nimloth:schematron' \
        match='b' mode='n:rules0' priority='99'>x</xsl:template><pattern><rule context='b'><assert test='0'/></rule></pattern>";
    assert!(has_code(&run(content, "<b/>").unwrap_err(), "NMLT0002"));
}

#[test]
fn all_errors_at_once() {
    let check = |content: &str| {
        let text = schema_text("queryBinding='xslt2'", content);
        Schema::builder().check(&document("urn:a.sch", &text).root())
    };
    // `$x` is wrong once, although all patterns see it, and a phase with a condition counts as well.
    let errors = check(
        "<let name='v' value='$x'/><phase id='p' when='g()'><active pattern='b'/></phase>
<pattern><rule context='a['><assert test='$y'/></rule></pattern>
<pattern id='b'><rule context='a'><report test='1 +'/></rule></pattern>",
    );
    let mut found: Vec<_> = errors.iter().map(|e| (e.origin().unwrap().line.unwrap(), e.code().local_name())).collect();
    found.sort_unstable();
    assert_eq!(found, [(1, "XPST0008"), (1, "XPST0017"), (2, "XPST0008"), (2, "XTSE0340"), (3, "XPST0003")]);
    assert_eq!(check("<pattern><rule/></pattern>").len(), 1);
    assert!(check("<pattern><rule context='a'><assert test='b'/></rule></pattern>").is_empty());
}

/// A variable that hides another one does not change how others depend on each other.
#[test]
fn hidden_variables_and_others() {
    let rule = |select: &str| {
        format!("<rule context='a'><assert test='false()'><value-of select='{select}'/></assert></rule>")
    };
    // References to variables that come later.
    finds(
        &format!(
            "<let name='b' value='$a + 1'/><let name='a' value='1'/><let name='c' value='0'/>
             <pattern><let name='c' value='1'/>{}</pattern>",
            rule("$a, $b, $c")
        ),
        "<a/>",
        &["1 2 1"],
    );
    // The value sees the variables around it, also with the same name.
    finds(
        &format!(
            "<let name='before' value='$c * 10'/><let name='c' value='1'/><let name='after' value='$c * 100'/>
             <pattern><let name='c' value='$c + 1'/><let name='inner' value='$c * 1000'/>{}</pattern>",
            rule("$before, $c, $after, $inner")
        ),
        "<a/>",
        &["10 2 100 2000"],
    );
    // Values that are content, and types.
    finds(
        &format!(
            "<let name='c' value='1'/><let name='t'><x xmlns=''><xsl:value-of select='$c'
               xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/></x></let>
             <let name='s' value='string($c)' as='xs:string'/><let name='cc' value='7'/>
             <ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/>
             <pattern><let name='c' value='2'/>{}</pattern>",
            rule("$t/x, $s, $cc, $c")
        ),
        "<a/>",
        &["1 1 7 2"],
    );
    // Names that are not references.
    finds(
        &format!(
            "<let name='c' value='string-length(&quot;$c&quot;)'/><let name='d' value='for $c in 5 return $c'/>
             <pattern><let name='c' value='$c + 1'/>{}</pattern>",
            rule("$c, $d")
        ),
        "<a/>",
        &["3 5"],
    );
    fails(&format!("<let name='c' value='$c'/><pattern>{}</pattern>", rule("$c")), "XPST0008");
    fails(
        &format!("<let name='c' value='$c'/><pattern><let name='c' value='$c'/>{}</pattern>", rule("$c")),
        "XPST0008",
    );
}

/// Names were found in the text of a value, and functions of the schema saw the variables of a pattern.
#[test]
fn hidden_variables_by_other_names() {
    let rule = |select: &str| {
        format!("<rule context='a'><assert test='false()'><value-of select='{select}'/></assert></rule>")
    };
    let hides = |value: &str, inner: &str| {
        let pattern = format!("<pattern><let name='c' value='{inner}'/>{}</pattern>", rule("$d"));
        format!("<let name='c' value='1'/><let name='d' value='{value}'/>{pattern}")
    };
    for value in ["$Q{}c + 1", "$(: x :)c + 1", "$ c + 1", "(function() { $c + 1 })()", "for $c in $c return $c + 1"] {
        finds(&hides(value, "10"), "<a/>", &["2"]);
    }
    let itself = |value: &str| {
        let pattern = format!("<pattern><let name='c' value='1'/>{}</pattern>", rule("$c"));
        format!("<let name='c' value='{value}'/>{pattern}")
    };
    for value in ["$c instance of item()", "some $c in $c satisfies true()", "exists($c) (: function :)"] {
        fails(&itself(value), "XPST0008");
    }
    finds(&itself("let $c := 1 return $c"), "<a/>", &["1"]);
    let xsl = "xmlns:xsl='http://www.w3.org/1999/XSL/Transform'";
    let declarations = format!(
        "<ns prefix='f' uri='urn:f'/><xsl:function name='f:c' {xsl} xmlns:f='urn:f'><xsl:sequence select='$c'/></xsl:function>
         <xsl:key name='k' match='b' use='$c' {xsl}/><let name='c' value='&quot;schema&quot;'/>"
    );
    finds(
        &format!(
            "{declarations}<pattern><let name='c' value='&quot;pattern&quot;'/>{}</pattern>",
            rule("f:c(), $c, count(key(&quot;k&quot;, &quot;schema&quot;))")
        ),
        "<a><b/></a>",
        &["schema pattern 1"],
    );
    finds(
        &format!(
            "{declarations}<pattern>{}</pattern>",
            rule("f:c(), $c, count(key(&quot;k&quot;, &quot;schema&quot;))")
        ),
        "<a><b/></a>",
        &["schema schema 1"],
    );
}

/// The position of each node was counted from the first of its siblings.
#[test]
fn places_among_many_siblings() {
    let start = std::time::Instant::now();
    let source = format!("<r>{}</r>", "<a/><b/>".repeat(20_000));
    let report = run(&format!("<pattern>{}</pattern>", always("a", "x")), &source).unwrap();
    let last = report.findings().last().unwrap().location();
    assert_eq!((report.findings().len(), last.as_str()), (20_000, "/Q{}r[1]/Q{}a[20000]"));
    assert!(report.findings().iter().all(|finding| finding.location().starts_with("/Q{}r[1]/Q{}a[")));
    assert!(start.elapsed() < std::time::Duration::from_secs(30));
}

#[test]
fn variables_with_other_prefixes_for_the_same_namespace() {
    let start = "<ns prefix='x' uri='urn:v'/><ns prefix='y' uri='urn:v'/><let name='x:v' value='1'/><let name='w' value='$y:v'/>";
    let rule = always("a", "<value-of select='$x:v, $y:v, $w'/>");
    finds(&format!("{start}<pattern><let name='y:v' value='2'/>{rule}</pattern>"), "<a/>", &["2 2 1"]);
    finds(&format!("{start}<pattern>{rule}</pattern>"), "<a/>", &["1 1 1"]);
}

/// §5.5.4 of XSLT: a pattern with an error does not match. That must not go unnoticed.
#[test]
fn errors_in_contexts_are_warnings() {
    let content = "<ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/><pattern>\
        <rule context=\"invoice[xs:date(@date) ge xs:date('2020-01-01')]\"><assert test='@total'>no total</assert></rule>\
        <rule context='line[2 idiv xs:integer(@n) = 1]'><assert test='false()'>two</assert></rule>\
        <rule context='line'><assert test='false()'>other</assert></rule></pattern>";
    let report = run(
        content,
        "<d><invoice date='x'/><invoice date='y'/><invoice date='2021-01-01'/><line n='0'/><line n='2'/></d>",
    )
    .unwrap();
    // The rule still applies to the others, and the next one can apply instead.
    assert_eq!(messages(&report), ["no total", "other", "two"]);
    let [date, division] = report.warnings() else { panic!("{:?}", report.warnings()) };
    assert!(date.starts_with("a rule does not apply because of an error in its context: "), "{date}");
    assert!(date.contains("FORG0001"), "{date}");
    assert!(division.contains("FOAR0001"), "{division}");
}

#[test]
fn errors_that_are_not_only_warnings() {
    let assertion = "<pattern><rule context='a'><assert test=\"xs:date(@d) = ()\">x</assert></rule></pattern>";
    fails(
        &format!("<ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/>{}", assertion.replace("@d", "'x'")),
        "FORG0001",
    );
    // Variables are no part of a context, also if nothing else uses them.
    for (schema, pattern) in
        [("<let name='v' value=\"doc('none.xml')\"/>", ""), ("", "<let name='v' value=\"doc('none.xml')\"/>")]
    {
        let content = format!(
            "{schema}<pattern>{pattern}<rule context='a[. = $v]'><assert test='true()'>x</assert></rule></pattern>"
        );
        fails(&content, "FODC0002");
    }
    // Limits are never warnings.
    let slow = compile(
        "<pattern><rule context='a[count((1 to 100000)[. = string-length(name(current()))]) = 1]'><assert test='true()'>x</assert></rule></pattern>",
    );
    let slow = slow.and_then(|schema| {
        let limits = EvaluationLimits::default().max_steps(1000);
        Validation::new(&schema).limits(limits).run(&document("urn:in", "<a/>").root())
    });
    assert_eq!(slow.unwrap_err().category(), ErrorCategory::Limit);
    let good = run("<pattern><rule context='a'><assert test='true()'>x</assert></rule></pattern>", "<a/>").unwrap();
    assert_eq!(good.warnings(), [""; 0]);
}

/// Elements of Schematron mean the same in elements of other namespaces in messages.
#[test]
fn messages_with_foreign_elements() {
    let message = |content: &str| {
        let text = schema_text(
            "queryBinding='xslt2' xmlns:h='urn:h' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'",
            &format!("<pattern><rule context='line'><assert test='false()'>{content}</assert></rule></pattern>"),
        );
        Schema::parse(&text)?
            .validate(&document("urn:in", "<d><line n='5'/></d>").root())
            .map(|r| messages(&r).concat())
    };
    for (content, expected) in [
        ("at <h:b k='1'><value-of select='@n'/> of <name/></h:b>!", "at 5 of line!"),
        ("<h:b><h:i><value-of select='@n'/></h:i> <h:i>z</h:i></h:b>", "5 z"),
        ("<h:b><h:i><h:u><emph>e<value-of select='1 + 1'/></emph></h:u></h:i></h:b>", "e2"),
        ("a<xsl:if test='@n'> <value-of select='@n'/> </xsl:if>b", "a5b"),
        ("a<xsl:if test='@m'><value-of select='@n'/></xsl:if>b", "ab"),
    ] {
        assert_eq!(message(content).unwrap(), expected, "{content}");
    }
    for content in ["<h:b><pattern/></h:b>", "<h:b><h:i><assert test='1'/></h:i></h:b>", "<h:b><value-of/></h:b>"] {
        assert!(has_code(&message(content).unwrap_err(), "NMLT0006"), "{content}");
    }
}

/// A long value that is used often in an abstract pattern filled the memory.
#[test]
fn parameters_that_grow() {
    let content = |uses: usize, length: usize| {
        format!(
            "<pattern abstract='true' id='t'><rule context='a'><assert test='{}'>m</assert></rule></pattern>\
             <pattern is-a='t'><param name='x' value='{}0'/></pattern>",
            vec!["$x"; uses].join("+"),
            " ".repeat(length)
        )
    };
    finds(&content(1, 5_000_000), "<a/>", &["m"]);
    finds(&content(100, 100), "<a/>", &["m"]);
    let error = compile(&content(11, 1_000_000)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
    // They count together.
    let twice = content(6, 1_000_000);
    let twice = format!("{twice}<pattern is-a='t'><param name='x' value='{}0'/></pattern>", " ".repeat(1_000_000));
    assert_eq!(compile(&twice).unwrap_err().category(), ErrorCategory::Limit);
}

/// Every expression has the version of the query language, which made a context of its own for each of them.
#[test]
fn many_prefixes_and_rules() {
    let count = 400;
    let prefixes: String = (0..count).map(|i| format!("<ns prefix='p{i}' uri='u{i}'/>")).collect();
    let rules: String = (0..count).map(|i| always(&format!("p{i}:a"), &format!("m{i}"))).collect();
    finds(
        &format!("{prefixes}<pattern>{rules}</pattern>"),
        "<r><a xmlns='u7'/><a xmlns='u399'/><a/></r>",
        &["m7", "m399"],
    );
}
