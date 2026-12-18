//! Grouping, merging, keys, accumulators, numbers and strings (§10, §14 to
//! §18, §20).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile_with, document, fails, files, gives, invalid, refuses, yields};
use nimloth_xslt::{Stylesheet, Transformation};

const ITEMS: &str = "<r><i k='a'>1</i><i k='b'>2</i><i k='a'>3</i><i k='a'>4</i></r>";

fn grouped(attributes: &str) -> String {
    format!(
        "<xsl:for-each-group select='*/i' {attributes}>({{current-grouping-key()}}:{{current-group()}})</xsl:for-each-group>"
    )
}

#[test]
fn groups() {
    yields(&grouped("group-by='@k'"), ITEMS, "(a:1 3 4)(b:2)");
    yields(&grouped("group-by='@k, \"all\"'"), ITEMS, "(a:1 3 4)(all:1 2 3 4)(b:2)");
    yields(&grouped("group-adjacent='@k'"), ITEMS, "(a:1)(b:2)(a:3 4)");
    let pattern = |a: &str| format!("<xsl:for-each-group select='*/i' {a}>({{current-group()}})</xsl:for-each-group>");
    yields(&pattern("group-starting-with='i[@k = \"a\"]'"), ITEMS, "(1 2)(3)(4)");
    yields(&pattern("group-ending-with='i[@k = \"b\"]'"), ITEMS, "(1 2)(3 4)");
    yields(&grouped("group-by='@k, 1' composite='yes'"), ITEMS, "(a 1:1 3 4)(b 1:2)");
    // Sorted by the first item of each group.
    yields(
        "<xsl:for-each-group select='*/i' group-by='@k'><xsl:sort select='current-grouping-key()' order='descending'/>{current-grouping-key()}{position()}</xsl:for-each-group>",
        ITEMS,
        "b1a2",
    );
    refuses(&grouped(""), ITEMS, "XTSE1080");
    refuses(&grouped("group-by='@k' group-adjacent='@k'"), ITEMS, "XTSE1080");
    refuses(&grouped("group-starting-with='i' composite='yes'"), ITEMS, "XTSE1090");
    refuses(&grouped("group-adjacent='()'"), ITEMS, "XTTE1100");
    yields(
        "<xsl:for-each-group select='1 to 5' group-starting-with='.[. mod 2 = 0]'>[{current-group()}]</xsl:for-each-group>",
        ITEMS,
        "[1][2 3][4 5]",
    );
    refuses("{current-group()}", ITEMS, "XTDE1061");
    refuses("{current-grouping-key()}", ITEMS, "XTDE1071");
    refuses(
        &pattern("group-starting-with='i'").replace("{current-group()}", "{current-grouping-key()}"),
        ITEMS,
        "XTDE1071",
    );
    refuses(&grouped("group-by='@k' collation='urn:none'"), ITEMS, "XTDE1110");
}

#[test]
fn merging() {
    let merge = |keys: (&str, &str), action: &str| {
        format!(
            "<xsl:variable name='a' select='1, 3, 5'/><xsl:variable name='b' select='3, 4'/><xsl:merge>\
             <xsl:merge-source name='a' select='$a'><xsl:merge-key select='.' {}/></xsl:merge-source>\
             <xsl:merge-source name='b' select='$b'><xsl:merge-key select='.' {}/></xsl:merge-source>\
             <xsl:merge-action>{action}</xsl:merge-action></xsl:merge>",
            keys.0, keys.1
        )
    };
    let action = "{current-merge-key()}:{count(current-merge-group())}{count(current-merge-group(\"b\"))},";
    yields(&merge(("", ""), action), "<r/>", "1:10,3:21,4:11,5:10,");
    refuses(&merge(("order='descending'", "order='descending'"), action), "<r/>", "XTDE2220");
    refuses(&merge(("order='descending'", ""), action), "<r/>", "XTDE2210");
    refuses(&merge(("", ""), "{current-merge-group(\"c\")}"), "<r/>", "XTDE3490");
    refuses("{current-merge-group()}", "<r/>", "XTDE3480");
    // Streamable sources have snapshots, also without streaming (§15.4).
    let streamable = |attributes: &str| {
        format!(
            "<xsl:merge><xsl:merge-source select='a/b' {attributes}><xsl:merge-key select='.'/></xsl:merge-source>\
             <xsl:merge-action>{{count(current-merge-group()/../b)}}{{current-merge-group()/../@c}}</xsl:merge-action></xsl:merge>"
        )
    };
    let source = "<a c='x'><b>1</b><b>2</b></a>";
    yields(&streamable("streamable='no'"), source, "2x2x");
    yields(&streamable("streamable='yes'"), source, "1x1x");
    refuses(&streamable("for-each-item='1' streamable='yes'"), source, "XTSE3195");
    refuses(&streamable("for-each-item='1' for-each-source='1'"), source, "XTSE3195");
    refuses(&streamable("use-accumulators=''"), source, "XTSE3195");
    refuses("{current-merge-key()}", "<r/>", "XTDE3510");
    refuses(
        "<xsl:merge><xsl:merge-source select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source select='1'/><xsl:merge-action/></xsl:merge>",
        "<r/>",
        "XTSE0010",
    );
    // Sources that are sorted first.
    yields(
        "<xsl:merge><xsl:merge-source select='3, 1, 2' sort-before-merge='yes'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "<r/>",
        "123",
    );
}

