//! Streaming: stylesheets that follow the rules of XSLT 3.0 §19 must have the
//! same result for a document that is processed while it is read as for one in
//! memory, and the same bytes when they are written in parts.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, ErrorCategory, EvaluationLimits, ParseOptions, QName, Resources};

use crate::{CURRENT, Rng, start_watch};

const URI: &str = "urn:d";
const XSLT: &str = "http://www.w3.org/1999/XSL/Transform";

const STEPS: &[&str] = &[
    "*",
    "a",
    "b",
    "node()",
    "text()",
    ".//b",
    ".//*",
    "a/b",
    "*/*",
    "descendant::a",
    "descendant-or-self::*",
    "a|b",
    "(a|b)/*",
    "* except b",
    "* intersect a",
    ".//text()",
    "comment()",
    "processing-instruction()",
    ".",
    "outermost(.//b)",
    "*/descendant::b",
    "a/..",
    "(b, a)",
    ".//b/node()",
    "self::a",
    "self::node()/*",
    "@n/..",
];
const PREDICATES: &[&str] = &[
    "",
    "",
    "",
    "[@n]",
    "[2]",
    "[position() lt 3]",
    "[@n = '1']",
    "[self::a]",
    "[not(@n)][2]",
    "[name() = 'b']",
    "[@n or @m]",
    "[last()]",
    "[.. is ..]",
    "[ancestor::a]",
    "[position() = 2 or @n]",
];
const ENDS: &[&str] = &[
    "/@n",
    "/@*",
    "/name()",
    "/string()",
    "/data()",
    "/copy-of()",
    "/snapshot()",
    "/copy-of()/b",
    "!string()",
    "!name(..)",
    "!@n",
    "/copy-of()/*[last()]",
    "!copy-of()//a",
    "/snapshot()/../name()",
    "!count(ancestor::*)",
    "/(@n, @m)",
    "/position()",
    "!(position() || name())",
    "/namespace::*!string()",
    "/generate-id()!1",
    "/copy-of()//a/b",
    "!copy-of()//a//b",
    "/copy-of()//*/(b | text())!string()",
    "/snapshot()//*[1]/node()",
    "!snapshot()//b/*[last()]/@n",
];
const CALLS: &[&str] = &[
    "count(@)",
    "sum(@/@n)",
    "string-join(@ ! string(), '-')",
    "data(@)",
    "exists(@)",
    "empty(@)",
    "boolean(@)",
    "head(@)",
    "tail(@)/@n",
    "subsequence(@, 2, 2)/@n",
    "remove(@, 2)/name()",
    "insert-before(@, 1, 'x') ! string()",
    "max(@/string-length())",
    "avg(@/@n/number())",
    "distinct-values(@)",
    "for $x in @ return name($x)",
    "if (@n) then @ else name()",
    "some $x in @ satisfies $x/@n",
    "every $x in @/@n satisfies $x = '1'",
    "@ = 'x'",
    "@ != ('x', 'y')",
    "(@) => count()",
    "let $v := copy-of(@) return ($v, $v)/name()",
    "reverse(@/@n/string())",
    "copy-of(@)/..!1",
    "@ ! (@n || 'z')",
    "count((@, 1))",
    "string(@[1])",
    "innermost(copy-of(@))/name()",
    "fold-left(@/@n, 0, function($a, $b) { $a || $b })",
    "deep-equal(@, 1)",
    "map { 'a': count(@), 'b': name() }?a",
    "map { 'a': count(@), 'b': @/@n/string(), 'c': string(@[1]) } ! (?b, ?a, ?c)",
    "map { 'a': head(@/name()), 'b': map { 'c': copy-of(@), 'd': count(@) } } ! (?b?c/name(), ?b?d, ?a)",
    "map { 'a': @/generate-id(), 'b': @/generate-id() } ! (?a ! string() = ?b, deep-equal(?a, ?b))",
    "map { 'a': accumulator-after('c'), 'b': @/accumulator-before('t'), 'c': accumulator-after('t') } ! (?a, ?b, ?c)",
    "array { @/@n/string() }?*",
    "index-of(@, 'x')",
    "unordered(@)/name()",
    "accumulator-before('c')",
    "(count(@), accumulator-after('c'))",
    "@/accumulator-before('c')",
    "path(.)",
    "@/accumulator-after('c')",
    "@/(name() || accumulator-after('t'))",
    "serialize(@)",
    "xs:string(@[1])",
    "copy-of(@)//*/b",
    "count(copy-of(@)//a//*)",
    "head(copy-of(@)//b/*)",
    "head(@) | tail(@)",
    "(head(@) | head(*))/@n",
    "tail(@) except head(@)",
    "subsequence(@, 1, 2) intersect tail(@)",
    "(if (@n) then a else b) | (if (@n) then b else c)",
    "accumulator-after('e')",
    "@/accumulator-after('e')",
    "(accumulator-before('e'), count(@), accumulator-after('e'))",
];

