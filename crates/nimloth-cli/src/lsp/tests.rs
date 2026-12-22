#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use super::scan::Scan;
use super::*;

const SHEET: &str = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' \
                     xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:f='urn:f'>\n";

/// What is shown for documents, each in one line: name, place, kind, code, what is marked, and the message.
fn problems(documents: &[(&str, &str)]) -> Vec<String> {
    let mut state = State::default();
    for (name, text) in documents {
        state.project.open(name, (*text).to_owned());
        state.touch(normalized(name));
    }
    state.check();
    shown(&mut state)
}

fn shown(state: &mut State) -> Vec<String> {
    let mut lines = Vec::new();
    for message in state.diagnostics() {
        let uri = message.get("uri").text().unwrap().to_owned();
        let source = state.project.source(&normalized(&uri)).unwrap();
        for problem in message.get("diagnostics").list() {
            let (start, end) = (problem.at("range/start"), problem.at("range/end"));
            let marked = &source.text.as_str()[source.text.offset(start)..source.text.offset(end)];
            let kind = if problem.get("severity").size() == Some(1) { "error" } else { "warning" };
            let code = problem.get("code").text().unwrap_or("-");
            let line = start.get("line").size().unwrap() + 1;
            let message = problem.get("message").text().unwrap();
            lines.push(format!("{uri}:{line}: {kind} {code} [{marked}] {message}"));
        }
    }
    lines
}

fn sheet(content: &str) -> String {
    format!("{SHEET}{content}</xsl:stylesheet>")
}

#[test]
fn all_errors_of_a_stylesheet() {
    let text = sheet(
        "<xsl:variable name='a' select='1 + $b'/>
<xsl:template match='x[' mode='m'/>
<xsl:template match='y'><p a=\"{f:g(1)}\">
  <xsl:value-of select='a +'/>
  <xsl:if tst='1'/><xsl:call-template name='nix'/>
  <xsl:foo/>
  <xsl:value-of select=\"1 &lt; $c\"/><xsl:value-of select=\"1 + 'a'\"/>
  <xsl:text expand-text='yes'>hello {$d}</xsl:text>
</p></xsl:template>",
    );
    let expected = [
        "a.xsl:2: error XPST0008 [$b] variable $b is not declared",
        "a.xsl:3: error XTSE0340 [[] 'x[' is not a pattern: syntax error: expected an expression, found end of expression",
        "a.xsl:4: error XPST0017 [f:g(1)] unknown function Q{urn:f}g",
        "a.xsl:5: error XPST0003 [+] syntax error: expected an expression, found end of expression",
        "a.xsl:6: error XTSE0010 [xsl:if] the attribute 'test' is missing",
        "a.xsl:6: error XTSE0650 [nix] there is no template 'nix'",
        "a.xsl:7: error XTSE0010 [xsl:foo] is not an instruction",
        "a.xsl:8: error XPST0008 [$c] variable $c is not declared",
        "a.xsl:8: warning XPTY0004 [1 + 'a'] operator '+' is not defined for xs:integer and xs:string",
        "a.xsl:9: error XPST0008 [$d] variable $d is not declared",
    ];
    assert_eq!(problems(&[("a.xsl", &text)]), expected);
    assert_eq!(problems(&[("a.xsl", &sheet("<xsl:variable name='a' select='1'/>"))]), [""; 0]);
    let open = "<a>\n<b></a>";
    let expected = ["a.xsl:2: error NMLT0003 [</a>] end tag </a> does not match start tag <b>"];
    assert_eq!(problems(&[("a.xsl", open)]), expected);
    (0..text.len()).step_by(7).for_each(|end| _ = problems(&[("a.xsl", &text[..end])]));
}

#[test]
fn all_errors_of_rules() {
    let head = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern>\n";
    let text = format!(
        "{head}<rule context='a['><assert test='$x'>a</assert><report test='f()'/></rule>
<rule context='b'><assert test='1 +'>a <value-of select='$z'/></assert></rule></pattern></schema>"
    );
    let expected = [
        "a.sch:2: error XTSE0340 [[] 'a[' is not a pattern: syntax error: expected an expression, found end of expression",
        "a.sch:2: error XPST0008 [$x] variable $x is not declared",
        "a.sch:2: error XPST0017 [f()] unknown function fn:f",
        "a.sch:3: error XPST0003 [+] syntax error: expected an expression, found end of expression",
        "a.sch:3: error XPST0008 [$z] variable $z is not declared",
    ];
    assert_eq!(problems(&[("a.sch", &text)]), expected);
    let text = format!("{head}<rule><assert/></rule></pattern></schema>");
    assert_eq!(problems(&[("a.sch", &text)]), ["a.sch:2: error NMLT0006 [rule] <rule> needs the attribute 'context'"]);
}

const SCHEMA: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>\n";