#[test]
fn keys() {
    let key = |use_: &str, body: &str| {
        format!("<xsl:key name='k' match='i' use='{use_}'/><xsl:template match='/'>{body}</xsl:template>")
    };
    gives(&key("@k", "{key('k', 'a')}|{key('k', ('b', 'a'))}|{key('k', 'x')}"), ITEMS, "1 3 4|1 2 3 4|");
    gives(&key("xs:integer(.)", "{key('k', 2.0)/@k}{key('k', '2')}"), ITEMS, "b");
    gives(&key("@k", "{count(key('k', 'a', */i[1]))}"), ITEMS, "1");
    gives(
        "<xsl:key name='k' match='i' composite='yes' use='@k, string()'/><xsl:template match='/'>{key('k', ('a', '3'))}</xsl:template>",
        ITEMS,
        "3",
    );
    gives(
        "<xsl:key name='k' match='i' use='@k'/><xsl:template match='key(\"k\", \"b\")'>[{.}]</xsl:template>",
        ITEMS,
        "1[2]34",
    );
    fails(&key("@k", "{key('none', 1)}"), ITEMS, "XTDE1260");
    fails(&key("key(&quot;k&quot;, 1)", "{key('k', 1)}"), ITEMS, "XTDE0640");
    fails(&key("@k", "{for $x in 1 return key('k', 'a', $x)}"), ITEMS, "XPTY0004");
    invalid("<xsl:key name='k' match='i'/>", "XTSE1205");
    invalid("<xsl:key name='k' match='i' use='1'>x</xsl:key>", "XTSE1205");
    invalid("<xsl:key name='k' match='i' use='1'/><xsl:key name='k' match='j' use='1' composite='yes'/>", "XTSE1222");
}

#[test]
fn accumulators() {
    let depth = "<xsl:accumulator name='d' as='xs:integer' initial-value='0'><xsl:accumulator-rule match='*' select='$value + 1'/>\
                 <xsl:accumulator-rule match='*' phase='end' select='$value - 1'/></xsl:accumulator>\
                 <xsl:mode use-accumulators='#all' on-no-match='shallow-skip'/>";
    gives(
        &format!(
            "{depth}<xsl:template match='b'>{{accumulator-before('d')}}{{accumulator-after('d')}}<xsl:apply-templates/></xsl:template>"
        ),
        "<a><b><b/></b><b/></a>",
        "213221",
    );
    fails("<xsl:template match='/'>{accumulator-before('d')}</xsl:template>", "<a/>", "XTDE3340");
    fails(
        &format!(
            "{depth}<xsl:template match='@x'>{{accumulator-before('d')}}</xsl:template><xsl:template match='a'><xsl:apply-templates select='@x'/></xsl:template>"
        ),
        "<a x=''/>",
        "XTTE3360",
    );
    fails(
        &format!(
            "{depth}<xsl:template match='/'><xsl:for-each select='1'>{{accumulator-before('d')}}</xsl:for-each></xsl:template>"
        ),
        "<a/>",
        "XTTE3360",
    );
    let cyclic = "<xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='*' select='accumulator-after(\"a\")'/></xsl:accumulator>\
                  <xsl:mode use-accumulators='a'/><xsl:template match='a'>{accumulator-before('a')}</xsl:template>";
    fails(cyclic, "<a/>", "XTDE3400");
    invalid("<xsl:accumulator name='a' initial-value='0'/>", "XTSE0010");
    invalid("<xsl:mode use-accumulators='none'/>", "XTSE3300");
    let one =
        "<xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='*' select='1'/></xsl:accumulator>";
    invalid(&one.repeat(2), "XTSE3350");
    // A value of the wrong type.
    let wrong = "<xsl:accumulator name='a' as='xs:integer' initial-value='0'><xsl:accumulator-rule match='*' select='\"x\"'/></xsl:accumulator>\
                 <xsl:mode use-accumulators='a'/><xsl:template match='a'>{accumulator-before('a')}</xsl:template>";
    fails(wrong, "<a/>", "XPTY0004");
}