fn pick<'a>(rng: &mut Rng, list: &[&'a str]) -> &'a str {
    list.get(rng.below(list.len())).copied().unwrap_or_default()
}

fn path(rng: &mut Rng) -> String {
    let step = pick(rng, STEPS);
    let predicate = pick(rng, PREDICATES);
    match rng.below(5) {
        0 if predicate.is_empty() => step.to_owned(),
        1 => format!("{step}{predicate}/{}{}", pick(rng, STEPS), pick(rng, PREDICATES)),
        _ => format!("{step}{predicate}"),
    }
}

fn expression(rng: &mut Rng) -> String {
    match rng.below(4) {
        0 => path(rng),
        1 => format!("{}{}", path(rng), pick(rng, ENDS)),
        _ => {
            let call = pick(rng, CALLS);
            let path = path(rng);
            // Only `@` before something that is no name stands for a path.
            let mut out = String::new();
            let mut rest = call;
            while let Some(i) = rest.find('@') {
                out.push_str(&rest[..i]);
                rest = &rest[i + 1..];
                match rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '*') {
                    true => out.push('@'),
                    false => out.push_str(&path),
                }
            }
            out + rest
        }
    }
}

fn body(rng: &mut Rng, depth: usize) -> String {
    let count = if rng.below(4) == 0 { 2 } else { 1 };
    (0..count).map(|_| instruction(rng, depth)).collect()
}