#[test]
fn errors_of_schemas() {
    let text = format!(
        "{SCHEMA}<xs:element name='a' type='t'/><xs:element name='b' type='xs:strin'/>
<xs:element name='c'><xs:complexType><xs:sequence><xs:element ref='zz'/><xs:element ref='a'/></xs:sequence>
</xs:complexType></xs:element></xs:schema>"
    );
    let expected = [
        "a.xsd:2: error NMLT0006 [t] src-resolve: the type t is not defined",
        "a.xsd:2: error NMLT0006 [xs:strin] src-resolve: 'xs:strin' is not defined",
        "a.xsd:3: error NMLT0006 [zz] src-resolve: 'zz' is not defined",
    ];
    assert_eq!(problems(&[("a.xsd", &text)]), expected);
    let text = format!("{SCHEMA}<xs:element nme='a'/></xs:schema>");
    let expected = ["a.xsd:2: error NMLT0006 [nme] s4s-att-not-allowed: attribute 'nme' is not allowed here"];
    assert_eq!(problems(&[("a.xsd", &text)]), expected);
}

#[test]
fn errors_of_queries() {
    let module = "module namespace m='m';\ndeclare function m:f() { 1 + };";
    let query = "import module namespace m='m' at 'm.xqm';\nm:f()";
    let documents =
        [("file:///x/a.xq", "let $a := 1\nreturn $b + 1"), ("file:///x/m.xqm", module), ("file:///x/q.xq", query)];
    let expected = [
        "file:///x/a.xq:2: error XPST0008 [$b] variable $b is not declared",
        "file:///x/m.xqm:2: error XPST0003 [}] syntax error: expected an expression, found '}'",
        "file:///x/q.xq:1: error XPST0003 [m.xqm] in m.xqm: syntax error: expected an expression, found '}'",
    ];
    assert_eq!(problems(&documents), expected);
}

#[test]
fn documents_are_validated_by_what_they_name() {
    let schema = format!(
        "{SCHEMA}<xs:element name='c'><xs:complexType><xs:sequence><xs:element name='d' type='xs:int'/></xs:sequence>
<xs:attribute name='i' type='xs:int'/></xs:complexType></xs:element></xs:schema>"
    );
    let rules = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern>
        <rule context='d'><assert test='. = 1' id='R' role='warning'>It is not one</assert></rule></pattern></schema>";
    let text = "<?xml-model href='a.sch'?><?xml-model href='none.sch'?>
<c xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='a.xsd' i='x'>\n<d>2</d><e/></c>";
    let documents = [("file:///x/a.xsd", schema.as_str()), ("file:///x/a.sch", rules), ("file:///x/a.xml", text)];
    let expected = [
        "file:///x/a.xml:2: warning - [c] there is no file file:///x/none.sch",
        "file:///x/a.xml:2: error cvc-attribute.3 [i] the attribute i is not valid: 'x' is not a valid lexical form of xs:int",
        "file:///x/a.xml:3: error cvc-complex-type.2.4 [e] the element e is not allowed here; no further elements are allowed",
    ];
    assert_eq!(problems(&documents), expected);
    // Rules are for documents that are valid.
    let text = text.replace("<e/>", "").replace("i='x'", "").replace("<?xml-model href='none.sch'?>", "");
    let expected = ["file:///x/a.xml:3: warning R [d] It is not one"];
    assert_eq!(problems(&[documents[0], documents[1], ("file:///x/a.xml", &text)]), expected);
}

#[test]
fn modules_are_checked_with_what_includes_them() {
    let main = sheet("<xsl:include href='b.xsl'/>\n<xsl:variable name='a' select='1'/>");
    let part = sheet("<xsl:template match='b'><xsl:sequence select='$a, $b'/></xsl:template>");
    let mut state = State::default();
    state.project.open("file:///x/a.xsl", main);
    state.project.open("file:///x/b.xsl", part.clone());
    state.check();
    assert_eq!(shown(&mut state), ["file:///x/b.xsl:2: error XPST0008 [$b] variable $b is not declared"]);
    // What was shown disappears with the error.
    state.notice("textDocument/didChange", &change("file:///x/b.xsl", &part.replace(", $b", "")));
    assert!(state.due().is_some());
    state.check();
    assert!(state.due().is_none());
    let messages = state.diagnostics();
    assert_eq!((messages.len(), messages[0].get("diagnostics").list().len()), (1, 0));
    // On its own the part is not complete.
    state.notice("textDocument/didClose", &change("file:///x/a.xsl", ""));
    state.check();
    assert_eq!(shown(&mut state), ["file:///x/b.xsl:2: error XPST0008 [$a] variable $a is not declared"]);
}

#[test]
fn packages_and_parts() {
    let package = "<xsl:package name='urn:p' version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
                   <xsl:variable name='v' visibility='public' select='1'/></xsl:package>";
    let text = sheet("<xsl:use-package name='urn:p'/><xsl:variable name='a' select='$v, $w'/>");
    let expected = ["a.xsl:2: error XPST0008 [$w] variable $w is not declared"];
    assert_eq!(problems(&[("p.xsl", package), ("a.xsl", &text)]), expected);
    // The package can be used in a module that is included.
    let (module, main) = (
        sheet("<xsl:use-package name='urn:p'/>"),
        sheet("<xsl:include href='m.xsl'/><xsl:variable name='a' select='$v, $w'/>"),
    );
    assert_eq!(
        problems(&[("file:///x/p.xsl", package), ("file:///x/m.xsl", &module), ("file:///x/a.xsl", &main)]),
        ["file:///x/a.xsl:2: error XPST0008 [$w] variable $w is not declared"]
    );
    // What includes this is not known.
    assert_eq!(problems(&[("a.sch", "<rule xmlns='http://purl.oclc.org/dsdl/schematron'/>")]), [""; 0]);
}