#[test]
fn numbers() {
    let source = "<r><c><p/><p/></c><c><p/><c><p/></c></c></r>";
    let number = |a: &str| format!("<xsl:for-each select='//p'><xsl:number {a}/>,</xsl:for-each>");
    yields(&number(""), source, "1,2,1,1,");
    yields(&number("level='any'"), source, "1,2,3,4,");
    yields(&number("level='multiple' count='c|p' format='1.a'"), source, "1.a,1.b,2.a,2.b.a,");
    yields(&number("level='multiple' count='c|p' format='(A-1)'"), source, "(A-1),(A-2),(B-1),(B-2-1),");
    yields(&number("level='any' from='c'"), source, "1,2,1,1,");
    yields(&number("level='any' start-at='10'"), source, "10,11,12,13,");
    let value = |a: &str| format!("<xsl:number {a}/>");
    yields(&value("value='1234567' grouping-separator=',' grouping-size='3'"), source, "1,234,567");
    yields(&value("value='4, 9' format='I;i'"), source, "IV;ix");
    yields(&value("value='21' format='w' ordinal='yes'"), source, "twenty-first");
    yields(&value("value='3' format='&#x2460;'"), source, "\u{2462}");
    yields(&value("value='0, 21, 50, 51' format='&#x2460;'"), source, "\u{24EA}.\u{3251}.\u{32BF}.51");
    yields(&value("value='0, 10, 11, 20, 21' format='&#x2776;'"), source, "\u{24FF}.\u{277F}.\u{24EB}.\u{24F4}.21");
    yields(&value("value='0, 9, 10' format='&#x1F102;'"), source, "\u{1F101}.\u{1F10A}.10");
    refuses(&value("value='-1'"), source, "XTDE0980");
    refuses(&value("value='\"x\"'"), source, "XTDE0980");
    refuses(&value("value='1' level='any'"), source, "XTSE0975");
    refuses("<xsl:for-each select='1'><xsl:number/></xsl:for-each>", source, "XTTE0990");
    refuses(&value("select='//p'"), source, "XTTE1000");
}

#[test]
fn analyzing_strings() {
    let analyze = |regex: &str, flags: &str| {
        format!(
            "<xsl:analyze-string select='\"a1b22\"' regex='{regex}' flags='{flags}'><xsl:matching-substring>[{{regex-group(1)}}]</xsl:matching-substring><xsl:non-matching-substring>{{.}}</xsl:non-matching-substring></xsl:analyze-string>"
        )
    };
    yields(&analyze("([0-9]+)", ""), "<r/>", "a[1]b[22]");
    yields(&analyze("(B)", "i"), "<r/>", "a1[b]22");
    yields("{regex-group(1)}", "<r/>", "");
    refuses(&analyze("(", ""), "<r/>", "XTDE1140");
    refuses(&analyze("a", "z"), "<r/>", "XTDE1145");
    refuses("<xsl:analyze-string select='\"a\"' regex='a'/>", "<r/>", "XTSE1130");
    refuses(
        "<xsl:analyze-string select='1, 2' regex='a'><xsl:matching-substring/></xsl:analyze-string>",
        "<r/>",
        "XPTY0004",
    );
}