fn instruction(rng: &mut Rng, depth: usize) -> String {
    let e = expression(rng);
    let p = path(rng);
    if depth == 0 {
        return match rng.below(4) {
            0 => format!("<v n='{{{}}}'/>", e.replace('\'', "\"")),
            1 => format!("<xsl:copy-of select=\"{e}\"/>"),
            2 => format!("<xsl:value-of select=\"{e}\" separator='|'/>"),
            _ => format!("<xsl:sequence select=\"{e}\"/>"),
        };
    }
    let inner = body(rng, depth - 1);
    match rng.below(28) {
        21 => format!(
            "<xsl:fork><xsl:sequence>{inner}</xsl:sequence><xsl:sequence select='1'/><xsl:sequence>{}</xsl:sequence></xsl:fork>",
            body(rng, depth - 1)
        ),
        22 => format!(
            "<xsl:variable name='m' as='map(*)'><xsl:map><xsl:map-entry key='1'><z>{inner}</z></xsl:map-entry><xsl:map-entry key='2' \
             select=\"{e}\"/><xsl:map-entry key='3' select=\"string-join(copy-of({p})/name())\"/></xsl:map></xsl:variable>\
             <xsl:copy-of select='$m(3), $m(1), $m(2)'/>"
        ),
        23 => format!(
            "<xsl:fork><xsl:for-each-group select=\"{p}\" group-by='name()'><g k='{{current-grouping-key()}}'>\
             <xsl:copy-of select='current-group()'/></g></xsl:for-each-group><xsl:sequence>{inner}</xsl:sequence></xsl:fork>"
        ),
        // Branches that want the same nodes, in different ways.
        24 | 25 => {
            let branches: String = (0..2 + rng.below(4))
                .map(|_| {
                    let content = body(rng, depth - 1);
                    let content = match rng.below(6) {
                        0 | 1 => format!("<xsl:for-each select=\"{p}\">{content}</xsl:for-each>"),
                        2 => format!("<xsl:apply-templates select=\"{p}\" mode='s'/>"),
                        3 => "<xsl:apply-templates mode='s'/>".to_owned(),
                        4 => format!("<xsl:copy-of select=\"{p}\"/>"),
                        _ => content,
                    };
                    format!("<xsl:sequence>{content}</xsl:sequence>")
                })
                .collect();
            format!("<xsl:fork>{branches}</xsl:fork>")
        }
        26 => format!(
            "<xsl:copy-of select=\"map {{ 'a': {p}/@n/string(), 'b': copy-of({p}), 'c': {e}, 'd': count({p}) }}?*\"/>"
        ),
        27 => format!("<xsl:message>m</xsl:message>{inner}"),
        0..=3 => format!("<xsl:for-each select=\"{p}\">{inner}</xsl:for-each>"),
        4 => format!("<e n='{{position()}}'>{inner}</e>"),
        5 | 6 => "<xsl:apply-templates mode='s'/>".to_owned(),
        7 => format!("<xsl:apply-templates select=\"{p}\" mode='s'/>"),
        8 => format!(
            "<xsl:iterate select=\"{p}\"><xsl:param name='i' select='0'/><xsl:on-completion>({{$i}})</xsl:on-completion>{inner}\
             <xsl:choose><xsl:when test='$i = 2'><xsl:break>!</xsl:break></xsl:when><xsl:otherwise><xsl:next-iteration>\
             <xsl:with-param name='i' select='$i + 1'/></xsl:next-iteration></xsl:otherwise></xsl:choose></xsl:iterate>"
        ),
        9 => format!(
            "<xsl:for-each-group select=\"{p}\" group-adjacent='name()'><g k='{{current-grouping-key()}}'>{}</g></xsl:for-each-group>",
            pick(
                rng,
                &[
                    "{count(current-group())}",
                    "<xsl:copy-of select='current-group()'/>",
                    "{current-group()/@n}",
                    "<xsl:apply-templates select='current-group()' mode='s'/>"
                ]
            )
        ),
        10 => format!(
            "<xsl:for-each-group select=\"{p}\" group-{}-with='b'><g>{}</g></xsl:for-each-group>",
            pick(rng, &["starting", "ending"]),
            pick(rng, &["{count(current-group())}", "<xsl:copy-of select='current-group()'/>", "{position()}"])
        ),
        11 => format!("<xsl:fork><xsl:sequence>{inner}</xsl:sequence><xsl:sequence select=\"{e}\"/></xsl:fork>"),
        12 => format!("<xsl:variable name='v'>{inner}</xsl:variable><xsl:copy-of select='$v, $v'/>"),
        13 => format!("<xsl:if test=\"{e}\">yes</xsl:if>"),
        14 => format!(
            "<xsl:choose><xsl:when test='@n'>{inner}</xsl:when><xsl:otherwise><xsl:copy-of select=\"{p}\"/></xsl:otherwise></xsl:choose>"
        ),
        15 => format!("<xsl:where-populated><w>{inner}</w></xsl:where-populated>"),
        16 => format!("<xsl:copy>{inner}</xsl:copy>"),
        17 => format!("<xsl:for-each select=\"copy-of({p})\"><xsl:sort select='@n'/>{inner}</xsl:for-each>"),
        18 => format!("<xsl:try>{inner}<xsl:catch>caught</xsl:catch></xsl:try>"),
        19 => format!("<xsl:element name='x'><xsl:attribute name='y' select=\"{e}\"/>{inner}</xsl:element>"),
        _ => format!("<q><xsl:on-empty>none</xsl:on-empty>{inner}</q>"),
    }
}

/// What the elements of the documents are if they are validated. Most documents
/// are valid.
const SCHEMA: &str = "<xsl:import-schema><xs:schema>
  <xs:element name='a' type='mixed'><xs:unique name='u'><xs:selector xpath='.//c'/><xs:field xpath='@m'/><xs:field xpath='d'/></xs:unique></xs:element>
  <xs:element name='b'><xs:complexType mixed='true'><xs:complexContent><xs:extension base='mixed'>
    <xs:attribute name='x' type='xs:boolean' default='true'/><xs:assert test='count(*) lt 4'/></xs:extension></xs:complexContent></xs:complexType></xs:element>
  <xs:element name='c' type='mixed'/>
  <xs:element name='d' type='xs:int' default='3'/>
  <xs:element name='e'><xs:simpleType><xs:list itemType='xs:NMTOKEN'/></xs:simpleType></xs:element>
  <xs:element name='f'><xs:complexType><xs:sequence><xs:element ref='d' minOccurs='0' maxOccurs='3'/></xs:sequence></xs:complexType></xs:element>
  <xs:complexType name='mixed' mixed='true'><xs:choice minOccurs='0' maxOccurs='unbounded'>
      <xs:element ref='a'/><xs:element ref='b'/><xs:element ref='c'/><xs:element ref='d'/><xs:element ref='e'/><xs:element ref='f'/></xs:choice>
    <xs:attribute name='n'><xs:simpleType><xs:union memberTypes='xs:int xs:NCName'/></xs:simpleType></xs:attribute><xs:attribute name='m' type='xs:decimal'/></xs:complexType>
