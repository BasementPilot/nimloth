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
        for problem in message.get("diagnostics").list() {
            let source = state.project.source(&normalized(&uri)).unwrap();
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
fn problems_are_taken_back_under_the_name_they_were_shown() {
    let mut state = State::default();
    // The editor writes the name in another way than the server does.
    let name = "file:///X%3A/a%2Exsl";
    let params = |text: &str| {
        let document = Json::map([("uri", name.into()), ("text", text.into())]);
        Json::map([("textDocument", document)])
    };
    let names = |messages: Vec<Json>| -> Vec<(String, usize)> {
        let of = |m: &Json| (m.get("uri").text().unwrap().to_owned(), m.get("diagnostics").list().len());
        messages.iter().map(of).collect()
    };
    state.notice("textDocument/didOpen", &params(&sheet("<xsl:foo/>")));
    state.check();
    assert_eq!(names(state.diagnostics()), [(name.to_owned(), 1)]);
    state.notice("textDocument/didClose", &params(""));
    state.check();
    let last = names(state.diagnostics());
    assert!(last.contains(&(name.to_owned(), 0)), "{last:?}");
    assert!(last.iter().all(|(_, count)| *count == 0), "{last:?}");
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
    // Parameters are public without saying so.
    let package = package
        .replace("<xsl:variable name='v' visibility='public'", "<xsl:param name='s' static='yes'/><xsl:param name='v'");
    let text = text.replace("$w", "$w, $s");
    let definitions = |mark: &str| {
        definition(&[("file:///x/p.xsl", &package), ("file:///x/a.xsl", &text.replace(mark, &format!("|{mark}")))])
    };
    assert_eq!(definitions("v,"), ["file:///x/p.xsl:1:v"]);
    assert_eq!(definitions("s'/>"), [""; 0]);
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
    let ended = "\n<xsl:param name='x' select='(let $v := 1 return $v), $v|'/>";
    assert_eq!(find(ended), ["file:///x/b.xsl:3:v"]);
    let own_value = "\n<xsl:param name='x' select='let $v := $v| return $v'/>";
    assert_eq!(find(own_value), ["file:///x/b.xsl:3:v"]);
    let parameter = "\n<xsl:param name='x' select='function($v) { $v| }'/>";
    assert_eq!(find(parameter), ["file:///x/a.xsl:3:v"]);
    // Text is not an expression.
    for text in [
        "<xsl:param name='x' select='\"$v|\"'/>",
        "<xsl:param name='x' select='(: $v| :) 1'/>",
        "<xsl:template match='a'><b c='$v|'/></xsl:template>",
        "<xsl:template match='a'>$v|</xsl:template>",
        "<xsl:template match='a'><b/>{1} $v|<b/></xsl:template>",
        "<xsl:param name='x' as='$v|'/>",
    ] {
        assert_eq!(find(text), [""; 0], "{text}");
    }
    assert_eq!(find("<xsl:template match='a'><b/>a {1, $v|}<b/></xsl:template>"), ["file:///x/b.xsl:3:v"]);
    // CDATA sections have text, in which `<` can stand for itself.
    for text in ["<![CDATA[{$v|}]]>", "<b/><![CDATA[<b/>{1 < $v|}]]>", "<![CDATA[<b/>]]>{$v|}", "<b mode='{$v|}'/>"] {
        let text = format!("<xsl:template match='a'>{text}</xsl:template>");
        assert_eq!(find(&text), ["file:///x/b.xsl:3:v"], "{text}");
    }
    assert_eq!(find("<xsl:template match='a'><![CDATA[$v|]]></xsl:template>"), [""; 0]);
}

#[test]
fn attributes_of_xslt_in_elements_of_the_result() {
    let find = |text: &str| {
        let text = format!(
            "<xsl:attribute-set name='s'/>\n<xsl:mode name='s'/>\n<xsl:variable name='v' static='yes'/>\n\
             <xsl:template match='a'>{text}</xsl:template>"
        );
        definition(&[("file:///x/a.xsl", &sheet(&text))])
    };
    assert_eq!(find("<b xsl:use-attribute-sets='s|'/>"), ["file:///x/a.xsl:2:s"]);
    assert_eq!(find("<b xsl:default-mode='s|'/>"), ["file:///x/a.xsl:3:s"]);
    assert_eq!(find("<b xsl:use-when='$v|'/>"), ["file:///x/a.xsl:4:v"]);
    // Without the namespace they are attributes of the result.
    assert_eq!(find("<b use-attribute-sets='s|'/>"), [""; 0]);
    assert_eq!(find("<b xsl:version='{$v|}'/>"), [""; 0]);
    // Shadow attributes, and those that all elements of XSLT can have.
    for text in [
        "<b xsl:_use-when='{$v|}'/>",
        "<xsl:if test='1' use-when='$v|'/>",
        "<xsl:value-of _select='{$v|}'/>",
        "<xsl:value-of _use-when='{$v|}' select='1'/>",
        "<xsl:element _name='{$v|}'/>",
        "<xsl:text _expand-text='{$v|}'/>",
    ] {
        assert_eq!(find(text), ["file:///x/a.xsl:4:v"], "{text}");
    }
    assert_eq!(find("<xsl:value-of _select='$v|'/>"), ["file:///x/a.xsl:4:v"]);
    assert_eq!(find("<xsl:value-of nix='{$v|}'/>"), [""; 0]);
}

#[test]
fn definitions_of_parameters_of_templates() {
    let part = sheet(
        "<xsl:template name='t'><xsl:param name='p'/>\n<xsl:param name='q'/></xsl:template>
<xsl:template name='u'><xsl:param name='p'/></xsl:template>
<xsl:template match='a'><xsl:param name='p'/><xsl:variable name='q'/></xsl:template>
<xsl:param name='p'/>",
    );
    let find = |text: &str| {
        let main = sheet(&format!("<xsl:include href='b.xsl'/><xsl:template match='b'>{text}</xsl:template>"));
        definition(&[("file:///x/b.xsl", &part), ("file:///x/a.xsl", &main)])
    };
    let call = |name: &str, param: &str| {
        find(&format!("<xsl:call-template name='{name}'><xsl:with-param name='{param}'/></xsl:call-template>"))
    };
    assert_eq!(call("t", "|p"), ["file:///x/b.xsl:2:p"]);
    assert_eq!(call("t", "|q"), ["file:///x/b.xsl:3:q"]);
    assert_eq!(call("u", "p|"), ["file:///x/b.xsl:4:p"]);
    assert_eq!(call("u", "|q"), [""; 0]);
    assert_eq!(call("", "|p"), [""; 0]);
    let apply =
        |param: &str| find(&format!("<xsl:apply-templates><xsl:with-param name='{param}'/></xsl:apply-templates>"));
    assert_eq!(apply("|p"), ["file:///x/b.xsl:5:p"]);
    assert_eq!(apply("|q"), [""; 0]);
    let iterate = |param: &str| {
        find(&format!(
            "<xsl:iterate select='1'>\n<xsl:param name='p'/><xsl:iterate select='2'>\n<xsl:param name='q'/><xsl:variable name='v'/>\
             <xsl:if test='1'><xsl:next-iteration><xsl:with-param name='{param}'/></xsl:next-iteration></xsl:if></xsl:iterate></xsl:iterate>"
        ))
    };
    assert_eq!(iterate("|q"), ["file:///x/a.xsl:4:q"]);
    assert_eq!(iterate("|p"), [""; 0]);
    assert_eq!(iterate("|v"), [""; 0]);
    assert_eq!(find("<xsl:evaluate xpath='1'><xsl:with-param name='|p'/></xsl:evaluate>"), [""; 0]);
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
    assert_eq!(propose("<xsl:output method='|'/>").0, ["xml", "html", "xhtml", "text", "json", "adaptive"]);
    assert_eq!(propose("<xsl:output standalone='|'/>").0, ["yes", "no", "omit"]);
    assert_eq!(propose("<xsl:output encoding='|'/>").0, [""; 0]);
    assert!(has("<xsl:function name='f:g' streamability='|'/>", "shallow-descent"));
    assert!(has("<xsl:mode typed='|'/>", "unspecified"));
    let variables = "<xsl:variable name='abc'/><xsl:function name='f:g'><xsl:param name='x' as='xs:int'/><b a='{|}'/></xsl:function>";
    for label in ["$abc", "$x", "f:g", "count", "current", "key"] {
        assert!(has(variables, label), "{label}");
    }
    let (labels, _) = propose(&variables.replace('|', "$|"));
    assert_eq!(labels, ["$abc", "$x"]);
    assert_eq!(propose("<xsl:template name='t'/><xsl:template match='a'><xsl:call-template name='|'/>").0, ["t"]);
    assert!(has("<xsl:variable name='a' as='|'/>", "xs:integer"));
    assert!(propose("<!-- <| -->").0.is_empty());
    // Not in strings, comments and text, but in CDATA sections.
    for text in ["{'$|'}", "{1 (: $| :)}", "$|", "{1}$|", "{{$|", "<!-- {$| -->"] {
        assert_eq!(
            propose(&format!("<xsl:variable name='v'/><xsl:template match='a'>{text}</xsl:template>")).0,
            [""; 0]
        );
    }
    for text in ["{1 > 2, $|}", "<b/><![CDATA[{$|}]]>", "{'a', $|", "{'$|"] {
        let found = propose(&format!("<xsl:variable name='v'/><xsl:template match='a'>{text}</xsl:template>")).0;
        assert_eq!(found, ["$v"], "{text}");
    }
    assert!(has(
        "<xsl:attribute-set name='s'/><xsl:template match='a'><b xsl:use-attribute-sets='|'/></xsl:template>",
        "s"
    ));
}

#[test]
fn proposals_in_queries() {
    let propose = |text: &str| proposals("a.xq", text).0;
    for text in [
        "let $v := 1 return '$|'",
        "let $v := 1 return (: $| :) 1",
        "let $v := 1 return <a b='$|'>{1}</a>",
        "let $v := 1 return <a>{1}$|</a>",
        "let $v := 1 return ``[$|]``",
        "let $v := 1 return <a>{1}$|",
    ] {
        assert_eq!(propose(text), [""; 0], "{text}");
    }
    for text in ["let $v := 1 return <a b='{$|}'/>", "let $v := 1 return <a>isn't {$|}</a>", "let $v := <a/> return $|"]
    {
        assert_eq!(propose(text), ["$v"], "{text}");
    }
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
    let facet = |text: &str| {
        proposals("a.xsd", &schema(&format!("<xs:simpleType name='s'><xs:restriction base='xs:time'>{text}"))).0
    };
    assert_eq!(facet("<xs:whiteSpace value='|'/>"), ["preserve", "replace", "collapse"]);
    assert_eq!(facet("<xs:explicitTimezone value='|'/>"), ["optional", "required", "prohibited"]);
    assert_eq!(facet("<xs:length value='|'/>"), [""; 0]);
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
    assert_eq!(find("declare variable $x := 1; \n(let $x := 2 return $x, $|x)"), ["a.xq:2:x"]);
    assert_eq!(find("declare variable $x := 1; \nlet $x := 2 return <a>$x {$|x}</a>"), ["a.xq:3:x"]);
    assert_eq!(find("declare variable $x := 1; \nlet $x := 2 return <a>$|x {$x}</a>"), [""; 0]);
    assert_eq!(find("declare variable $x := 1; \n'$|x'"), [""; 0]);
    let (labels, _) = proposals("a.xq", "(let $a := 1 return $a), for $b in 1, $c in |");
    assert!(labels.contains(&"$b".to_owned()) && !labels.iter().any(|l| l == "$a" || l == "$c"), "{labels:?}");
}

/// What nobody has saved counts, and what a document was before it was changed.
#[test]
fn what_a_document_no_longer_is() {
    let (directory, uri) = folder("no-longer");
    let mut state = State::default();
    let mut change = |name: &str, text: Option<&str>| {
        match text {
            Some(text) => state.project.open(&uri(name), text.to_owned()),
            None => _ = state.project.close(&uri(name)),
        }
        state.touch(normalized(&uri(name)));
        state.check();
        shown(&mut state)
    };
    let schema = format!("{SCHEMA}<xs:element name='a' type='xs:int'/></xs:schema>");
    let instance =
        "<a xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='t.xsd'>x</a>";
    assert_eq!(change("t.xsd", Some(&schema)), [""; 0]);
    let found = change("d.xml", Some(instance));
    assert!(found.len() == 1 && found[0].contains("cvc-datatype-valid"), "{found:?}");
    let found = change("t.xsd", Some(&schema.replace("XMLSchema'", "XMLSchem'")));
    assert!(found.len() == 1 && found[0].contains("the schema has errors"), "{found:?}");
    assert!(change("t.xsd", Some(&schema))[0].contains("cvc-datatype-valid"));
    let found = change("t.xsd", None);
    assert!(found.len() == 1 && found[0].contains("there is no file"), "{found:?}");
    assert_eq!(change("d.xml", None), [""; 0]);
    // A module that is in no file.
    assert_eq!(change("m.xsl", Some(&sheet(""))), [""; 0]);
    assert_eq!(change("main.xsl", Some(&sheet("<xsl:include href='m.xsl'/>"))), [""; 0]);
    let found = change("m.xsl", None);
    assert!(found.len() == 1 && found[0].contains("XTSE0165"), "{found:?}");
    assert_eq!(change("main.xsl", None), [""; 0]);
    // A package that is none any more.
    let package = sheet("").replace("xsl:stylesheet", "xsl:package").replace(" version", " name='urn:p' version");
    assert_eq!(change("p.xsl", Some(&package)), [""; 0]);
    assert_eq!(change("u.xsl", Some(&sheet("<xsl:use-package name='urn:p'/>"))), [""; 0]);
    let found = change("p.xsl", Some(&sheet("")));
    assert!(found.len() == 1 && found[0].contains("XTSE3000"), "{found:?}");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// DTDs and entities are no documents, but others need them.
#[test]
fn document_types_and_entities() {
    let (directory, uri) = folder("entities");
    let mut state = State::default();
    let mut change = |name: &str, text: Option<&str>| {
        match text {
            Some(text) => state.project.open(&uri(name), text.to_owned()),
            None => _ = state.project.close(&uri(name)),
        }
        state.touch(normalized(&uri(name)));
        state.check();
        shown(&mut state)
    };
    let (right, wrong) = ("<!ELEMENT r ANY><!ENTITY e 'x'>", "<!ELEMENT r ANY><!ENTITY e 'x'><!ELEMENT");
    std::fs::write(directory.join("d.dtd"), wrong).unwrap();
    for name in ["a.dtd", "a.ent", "a.mod", "A.DTD"] {
        assert_eq!(change(name, Some(right)), [""; 0], "{name}");
    }
    assert_eq!(change("e.xml", Some("<!DOCTYPE r SYSTEM 'd.dtd'><r>&e;</r>")).len(), 1);
    // The declared encoding is that of the file.
    for encoding in ["utf-16", "iso-8859-1", "UTF-8"] {
        let text = format!("<?xml version='1.0' encoding='{encoding}'?>{right}");
        assert_eq!(change("d.dtd", Some(&text)), [""; 0], "{encoding}");
        assert_eq!(change("d.dtd", Some(wrong)).len(), 1);
    }
    assert_eq!(change("d.dtd", Some(right)), [""; 0]);
    assert_eq!(change("d.dtd", None).len(), 1);
    std::fs::write(directory.join("d.dtd"), right).unwrap();
    state.touch_all();
    state.check();
    assert_eq!(shown(&mut state), [""; 0]);
    // Those in other folders are not read, whether they are open or not.
    let elsewhere = "<!DOCTYPE r SYSTEM '../d.dtd'><r/>";
    state.project.open(&uri("sub/e.xml"), elsewhere.to_owned());
    state.touch(normalized(&uri("sub/e.xml")));
    state.check();
    let before = shown(&mut state);
    state.project.open(&uri("d.dtd"), wrong.to_owned());
    state.touch(normalized(&uri("d.dtd")));
    state.check();
    assert_eq!(shown(&mut state).iter().filter(|line| line.contains("sub/e.xml")).count(), before.len());
    std::fs::remove_dir_all(&directory).unwrap();
}

/// The encoding that a module declares is that of its file.
#[test]
fn encodings_of_open_modules() {
    for encoding in ["utf-16", "iso-8859-1", "utf-8"] {
        let module = format!(
            "xquery version '3.1' encoding '{encoding}'; module namespace m='m'; declare function m:f() {{ '\u{E4}', $zz }};"
        );
        let found = problems(&[("file:///x/m.xqm", &module)]);
        assert!(found.len() == 1 && found[0].contains("[$zz]"), "{found:?}");
    }
}

/// Each name that is not defined is told once.
#[test]
fn undefined_types_of_schemas() {
    let ns = "xmlns:p='urn:p' targetNamespace='urn:p'";
    for (name, ns) in [("xs:strin", ns), ("p:t", ns), ("t", ""), ("xs:strin", "")] {
        let schema = SCHEMA.replacen(" xmlns:xs", &format!(" {ns} xmlns:xs"), 1);
        let text =
            format!("{schema}<xs:simpleType name='pt'><xs:restriction base='{name}'/></xs:simpleType></xs:schema>");
        let found = problems(&[("a.xsd", &text)]);
        assert!(found.len() == 1 && found[0].contains(&format!("[{name}]")), "{found:?}");
    }
}

#[test]
fn many_expressions_in_a_string_constructor() {
    let text = format!("let $v := 1 return ``[{}{{$v|}}`]``", "`{1}` it's ".repeat(40_000) + "`");
    let start = std::time::Instant::now();
    assert_eq!(definition(&[("file:///x/a.xq", &text)]), ["file:///x/a.xq:1:v"]);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// Attributes follow the same rules as the content of elements.
#[test]
fn proposals_in_attributes() {
    let find = |text: &str| {
        let text = format!("<xsl:variable name='v' static='yes'/><xsl:template match='a'>{text}</xsl:template>");
        proposals("file:///x/a.xsl", &sheet(&text)).0
    };
    let has_variable = |text: &str| find(text).iter().any(|name| name == "$v");
    for text in [
        "<b a=\"{map{'a':1}?a || $|}\"/>",
        "<b a=\"{'}' || $|}\"/>",
        "<b xsl:use-when='$|'/>",
        "<b xsl:_use-when='{$|}'/>",
        "<xsl:if test='1' use-when='$|'/>",
        "<xsl:value-of _select='{$|}'/>",
        "<xsl:value-of _select='$|'/>",
        "<xsl:element name=\"{'}', $|}\"/>",
        "<b/>{1 <!-- } --> + $|}",
        "<b/><!-- } -->{$|}",
    ] {
        assert!(has_variable(text), "{text}");
    }
    for text in [
        "<b a='$|'/>",
        "<b a=\"{'$|'}\"/>",
        "<b a='{{$|}}'/>",
        "<xsl:element name='$|'/>",
        "<xsl:element _name='$|'/>",
        "a<!-- { -->$|",
        "a<?p { ?>$|",
        "<b xsl:version='{$|}'/>",
    ] {
        assert!(!has_variable(text), "{text}");
    }
    assert_eq!(find("<xsl:text expand-text='|'/>"), ["yes", "no"]);
    assert_eq!(
        definition(&[(
            "file:///x/a.xsl",
            &sheet("<xsl:variable name='v'/><xsl:template match='a'>a<!-- { -->$v|</xsl:template>")
        )]),
        [""; 0]
    );
}

/// A declaration in a string is none.
#[test]
fn declarations_in_strings_of_queries() {
    for text in [
        "declare function local:f($a) { let $b := \"declare variable $a := 1\" return $a| }; 1",
        "declare function local:f($a) { \"please declare \n\", $a| }; 1",
    ] {
        assert_eq!(definition(&[("file:///x/a.xq", text)]), ["file:///x/a.xq:1:a"], "{text}");
    }
}

/// Without an open folder, only the files beside a document are looked for, but with everything that they are made of.
#[test]
fn parts_in_other_folders() {
    let (directory, uri) = folder("parts");
    std::fs::create_dir_all(directory.join("sub")).unwrap();
    let variable = "<xsl:variable name='v' select='1'/>";
    std::fs::write(directory.join("main.xsl"), sheet(&format!("<xsl:include href='sub/middle.xsl'/>{variable}")))
        .unwrap();
    std::fs::write(directory.join("sub/middle.xsl"), sheet("<xsl:include href='../part.xsl'/>")).unwrap();
    let part = sheet("<xsl:variable name='w' select='$v'/>");
    assert_eq!(problems(&[(&uri("part.xsl"), &part)]), [""; 0]);
    // The same if another open document begins to use the one in the middle.
    std::fs::write(directory.join("main.xsl"), sheet("")).unwrap();
    let main = sheet(&format!("<xsl:include href='sub/middle.xsl'/>{variable}"));
    assert_eq!(problems(&[(&uri("part.xsl"), &part), (&uri("other.xsl"), &main)]), [""; 0]);
    assert_eq!(problems(&[(&uri("part.xsl"), &part)]).len(), 1);
    std::fs::remove_dir_all(&directory).unwrap();
}

/// A document that is not well-formed is not what its file has.
#[test]
fn open_documents_that_are_not_complete() {
    let (directory, uri) = folder("incomplete");
    let schema = format!("{SCHEMA}<xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>");
    std::fs::write(directory.join("t.xsd"), &schema).unwrap();
    let main = sheet("<xsl:import-schema schema-location='t.xsd'/><xsl:variable name='v' as='t' select='Q{}t(1)'/>");
    let query = "import schema '' at 't.xsd'; () instance of element(*, t)";
    assert_eq!(problems(&[(&uri("a.xsl"), &main), (&uri("a.xq"), query)]), [""; 0]);
    let found =
        problems(&[(&uri("a.xsl"), &main), (&uri("a.xq"), query), (&uri("t.xsd"), schema.trim_end_matches('>'))]);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found.iter().any(|line| line.contains("/a.xsl:") && line.contains("XTSE0220")), "{found:?}");
    assert!(found.iter().any(|line| line.contains("/a.xq:") && line.contains("XQST0012")), "{found:?}");
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn variables_behind_default_return() {
    for value in
        ["switch (1) case 1 return 2 default return 3", "typeswitch (1) case xs:int return 2 default $d return $d"]
    {
        for rest in ["return $k|", "let $m := $k| return $m", "where $k| = 1 return 1", "return <a>{$k|}</a>"] {
            let query = format!("let $k := {value} {rest}");
            assert_eq!(definition(&[("a.xq", &query)]), ["a.xq:1:k"], "{query}");
        }
        let select = format!("<xsl:variable name='v' select='let $k := {value} return $k|'/>");
        assert_eq!(definition(&[("a.xsl", &sheet(&select))]), ["a.xsl:2:k"], "{select}");
    }
    // Also names of elements.
    assert_eq!(definition(&[("a.xq", "let $k := default return $k|")]), ["a.xq:1:k"]);
}

#[test]
fn definitions_in_references() {
    let find = |text: &str| definition(&[("a.xsl", &sheet(&format!("<xsl:param name='p' static='yes'/>\n{text}")))]);
    let within = |text: &str| find(&format!("<xsl:template match='a'>{text}</xsl:template>"));
    for text in
        ["<b href='{$p|}'/>", "<xsl:result-document href='{$p|}/x.html'/>", "<xsl:source-document href='a/{$p|}'/>"]
    {
        assert_eq!(within(text), ["a.xsl:2:p"], "{text}");
    }
    // Shadow attributes have the text of an expression.
    for text in ["<xsl:value-of _select='$p|'/>", "<xsl:value-of _select='1 + {$p|}'/>", "<b xsl:_use-when='$p|'/>"] {
        assert_eq!(within(text), ["a.xsl:2:p"], "{text}");
    }
    for text in ["<xsl:call-template _name='$p|'/>", "<b _use-when='$p|'/>"] {
        assert_eq!(within(text), [""; 0], "{text}");
    }
    // An operator is no part of a name.
    for text in ["<b c='{-f:|g(1)}'/>", "<b c='{1 -f|:g(1)}'/>", "<b c='{(-|f:g(1))}'/>"] {
        let text = format!("{text}<xsl:value-of select='1'/>");
        let text = format!("<xsl:template match='a'>{text}</xsl:template>\n<xsl:function name='f:g'/>");
        assert_eq!(find(&text), ["a.xsl:4:f:g"], "{text}");
    }
    let accumulator = "<xsl:accumulator name='c' initial-value='0'/>\n";
    for text in ["<xsl:mode use-accumulators='c|'/>", "<xsl:variable name='v' select='accumulator-after(\"|c\")'/>"] {
        assert_eq!(find(&format!("{accumulator}{text}")), ["a.xsl:3:c"], "{text}");
    }
    assert_eq!(find(&format!("{accumulator}<xsl:variable name='v' select='f:accumulator-after(\"|c\")'/>")), [""; 0]);
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' defaultAttributes='|d'>\n<xs:attributeGroup name='d'/></xs:schema>";
    assert_eq!(definition(&[("a.xsd", schema)]), ["a.xsd:2:d"]);
    // The variables of xsl:try are not known in xsl:catch.
    let attempt = "<xsl:try>\n<xsl:variable name='p'/>{$p}<xsl:catch>{$p|}</xsl:catch></xsl:try>";
    assert_eq!(within(attempt), ["a.xsl:2:p"]);
    assert_eq!(within(&attempt.replace('|', "").replacen("$p", "$p|", 1)), ["a.xsl:4:p"]);
}

/// All characters that XML has in names.
#[test]
fn names_in_all_scripts() {
    for name in
        ["gro\u{308}\u{df}e", "a\u{b7}b", "tot\u{1F600}", "\u{e23}\u{e32}\u{e04}\u{e35}\u{e48}", "\u{91d1}\u{989d}"]
    {
        assert_eq!(definition(&[("a.xq", &format!("let ${name} := 1 return ${name}|"))]), [format!("a.xq:1:{name}")]);
    }
}

#[test]
fn elements_without_an_end() {
    let text =
        sheet("<xsl:variable name='g'/><xsl:template match='a'><xsl:param name='p'/><xsl:variable name='v'/><b c='{$|");
    let text = text.split_inclusive('|').next().unwrap();
    assert_eq!(proposals("a.xsl", text).0, ["$g", "$p", "$v"]);
}

/// Stylesheets see what packages make public.
#[test]
fn components_of_packages() {
    let package = |content: &str| {
        let sheet = sheet(content).replace("xsl:stylesheet", "xsl:package");
        sheet.replacen("version='3.0'", "version='3.0' name='urn:p' package-version='1'", 1)
    };
    let own = package(
        "<xsl:function name='f:g' visibility='public'/>\n<xsl:function name='f:h'/>\n<xsl:variable name='v' visibility='final'/>",
    );
    let uses = |name: &str, text: &str| sheet(&format!("<xsl:use-package name='{name}'/>{text}"));
    let find = |package: &str, name: &str, text: &str| {
        let select = format!("<xsl:variable name='x' select='{text}'/>");
        definition(&[("file:///x/p.xsl", package), ("file:///x/a.xsl", &uses(name, &select))])
    };
    assert_eq!(find(&own, "urn:p", "f:|g()"), ["file:///x/p.xsl:2:f:g"]);
    assert_eq!(find(&own, "urn:p", "$|v"), ["file:///x/p.xsl:4:v"]);
    assert_eq!(find(&own, "urn:p", "f:|h()"), [""; 0]);
    assert_eq!(find(&own, "urn:other", "f:|g()"), [""; 0]);
    let exposed =
        package("<xsl:expose component='function' names='*' visibility='public'/>\n<xsl:function name='f:h'/>");
    assert_eq!(find(&exposed, "urn:p", "f:|h()"), ["file:///x/p.xsl:3:f:h"]);
}

/// Some editors send the byte order mark of a file.
#[test]
fn queries_with_a_byte_order_mark() {
    let mark = '\u{FEFF}';
    assert_eq!(problems(&[("file:///a.xq", &format!("{mark}let $a := 1 return $a"))]), [""; 0]);
    let module = format!("{mark}module namespace m = 'm'; declare function m:a() {{ 1 }};");
    assert_eq!(problems(&[("file:///m.xqm", &module)]), [""; 0]);
    let shown = problems(&[("file:///a.xq", &format!("{mark}1 + $b"))]);
    assert!(shown.len() == 1 && shown[0].contains("XPST0008"), "{shown:?}");
}