#[test]
fn additional_functions() {
    yields("{current()/name(*)}{*[name(current()/*) = 'r']/name()}", "<r/>", "rr");
    yields("{format-number(1234.5, '#,##0.00')}", "<r/>", "1,234.50");
    gives(
        "<xsl:decimal-format name='f:d' decimal-separator=',' grouping-separator='.'/><xsl:template match='/'>{format-number(1234.5, '#.##0,00', 'f:d')}</xsl:template>",
        "<r/>",
        "1.234,50",
    );
    invalid("<xsl:decimal-format decimal-separator=','/>", "XTSE1300");
    invalid("<xsl:decimal-format NaN='a'/><xsl:decimal-format NaN='b'/>", "XTSE1290");
    yields(
        "{system-property('xsl:version')} {system-property('xsl:is-schema-aware')} {system-property('f:x')}",
        "<r/>",
        "3.0 yes ",
    );
    refuses("{system-property('p:x')}", "<r/>", "XTDE1390");
    refuses("{element-available('p:x')}", "<r/>", "XTDE1440");
    refuses("{function-available('p:x')}", "<r/>", "XTDE1400");
    refuses("{type-available('p:x')}", "<r/>", "XTDE1428");
    yields(
        "{unparsed-entity-uri('e')}|{unparsed-entity-public-id('e')}|{unparsed-entity-uri('x')}",
        "<!DOCTYPE r [<!NOTATION n SYSTEM 'n'><!ENTITY e PUBLIC 'pub' 'e.gif' NDATA n>]><r/>",
        "http://example.com/e.gif|pub|",
    );
    yields("{let $c := copy-of(//b) return (root($c) is $c, $c/..)}{snapshot(//b)/../name()}", "<a><b/></a>", "truea");
    yields("{json-to-xml('[1]')/*/name()}{xml-to-json(json-to-xml('[1]'))}", "<r/>", "array[1]");
    yields("{generate-id(.) = generate-id(/)}{count(available-system-properties()) gt 5}", "<r/>", "truetrue");
}

#[test]
fn maps_and_arrays() {
    yields(
        "<xsl:variable name='m' as='map(*)'><xsl:map><xsl:map-entry key='1' select='\"a\"'/><xsl:map-entry key='2'>b</xsl:map-entry></xsl:map></xsl:variable>{$m(1)}{$m(2)}{map:size($m)}",
        "<r/>",
        "ab2",
    );
    refuses(
        "<xsl:variable name='m' as='map(*)'><xsl:map><xsl:map-entry key='1'/><xsl:map-entry key='1.0'/></xsl:map></xsl:variable>{$m(1)}",
        "<r/>",
        "XTDE3365",
    );
    refuses("<xsl:sequence as='x' select='1'/>", "<r/>", "XTSE0090");
    refuses(
        "<xsl:variable name='m' as='item()*'><xsl:map><xsl:sequence select='1'/></xsl:map></xsl:variable>{$m}",
        "<r/>",
        "XTTE3375",
    );
}

#[test]
fn documents() {
    let resources = files(&[("d.xml", "<d><e id='1'/> </d>"), ("t.txt", "l1\nl2")]);
    let with = |declarations: &str| {
        let sheet = compile_with(Stylesheet::builder(), declarations)?;
        let source = document("in.xml", "<r href='d.xml'/>");
        let run = Transformation::new(&sheet).source(source.root()).resources(resources.clone()).run();
        run.into_result()?.principal().serialize()
    };
    let content = |c: &str| with(&format!("<xsl:template match='/'>{c}</xsl:template>"));
    assert_eq!(
        content("{document('d.xml')/d/name()}{document(*/@href)/*/*/@id}{unparsed-text-lines('t.txt')[2]}").unwrap(),
        "d1l2"
    );
    assert!(content("{document('')}").unwrap_err().is("FODC0002"));
    assert_eq!(content("<xsl:source-document href='d.xml'>{count(*)}</xsl:source-document>").unwrap(), "1");
    assert!(content("{doc('none.xml')}").unwrap_err().is("FODC0002"));
    assert!(content("<xsl:source-document href='none.xml'/>").unwrap_err().is("FODC0002"));
    // Whitespace is stripped from documents that are read.
    let strip = "<xsl:strip-space elements='*'/><xsl:template match='/'>{count(doc('d.xml')//text())}</xsl:template>";
    assert_eq!(with(strip).unwrap(), "0");
    let preserved = "<xsl:strip-space elements='*'/><xsl:preserve-space elements='d'/><xsl:template match='/'>{count(doc('d.xml')//text())}</xsl:template>";
    assert_eq!(with(preserved).unwrap(), "1");
    invalid("<xsl:strip-space elements='a'/><xsl:preserve-space elements='a'/>", "XTSE0270");
}