</xs:schema></xsl:import-schema>";

/// Declarations of the output and what is around the content.
fn output(rng: &mut Rng, main: &str) -> (String, String) {
    let tree = format!("<o>{main}</o>");
    let other = body(rng, 1);
    let text = pick(rng, &["", "a &lt; b", "<i/>", " <xsl:value-of select=\"' '\"/>x<p/>", "\u{E4}"]);
    let json = [
        format!("<xsl:sequence select=\"{}\"/>", structure(rng, 2)),
        format!(
            "<xsl:map><xsl:map-entry key=\"'k'\">{0}</xsl:map-entry><xsl:for-each select=\"{1}\"><xsl:map-entry key='position()' select=\"{2}\"/>\
             </xsl:for-each><xsl:map-entry key='{3}' select='1'/></xsl:map>",
            format_args!("<xsl:sequence select=\"{}\"/>", structure(rng, 1)),
            path(rng),
            structure(rng, 1),
            pick(rng, &["0", "2", "true()"])
        ),
        format!(
            "<xsl:map><xsl:map-entry key='1'><p>{main}</p></xsl:map-entry><xsl:map-entry key='2'>{other}</xsl:map-entry></xsl:map>"
        ),
        main.to_owned(),
    ];
    let indent = pick(rng, &["", " indent='yes'", " indent='no'"]);
    let (parameters, content) = match rng.below(16) {
        0 => (
            "method='html'",
            format!("<html><head><title>t</title></head><body>{main}<pre> {text}<b/></pre></body></html>"),
        ),
        1 => {
            ("method='html' version='4.01' encoding='ASCII'", format!("<div>{main}<br/><script>{text}</script></div>"))
        }
        2 => {
            ("method='xhtml' doctype-system='s'", format!("<div xmlns='http://www.w3.org/1999/xhtml'>{main}<p/></div>"))
        }
        3 => ("doctype-system='s' cdata-section-elements='v t'", tree),
        4 => ("standalone='yes'", main.to_owned()),
        5 => ("item-separator='|'", main.to_owned()),
        6 => ("build-tree='no' item-separator='|'", main.to_owned()),
        7 => ("method='adaptive'", pick(rng, &[main, &json[0], &json[1], &json[2]]).to_owned()),
        8 => ("method='json' build-tree='yes'", main.to_owned()),
        9..=12 => ("method='json'", pick(rng, &[&json[0], &json[1], &json[2], &json[3]]).to_owned()),
        _ => ("", tree),
    };
    (format!("<xsl:output {parameters}{indent}/>"), content)
}

/// An expression with maps and arrays.
fn structure(rng: &mut Rng, depth: usize) -> String {
    if depth == 0 {
        return pick(rng, &["string()", "name()", "@n", "1", "()", "[]", "map { 'a': 1 }", "count(*)", "copy-of(.)"])
            .to_owned();
    }
    let inner = structure(rng, depth - 1);
    match rng.below(7) {
        0 => format!("map {{ 'a': {inner}, 'b': {} }}", structure(rng, depth - 1)),
        1 => format!("array {{ {} ! {inner} }}", path(rng)),
        2 => format!("[{inner}, {}]", structure(rng, depth - 1)),
        3 => format!("array {{ for $x in {}/@n/string() return [$x, 1] }}", path(rng)),
        4 => format!("if (@n) then {inner} else array {{ {} ! (string() || 'x') }}", path(rng)),
        5 => format!("array {{ {inner}, 1 to 3 }}"),
        _ => format!("array {{ {} ! map {{ 'n': {inner} }} }}", path(rng)),
    }
}