fn change(uri: &str, text: &str) -> Json {
    Json::map([
        ("textDocument", Json::map([("uri", uri.into())])),
        ("contentChanges", Json::List(vec![Json::map([("text", text.into())])])),
    ])
}

/// The state with documents, and the place that `|` marks in the last one.
fn at_mark(documents: &[(&str, &str)]) -> (State, Json) {
    let mut state = State { has_snippets: true, ..State::default() };
    let mut params = Json::Null;
    for (name, text) in documents {
        let offset = text.find('|').unwrap_or(0);
        state.project.open(name, text.replacen('|', "", 1));
        let source = state.project.source(&normalized(name)).unwrap();
        let position = source.text.range(&(offset..offset)).get("start").clone();
        params = Json::map([("textDocument", Json::map([("uri", (*name).into())])), ("position", position)]);
    }
    (state, params)
}

/// The text to which a name leads, with its document.
fn definition(documents: &[(&str, &str)]) -> Vec<String> {
    let (mut state, params) = at_mark(documents);
    let found = state.definition(&params).unwrap_or(Json::Null);
    let show = |place: &Json| {
        let uri = place.get("uri").text().unwrap();
        let source = state.project.source(&normalized(uri)).unwrap();
        let range = source.text.offset(place.at("range/start"))..source.text.offset(place.at("range/end"));
        format!("{uri}:{}:{}", source.text.line_of(range.start) + 1, &source.text.as_str()[range])
    };
    found.list().iter().map(show).collect()
}

#[test]
fn definitions_in_stylesheets() {
    let part = sheet(
        "<xsl:function name='f:g'/>\n<xsl:variable name='v'/>\n<xsl:template name='t' mode='a b'/>
<xsl:key name='k' match='a' use='b'/><xsl:mode name='a'/>",
    );
    let find = |text: &str| {
        let main = sheet(&format!("<xsl:include href='b.xsl'/>{text}"));
        definition(&[("file:///x/b.xsl", &part), ("file:///x/a.xsl", &main)])
    };
    assert_eq!(find("<xsl:param name='x' select='1 + f:|g()'/>"), ["file:///x/b.xsl:2:f:g"]);
    assert_eq!(find("<xsl:param name='x' select='|$v'/>"), ["file:///x/b.xsl:3:v"]);
    assert_eq!(find("<xsl:template match='a'><xsl:call-template name='t|'/></xsl:template>"), ["file:///x/b.xsl:4:t"]);
    assert_eq!(find("<xsl:param name='x' select='key(\"|k\", 1)'/>"), ["file:///x/b.xsl:5:k"]);
    let modes = find("<xsl:template match='a'><xsl:apply-templates mode='|a'/></xsl:template>");
    assert_eq!(modes, ["file:///x/b.xsl:4:a b", "file:///x/b.xsl:5:a"]);
    assert_eq!(find("<xsl:import href='|b.xsl'/>"), ["file:///x/b.xsl:1:"]);
    assert_eq!(find("<xsl:param name='x' select='cou|nt(1)'/>"), [""; 0]);
    // Inner variables hide outer ones, and end with their parent.
    let inner = "<xsl:template match='a'>\n<xsl:variable name='v'/><a b='{$v|}'/></xsl:template>";
    assert_eq!(find(inner), ["file:///x/a.xsl:3:v"]);
    let outer = "<xsl:template match='a'><b><xsl:variable name='v'/></b><a b='{$v|}'/></xsl:template>";
    assert_eq!(find(outer), ["file:///x/b.xsl:3:v"]);
    let bound = "<xsl:param name='x' select='let $v := 1 return $v|'/>";
    assert_eq!(find(bound), ["file:///x/a.xsl:2:v"]);
}

#[test]
fn definitions_in_other_documents() {
    let rules = "<schema xmlns='http://purl.oclc.org/dsdl/schematron'><let name='x' value='1'/>
<phase id='p'><active pattern='q|'/></phase>
<pattern id='q'><rule context='a'><let name='x' value='2'/><assert test='$x'/></rule></pattern></schema>";
    assert_eq!(definition(&[("a.sch", rules)]), ["a.sch:3:q"]);
    let inner = rules.replace('|', "").replace("$x", "$|x");
    assert_eq!(definition(&[("a.sch", &inner)]), ["a.sch:3:x"]);
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns='u' targetNamespace='u'>
<xs:include schemaLocation='b.xsd'/><xs:element name='a' type='|t'/></xs:schema>";
    let part = format!("{SCHEMA}<xs:simpleType name='t'/><xs:element name='t'/></xs:schema>");
    assert_eq!(definition(&[("file:///x/b.xsd", &part), ("file:///x/a.xsd", schema)]), ["file:///x/b.xsd:2:t"]);
    let query = "declare function local:f($x, $y) { $x };\nfor $y in 1 return local:|f($y, 1)";
    assert_eq!(definition(&[("a.xq", query)]), ["a.xq:1:local:f"]);
    assert_eq!(definition(&[("a.xq", &query.replace('|', "").replace("{ $x", "{ $|x"))]), ["a.xq:1:x"]);
    assert_eq!(definition(&[("a.xq", &query.replace('|', "").replace("f($y", "f($|y"))]), ["a.xq:2:y"]);
    let query = "import module namespace m='m' at 'm.xqm'; $m:|a";
    let module = "module namespace m='m'; declare variable $m:a:=1;";
    assert_eq!(definition(&[("file:///x/m.xqm", module), ("file:///x/a.xq", query)]), ["file:///x/m.xqm:1:m:a"]);
}