fn stylesheet(rng: &mut Rng) -> String {
    let on_no_match = pick(rng, &["shallow-copy", "deep-copy", "text-only-copy", "shallow-skip", "deep-skip"]);
    let depth = 1 + rng.below(3);
    let main = body(rng, depth);
    let (output, main) = output(rng, &main);
    let template = body(rng, 1);
    let (schema, start, end) = if rng.below(3) == 0 {
        let how = pick(rng, &["validation='strict'", "validation='strict'", "validation='lax'", "type='mixed'"]);
        let start = format!(
            "<xsl:template name='xsl:initial-template'><xsl:source-document href='{URI}' {how} streamable='yes' use-accumulators='#all'>"
        );
        (SCHEMA, start, "</xsl:source-document></xsl:template>")
    } else {
        ("", "<xsl:template match='/'>".to_owned(), "</xsl:template>")
    };
    let space = if rng.below(4) == 0 { "<xsl:strip-space elements='*'/>" } else { "" };
    format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:xs='http://www.w3.org/2001/XMLSchema' \
         exclude-result-prefixes='#all' expand-text='yes'>{output}{schema}{space}\
         <xsl:mode streamable='yes' use-accumulators='#all'/><xsl:mode name='s' streamable='yes' use-accumulators='#all' on-no-match='{on_no_match}'/>\
         <xsl:accumulator name='c' streamable='yes' initial-value='0'><xsl:accumulator-rule match='*' select='$value + 1'/></xsl:accumulator>\
         <xsl:accumulator name='t' streamable='yes' initial-value=\"''\"><xsl:accumulator-rule match='text()' select='substring($value || ., 1, 20)'/>\
         <xsl:accumulator-rule match='b' phase='end' select=\"$value || '/'\"/></xsl:accumulator>\
         <xsl:accumulator name='e' streamable='yes' initial-value='0'><xsl:accumulator-rule match='a' select=\"$value + accumulator-before('c')\"/>\
         <xsl:accumulator-rule match='*' phase='end' select=\"$value * 2 + accumulator-after('c') + string-length(accumulator-after('t'))\"/></xsl:accumulator>\
         <xsl:template match='b' mode='s'><t>{template}</t></xsl:template>\
         {start}{main}{end}</xsl:stylesheet>"
    )
}

fn element(rng: &mut Rng, depth: usize, out: &mut String) {
    let name = pick(rng, &["a", "b", "c"]);
    out.push_str(&format!(
        "<{name}{}{}>",
        pick(rng, &["", " n='1'", " n='2'", " n='x'"]),
        pick(rng, &["", "", " m='3'", " xmlns:p='urn:p'"])
    ));
    for _ in 0..rng.below(5) {
        match rng.below(8) {
            0 => out.push('x'),
            1 => out.push_str("<!--c-->"),
            2 => out.push_str("<?p i?>"),
            3 => out.push_str(" \n"),
            4 if rng.below(3) == 0 => out.push_str("<![CDATA[<]]>&amp;"),
            5 => out.push_str(pick(
                rng,
                &[
                    "<d/>",
                    "<d> 12 </d>",
                    "<d>1<!--c-->2</d>",
                    "<e>p q</e>",
                    "<e/>",
                    "<f> <d>7</d>\n</f>",
                    "<f/>",
                    "<d n='1'/>",
                ],
            )),
            _ if depth > 0 => element(rng, depth - 1, out),
            _ => out.push('y'),
        }
    }
    out.push_str(&format!("</{name}>"));
}

/// The bytes that were written, by URI.
type Files = Arc<Mutex<BTreeMap<Option<String>, Vec<u8>>>>;

struct File(Files, Option<String>);

impl Write for File {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut files) = self.0.lock() {
            files.entry(self.1.clone()).or_default().extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The result, how many documents were streamed, and how many messages there were.
type Outcome = Result<(Vec<u8>, usize, usize), nimloth::Error>;

/// With `usize::MAX` as the size, the result is not written but serialized as a whole, and with odd
/// ones it is kept as text.
fn transform(
    stylesheet: &Stylesheet,
    validated: bool,
    resources: Resources,
    size: usize,
    remembered: usize,
) -> Outcome {
    let files = Files::default();
    let shared = Arc::clone(&files);
    let limits = EvaluationLimits::default().max_steps(2_000_000);
    let transformation = Transformation::new(stylesheet);
    let transformation = match validated {
        true => transformation.initial_template(QName::new(Some(XSLT), "initial-template")),
        false => transformation.source_uri(URI),
    };
    let mut transformation = transformation.resources(Arc::new(resources)).limits(limits);
    let as_text = size % 2 == 1 || size == usize::MAX;
    if !as_text {
        transformation =
            transformation.write_results(move |uri| Ok(Box::new(File(Arc::clone(&shared), uri.map(str::to_owned)))));
    }
    if size != usize::MAX {
        transformation = transformation.text_results(as_text).result_part_size(size).remembered_part_size(remembered);
    }
    let outcome = transformation.run();
    let (streamed, messages) = (outcome.streamed_documents(), outcome.messages().len());
    let results = outcome.into_result()?;
    if as_text {
        return Ok((results.principal().to_bytes()?, streamed, messages));
    }
    let bytes = files.lock().ok().and_then(|files| files.get(&None).cloned());
    Ok((bytes.unwrap_or_default(), streamed, messages))
}

/// Whether the stylesheet is streamable, so that there was something to compare.
fn check(sheet: &str, document: &str, size: usize, remembered: usize, once: bool) -> Result<bool, String> {
    let module = Document::parse(sheet).map_err(|e| e.to_string())?;
    let Ok(compiled) = Stylesheet::builder().check_streamability(true).compile(&module.root()) else {
        return Ok(false);
    };
    let mut kept = Resources::new();
    let options = ParseOptions::default().document_uri(URI.to_owned());
    let parsed = Document::parse_with(document, &options).map_err(|e| e.to_string())?;
    kept.add_document(URI, parsed.as_xdm().clone());
    let mut read = Resources::new();
    let bytes = document.as_bytes().to_vec();
    match once {
        true => read.add_reader_once(URI, Cursor::new(bytes)),
        false => read.add_reader(URI, move || Ok(Box::new(Cursor::new(bytes.clone())))),
    }
    let validated = sheet.contains("xsl:source-document");
    let expected = transform(&compiled, validated, kept, usize::MAX, usize::MAX);
    let found = transform(&compiled, validated, read, size, remembered);
    let is_limit = |outcome: &Outcome| outcome.as_ref().is_err_and(|e| e.category() == ErrorCategory::Limit);
    if is_limit(&expected) || is_limit(&found) {
        return Ok(false);
    }
    let render = |outcome: &Outcome| match outcome {
        Ok((bytes, _, messages)) => format!("{} ({messages} messages)", String::from_utf8_lossy(bytes)),
        Err(e) => e.to_string(),
    };
    let same = match (&expected, &found) {
        (Ok((expected, _, first)), Ok((found, streamed, second))) => {
            *streamed == 1 && expected == found && first == second
        }
        // Which of several errors is found first may differ, but nothing must
        // be called unsupported only because it is streamed.
        (Err(expected), Err(found)) => {
            let unsupported = |e: &nimloth::Error| e.code().local_name() == "NMLT0002";
            !unsupported(found) || unsupported(expected)
        }
        // What nobody reads is not validated either, and a predicate with typed
        // values that do not compare is not evaluated for it (XPath §2.3.4).
        (Err(expected), Ok((_, 1, _))) => {
            let code = expected.code().local_name();
            validated && (code.starts_with("XTTE15") || code == "XPTY0004")
        }
        _ => false,
    };
    match same {
        true => Ok(true),
        false => Err(format!("in memory: {}\nstreamed:  {}", render(&expected), render(&found))),
    }
}

/// How much is remembered for a second pass: nothing, a little or all.
fn pick_size(rng: &mut Rng) -> usize {
    [0, 600, 2000, usize::MAX].get(rng.below(4)).copied().unwrap_or_default()
}

/// Returns the number of problems.
pub fn run(iterations: usize, seed: u64) -> usize {
    start_watch();
    let mut rng = Rng(seed);
    let (mut problems, mut compared) = (0, 0);
    for _ in 0..iterations {
        let sheet = stylesheet(&mut rng);
        let mut document = String::new();
        element(&mut rng, 4, &mut document);
        let size = 1 + rng.below(4);
        let remembered = pick_size(&mut rng);
        let once = rng.below(4) == 0;
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((std::time::Instant::now(), format!("{sheet}\n{document}")));
        }
        let message = match catch_unwind(AssertUnwindSafe(|| check(&sheet, &document, size, remembered, once))) {
            Ok(Ok(is_streamable)) => {
                compared += usize::from(is_streamable);
                continue;
            }
            Ok(Err(message)) => message,
            Err(_) => "PANIC".to_owned(),
        };
        problems += 1;
        println!(
            "STREAMING {message}\n{sheet}\n{document}\nparts of {size}, {remembered} bytes remembered, readable once: {once}"
        );
        if problems >= 20 {
            break;
        }
    }
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    println!("{compared} streamed transformations compared");
    problems
}