/// The labels of the proposals for a place, and what the first one writes.
fn proposals(name: &str, text: &str) -> (Vec<String>, String) {
    let (mut state, params) = at_mark(&[(name, text)]);
    let found = state.completion(&params).unwrap();
    let labels = found.list().iter().map(|p| p.get("label").text().unwrap().to_owned()).collect();
    let first = found.list().first().and_then(|p| p.at("textEdit/newText").text()).unwrap_or_default();
    (labels, first.to_owned())
}

#[test]
fn proposals_in_stylesheets() {
    let propose = |text: &str| proposals("a.xsl", &sheet(text));
    let has = |text: &str, label: &str| propose(text).0.iter().any(|l| l == label);
    assert!(has("<|", "xsl:template") && !has("<|", "xsl:if"));
    assert!(has("<xsl:template match='a'><xsl:|</xsl:template>", "xsl:if"));
    assert!(has("<xsl:template match='a'><p><|</p></xsl:template>", "xsl:if"));
    assert_eq!(
        propose("<xsl:template match='a'><xsl:choose><|</xsl:choose></xsl:template>").0,
        ["xsl:when", "xsl:otherwise"]
    );
    assert_eq!(propose("<xsl:template match='a'><b>x</|").1, "b>");
    let (labels, first) = propose("<xsl:template match='a' |>");
    assert!(labels.contains(&"mode".to_owned()) && !labels.contains(&"match".to_owned()));
    assert_eq!(first, "name=\"$1\"$0");
    assert_eq!(propose("<xsl:variable name='a' static='|'/>").0, ["yes", "no"]);
    assert_eq!(propose("<xsl:output method='|'/>").0.first().map(String::as_str), None);
    let variables = "<xsl:variable name='abc'/><xsl:function name='f:g'><xsl:param name='x' as='xs:int'/><b a='{|}'/></xsl:function>";
    for label in ["$abc", "$x", "f:g", "count", "current", "key"] {
        assert!(has(variables, label), "{label}");
    }
    let (labels, _) = propose(&variables.replace('|', "$|"));
    assert_eq!(labels, ["$abc", "$x"]);
    assert_eq!(propose("<xsl:template name='t'/><xsl:template match='a'><xsl:call-template name='|'/>").0, ["t"]);
    assert!(has("<xsl:variable name='a' as='|'/>", "xs:integer"));
    assert!(propose("<!-- <| -->").0.is_empty());
}

#[test]
fn proposals_in_other_documents() {
    let rules = |text: &str| format!("<s:schema xmlns:s='http://purl.oclc.org/dsdl/schematron'>{text}</s:schema>");
    assert!(proposals("a.sch", &rules("<|")).0.contains(&"s:pattern".to_owned()));
    assert!(proposals("a.sch", &rules("<s:let name='x'/><s:pattern><s:rule |")).0.contains(&"context".to_owned()));
    let text = rules("<s:let name='xy'/><s:pattern><s:rule context='a[|]'/></s:pattern>");
    assert_eq!(proposals("a.sch", &text).1, "$xy");
    let schema = |text: &str| format!("{SCHEMA}<xs:simpleType name='own'/>{text}</xs:schema>");
    let (labels, _) = proposals("a.xsd", &schema("<xs:element name='a' type='|'/>"));
    assert!(labels.contains(&"own".to_owned()) && labels.contains(&"xs:string".to_owned()));
    assert_eq!(proposals("a.xsd", &schema("<xs:complexType><xs:simpleContent><|")).0.len(), 3);
    assert_eq!(
        proposals("a.xsd", &schema("<xs:attribute name='a' use='|'/>")).0,
        ["optional", "required", "prohibited"]
    );
    let (labels, _) = proposals("a.xq", "declare function local:abc() { 1 }; let $z := 1 return |");
    assert!(["local:abc", "$z", "count"].iter().all(|l| labels.iter().any(|k| k == l)));
    assert!(proposals("a.xml", "<a><|").0.is_empty());
}

#[test]
fn what_names_mean() {
    let hover = |name: &str, text: &str| {
        let (mut state, params) = at_mark(&[(name, text)]);
        state.hover(&params).and_then(|h| h.at("contents/value").text().map(|t| t.replace("```", "").trim().to_owned()))
    };
    let text = "<xsl:function name='f:g' as='xs:int'><xsl:param name='x' as='item()'/></xsl:function>
<xsl:variable name='a' select='f:|g(1)'/>";
    assert_eq!(hover("a.xsl", &sheet(text)).as_deref(), Some("f:g($x as item()) as xs:int"));
    assert!(hover("a.xq", "cou|nt(1)").unwrap().contains("count(item()*) as xs:integer"));
    assert_eq!(hover("a.xq", "declare variable $a as xs:int := 1; |$a").as_deref(), Some("$a as xs:int"));
    assert_eq!(hover("a.xq", "1 |+ 2"), None);
}

#[test]
fn outlines() {
    fn names(symbols: &Json) -> Vec<String> {
        let each = |s: &Json| {
            let inner = names(s.get("children"));
            std::iter::once(s.get("name").text().unwrap().to_owned()).chain(inner).collect::<Vec<_>>()
        };
        symbols.list().iter().flat_map(each).collect()
    }
    let outline = |name: &str, text: &str| {
        let (mut state, params) = at_mark(&[(name, text)]);
        names(&names::symbols(&state.place(&params).unwrap().0))
    };
    let text =
        "<xsl:template match='a' mode='m'/><xsl:template name='t'/><xsl:function name='f:g'/><xsl:param name='p'/>";
    assert_eq!(outline("a.xsl", &sheet(text)), ["template a (m)", "template t", "f:g", "$p"]);
    let text = "<schema xmlns='http://purl.oclc.org/dsdl/schematron'><pattern id='p'><rule context='a'>\
                <assert test='1 &lt; 2'/></rule></pattern></schema>";
    assert_eq!(outline("a.sch", text), ["pattern p", "rule a", "assert 1 < 2"]);
    let text = format!("{SCHEMA}<xs:element name='a'/><xs:complexType name='b'/></xs:schema>");
    assert_eq!(outline("a.xsd", &text), ["element a", "complexType b"]);
    assert_eq!(
        outline("a.xq", "declare variable $a := 1; declare function local:f($x) { 1 }; 2"),
        ["$a", "local:f($x)"]
    );
}

/// What is in the internal subset does not hide the elements after it.
#[test]
fn elements_after_a_document_type() {
    for subset in [
        "[ <!ENTITY n 'x'> ] ",
        "[<!-- ]> -->]",
        "[<!ENTITY n ']>'>]",
        "[<?p ]> ' ?><!ENTITY n \"<a b=']>'/>\"> %p; ]\n",
        " SYSTEM 'a>b' [<!ELEMENT a (b)>]",
        "",
    ] {
        let scan = Scan::new(&format!("<!DOCTYPE a {subset}><a><b/></a>"));
        assert_eq!((scan.elements.len(), scan.name(0), scan.name(1)), (2, "a", "b"), "{subset}");
    }
    // Not complete yet.
    for text in ["<!DOCTYPE a [<!ENTITY n '", "<!DOCTYPE a", "<!DOCTYPE a [<!ENTITY n '>]><a/>", "<!"] {
        Scan::new(text);
    }
}

/// Finding the prefixes takes the whole text, so it must not be done for each function.
#[test]
fn many_functions() {
    let functions: String = (0..6000).map(|i| format!("declare function m:f{i}($m:a) {{ 1 }};\n")).collect();
    let text = format!("module namespace m = 'urn:m';\n{functions}");
    let mut state = State::default();
    state.project.open("a.xqm", text);
    let start = std::time::Instant::now();
    let source = state.project.source(&normalized("a.xqm")).unwrap();
    let found = names::definitions(&source);
    assert_eq!((found.len(), found[1].key.as_str(), found[0].key.as_str()), (12_000, "{urn:m}f0", "{urn:m}a"));
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

/// A rule must not keep the server busy forever.
#[test]
fn rules_that_take_too_long() {
    let rules = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='a'>
        <assert test='every $x in 1 to 10000000000 satisfies $x > 0'>a</assert></rule></pattern></schema>";
    let found = problems(&[("urn:r.sch", rules), ("urn:a.xml", "<?xml-model href='urn:r.sch'?><a/>")]);
    assert!(found.len() == 1 && found[0].contains("the validation failed"), "{found:?}");
}

/// Schemas in files can have any encoding.
#[test]
fn encodings_of_files() {
    let directory = std::env::temp_dir().join(format!("nimloth-lsp-encodings-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let schema = |encoding: &str| {
        format!(
            "<?xml version='1.0' encoding='{encoding}'?><xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>\
             <xs:element name='a'><xs:simpleType><xs:restriction base='xs:string'><xs:enumeration value='M\u{FC}ller'/>\
             </xs:restriction></xs:simpleType></xs:element></xs:schema>"
        )
    };
    let latin = schema("ISO-8859-1").chars().map(|c| u8::try_from(c).unwrap()).collect::<Vec<u8>>();
    let wide = "\u{FEFF}".chars().chain(schema("UTF-16").chars()).collect::<String>();
    let wide: Vec<u8> = wide.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (name, bytes) in [("latin.xsd", latin), ("wide.xsd", wide), ("plain.xsd", schema("UTF-8").into_bytes())] {
        std::fs::write(directory.join(name), bytes).unwrap();
        let uri = nimloth::uri::file_path_to_uri(&directory.join("a.xml").display().to_string());
        let document = |text: &str| {
            format!(
                "<a xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='{name}'>{text}</a>"
            )
        };
        assert_eq!(problems(&[(&uri, &document("M\u{FC}ller"))]), [""; 0], "{name}");
        assert_eq!(problems(&[(&uri, &document("Mller"))]).len(), 1, "{name}");
    }
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Long lines, many undefined names and end tags without elements took quadratic time.
#[test]
fn large_documents() {
    let start = std::time::Instant::now();
    let variables: String = (0..10_000).map(|i| format!("<xsl:variable name='\u{1F600}v{i}'/>")).collect();
    let mut state = State::default();
    state.project.open("a.xsl", sheet(&variables));
    let symbols = names::symbols(&state.project.source(&normalized("a.xsl")).unwrap());
    assert_eq!(symbols.list().len(), 10_000);
    let names: String = (0..10_000).map(|i| format!("<xs:element name='e{i}' type='t{i}'/>\n")).collect();
    let schema = format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>\n{names}</xs:schema>");
    let found = problems(&[("a.xsd", &schema)]);
    assert_eq!(found.len(), 10_000);
    Scan::new(&("<a>".repeat(100_000) + &"</b>".repeat(100_000)));
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

#[test]
fn columns_in_long_lines() {
    let line = "a\u{1F600}\u{E4}b".repeat(3000);
    let text = super::text::Text::new(format!("x\n{line}\ny{line}"));
    for (offset, _) in text.as_str().char_indices().step_by(97) {
        let line = text.line_of(offset);
        let start = text.as_str()[..offset].rfind('\n').map_or(0, |i| i + 1);
        let expected = text.as_str()[start..offset].encode_utf16().count();
        let place = text.range(&(offset..offset));
        assert_eq!(place.at("start/line").size(), Some(line));
        assert_eq!(place.at("start/character").size(), Some(expected), "{offset}");
        assert_eq!(text.offset(place.get("start")), offset);
    }
}

/// A new folder for a test.
fn folder(name: &str) -> (std::path::PathBuf, impl Fn(&str) -> String) {
    let directory = std::env::temp_dir().join(format!("nimloth-lsp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let base = nimloth::uri::file_path_to_uri(&directory.join("x").display().to_string());
    (directory, move |file: &str| format!("{}{file}", base.trim_end_matches('x')))
}

/// What is not saved counts, however a reference spells the name of a file.
#[test]
fn spellings_of_references() {
    let (directory, uri) = folder("spellings");
    let empty = sheet("");
    let variable = sheet("<xsl:variable name='v'/>");
    let mut cases = vec![
        ("\u{DC}.xsl", "\u{DC}.xsl"),
        ("a b.xsl", "a b.xsl"),
        ("\u{FC}.xsl", "%c3%bc.xsl"),
        ("e[1].xsl", "e[1].xsl"),
    ];
    if cfg!(windows) {
        cases.push(("Case.xsl", "case.xsl"));
    }
    for (name, href) in cases {
        std::fs::write(directory.join(name), &empty).unwrap();
        let main = sheet(&format!("<xsl:include href='{href}'/><xsl:variable name='w' select='$v'/>"));
        assert_eq!(problems(&[(&uri("main.xsl"), &main), (&uri(name), &variable)]), [""; 0], "{name}");
    }
    let schema =
        |content: &str| format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{content}</xs:schema>");
    std::fs::write(directory.join("\u{E4}.xsd"), schema("")).unwrap();
    let main = schema("<xs:include schemaLocation='\u{E4}.xsd'/><xs:element name='e' type='t'/>");
    let part = schema("<xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType>");
    assert_eq!(problems(&[(&uri("main.xsd"), &main), (&uri("\u{E4}.xsd"), &part)]), [""; 0]);
    std::fs::write(directory.join("m\u{FC}.xqm"), "module namespace m='urn:m';").unwrap();
    let main = "import module namespace m = 'urn:m'\nat \"m\u{FC}.xqm\"; m:f()";
    let module = "module namespace m='urn:m'; declare function m:f() { 1 };";
    assert_eq!(problems(&[(&uri("main.xq"), main), (&uri("m\u{FC}.xqm"), module)]), [""; 0]);
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Only what is really wrong is an error, and only once.
#[test]
fn errors_that_there_are_not() {
    let xml = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='http://www.w3.org/XML/1998/namespace'>\
               <xs:attribute name='lang' type='xs:language'/></xs:schema>";
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
<xs:annotation><xs:appinfo><j:javaType xmlns:j='urn:j' type='java.lang.String'/></xs:appinfo></xs:annotation>
<xs:import namespace='http://www.w3.org/XML/1998/namespace' schemaLocation='xml.xsd'/>
<xs:element name='e' type='nope'/><xs:complexType name='c'><xs:attribute ref='xml:lang'/></xs:complexType></xs:schema>";
    let found = problems(&[("file:///n/a.xsd", schema), ("file:///n/xml.xsd", xml)]);
    assert!(!found.is_empty() && found.iter().all(|line| line.contains("nope")), "{found:?}");
    let module = "module namespace m=\"http://x/?a=1&amp;b=2\"; declare function m:f(){1};";
    assert_eq!(problems(&[("file:///n/m.xqm", module)]), [""; 0]);
    let using = sheet("<xsl:include href='p.xsl'/>");
    let part = sheet("<xsl:variable name='a' select='$b'/>");
    let found = problems(&[("file:///n/1.xsl", &using), ("file:///n/2.xsl", &using), ("file:///n/p.xsl", &part)]);
    assert_eq!(found.len(), 1, "{found:?}");
}

/// Files that are gone or have changed count as they are now.
#[test]
fn documents_that_depend_on_others() {
    let (directory, uri) = folder("dependent");
    let mut state = State::default();
    std::fs::write(directory.join("top.xsl"), sheet("<xsl:include href='part.xsl'/>")).unwrap();
    let part = |name: &str| sheet(&format!("<xsl:variable name='a' select='${name}'/>"));
    let mut change = |name: &str, text: String| {
        state.project.open(&uri(name), text);
        state.touch(normalized(&uri(name)));
        state.check();
        shown(&mut state)
    };
    assert!(change("part.xsl", part("v"))[0].contains("[$v]"));
    std::fs::remove_file(directory.join("top.xsl")).unwrap();
    assert!(change("part.xsl", part("w"))[0].contains("[$w]"));
    assert_eq!(change("part.xsl", sheet("")), [""; 0]);
    // The rules of a document use a stylesheet.
    let rules = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><ns prefix='f' uri='urn:f'/>\
                 <xsl:include xmlns:xsl='http://www.w3.org/1999/XSL/Transform' href='lib.xsl'/>\
                 <pattern><rule context='a'><assert test='f:g()'>no</assert></rule></pattern></schema>";
    std::fs::write(directory.join("r.sch"), rules).unwrap();
    let library =
        |value: &str| sheet(&format!("<xsl:function name='f:g'><xsl:sequence select='{value}()'/></xsl:function>"));
    assert_eq!(change("lib.xsl", library("true")), [""; 0]);
    let document = "<?xml-model href='r.sch' schematypens='http://purl.oclc.org/dsdl/schematron'?><a/>".to_owned();
    assert_eq!(change("i.xml", document), [""; 0]);
    assert_eq!(change("lib.xsl", library("false")).len(), 1);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn names_as_queries_can_write_them() {
    for text in [
        "import  module namespace m = 'urn:m'\n at\n'm.xqm'; m:|f()",
        "import module namespace m = 'urn:m' at 'm.xqm' (: ; :) ; m:|f()",
        "import module namespace m = 'urn:&#x6D;' at 'm.xqm'; m:|f()",
        "import module 'urn:m' at 'm.xqm'; Q{urn:m}|f()",
    ] {
        let module = "module namespace m='urn:m'; let $x := '(:' return 1; declare\nfunction m:f() { 1 };";
        let found = definition(&[("file:///n/m.xqm", module), ("file:///n/a.xq", text)]);
        assert_eq!(found, ["file:///n/m.xqm:2:m:f"], "{text}");
    }
    let text =
        "declare function local:count($a as item()) { 1 }; Q{http://www.w3.org/2005/xquery-local-functions}|count(1)";
    assert_eq!(definition(&[("a.xq", text)]), ["a.xq:1:local:count"]);
    let (mut state, params) = at_mark(&[("a.xq", "declare function local:h($p as item()){1}; loc|")]);
    let found = state.completion(&params).unwrap();
    let texts: Vec<_> =
        found.list().iter().filter_map(|p| p.at("textEdit/newText").text().map(str::to_owned)).collect();
    assert!(texts.contains(&"local:h($1)$0".to_owned()), "{texts:?}");
}

/// Neither many errors in one line nor many open documents take quadratic time.
#[test]
fn many_errors_and_documents() {
    let start = std::time::Instant::now();
    let values: String = (0..5_000).map(|i| format!("<xsl:value-of select='$v{i}'/>")).collect();
    let found = problems(&[("a.xsl", &sheet(&format!("<xsl:template match='/'>{values}</xsl:template>")))]);
    assert_eq!(found.len(), 5_000);
    assert!(found[4_999].contains("[$v4999]"));
    let variables: String = (0..1_000).map(|i| format!("<xsl:variable name='v{i}'/>\n")).collect();
    let mut state = State::default();
    for i in 0..60 {
        let name = format!("{i}.xsl");
        state.project.open(&name, sheet(&variables));
        state.touch(normalized(&name));
        state.check();
    }
    assert_eq!(shown(&mut state), [""; 0]);
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// What other documents use counts as well, not only what they are made of.
#[test]
fn users_of_schemas_and_packages() {
    let (directory, uri) = folder("users");
    let mut state = State::default();
    let change = |state: &mut State, name: &str, text: &str| {
        state.project.open(&uri(name), text.to_owned());
        state.touch(normalized(&uri(name)));
        state.check();
    };
    let schema = |name: &str| format!("{SCHEMA}<xs:element name='{name}' type='xs:int'/></xs:schema>");
    let outer = format!("{SCHEMA}<xs:include schemaLocation='a.xsd'/></xs:schema>");
    let package = |name: &str| {
        format!(
            "<xsl:package name='urn:p' version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:f='urn:f'>\
             <xsl:function name='f:{name}' visibility='public'><xsl:sequence select='1'/></xsl:function></xsl:package>"
        )
    };
    let sheet_with = |head: &str, value: &str| sheet(&format!("{head}<xsl:variable name='v' select=\"{value}\"/>"));
    let typed = "() instance of schema-element(e)";
    change(&mut state, "a.xsd", &schema("e"));
    change(&mut state, "outer.xsd", &outer);
    change(&mut state, "a.xq", &format!("import schema default element namespace '' at 'a.xsd'; {typed}"));
    change(&mut state, "b.xq", &format!("import schema '' at 'outer.xsd'; {typed}"));
    change(&mut state, "a.xsl", &sheet_with("<xsl:import-schema schema-location='outer.xsd'/>", typed));
    change(&mut state, "p.xsl", &package("g"));
    change(&mut state, "b.xsl", &sheet_with("<xsl:use-package name='urn:p'/>", "f:g()"));
    assert_eq!(shown(&mut state), [""; 0]);
    change(&mut state, "a.xsd", &schema("other"));
    assert_eq!(shown(&mut state).len(), 3);
    change(&mut state, "p.xsl", &package("other"));
    assert_eq!(shown(&mut state).len(), 4);
    change(&mut state, "a.xsd", &schema("e"));
    change(&mut state, "p.xsl", &package("g"));
    assert_eq!(shown(&mut state), [""; 0]);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn documents_that_are_closed() {
    let (directory, uri) = folder("closed");
    let main = sheet("<xsl:include href='part.xsl'/><xsl:variable name='v' select='1'/>");
    let part = sheet("<xsl:variable name='w' select='$v'/>");
    let schema = format!("{SCHEMA}</xs:schema>");
    let mut state = State::default();
    for (name, text) in [("main.xsl", &main), ("part.xsl", &part), ("a.xsd", &schema)] {
        std::fs::write(directory.join(name), text).unwrap();
        state.project.open(&uri(name), text.clone());
        state.touch(normalized(&uri(name)));
    }
    state.check();
    assert_eq!(shown(&mut state), [""; 0]);
    // Both at once.
    for name in ["main.xsl", "a.xsd"] {
        let closed = state.project.close(&uri(name));
        state.touch(closed);
    }
    state.check();
    assert_eq!(shown(&mut state), [""; 0]);
    // A file has another name before the editor says so.
    if cfg!(windows) {
        let wrong = sheet("<xsl:variable name='w' select='$zz'/>");
        std::fs::write(directory.join("file.xsl"), &wrong).unwrap();
        state.project.open(&uri("file.xsl"), wrong.clone());
        std::fs::rename(directory.join("file.xsl"), directory.join("File.xsl")).unwrap();
        state.project.close(&uri("file.xsl"));
        state.project.open(&uri("File.xsl"), wrong);
        state.project.close(&uri("File.xsl"));
        let open: Vec<_> = state.project.open_documents().iter().map(|source| source.uri.clone()).collect();
        assert_eq!(open, [normalized(&uri("part.xsl"))]);
    }
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn files_that_are_too_large() {
    let (directory, uri) = folder("large");
    let space = " ".repeat(5 << 20);
    std::fs::write(directory.join("big.xsl"), sheet(&format!("<xsl:variable name='v' select='$zz'/>{space}"))).unwrap();
    std::fs::write(directory.join("big.xsd"), format!("{SCHEMA}{space}</xs:schema>")).unwrap();
    let main = sheet("<xsl:include href='big.xsl'/>");
    let found = problems(&[(&uri("a.xsl"), &main)]);
    assert!(
        found.len() == 1 && found[0].contains("big.xsl: ") && found[0].contains("$zz is not declared"),
        "{found:?}"
    );
    let document = "<a xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='big.xsd'/>";
    let found = problems(&[(&uri("a.xml"), document)]);
    assert!(found.iter().any(|problem| problem.contains("big.xsd is too large")), "{found:?}");
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn names_in_places_that_are_not_complete() {
    for text in ["<xsl:function name=''/>", "<xsl:function name=' '/>", "<xsl:function name="] {
        let mut state = State::default();
        state.project.open("a.xsl", sheet(text));
        let symbols = names::symbols(&state.project.source("a.xsl").unwrap());
        assert_eq!(
            symbols.list().iter().map(|s| s.get("name").text().unwrap()).collect::<Vec<_>>(),
            ["function"],
            "{text}"
        );
    }
    // A name that starts like another.
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:t='t' xmlns:u='u' targetNamespace='t'>
<xs:import namespace='u'/><xs:element name='a' type='u:T'/>
<xs:simpleType name='abc'><xs:restriction base='xs:int'/></xs:simpleType>
<xs:simpleType name='l'><xs:union memberTypes='t:abc t:ab'/></xs:simpleType></xs:schema>";
    let other = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='u'>
<xs:simpleType name='T'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>";
    let found = problems(&[("a.xsd", schema), ("b.xsd", other)]);
    assert!(found.len() == 1 && found[0].starts_with("a.xsd:4: error NMLT0006 [t:ab]"), "{found:?}");
}

#[test]
fn variables_of_other_functions() {
    let first = "declare function local:f() { let $x := ';' return $x };\n";
    let find = |text: &str| definition(&[("a.xq", &format!("{first}{text}"))]);
    assert_eq!(find("declare function local:g($x) { $|x }; 1"), ["a.xq:2:x"]);
    assert_eq!(find("declare variable $x := 1; \n$|x"), ["a.xq:2:x"]);
    assert_eq!(find("declare function local:g($x) { 1 };\n $|x"), [""; 0]);
    assert_eq!(find("declare function local:g($x) { 1 };\nlet $x := 1 return $|x"), ["a.xq:3:x"]);
}
