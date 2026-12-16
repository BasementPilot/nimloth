//! Constructors and the other expressions that XPath does not have.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{fails, gives, gives_for, refused};

#[test]
fn direct_constructors() {
    gives("<a/>", "<a/>");
    gives("<a b='1' c=\"{1 + 1}x{()}{3, 4}\">t{1, 2}{'u'}</a>", "<a b=\"1\" c=\"2x3 4\">t1 2u</a>");
    gives("<a b='''\"\"{{}}'>{{&lt;&#65;}}</a>", "<a b=\"'&quot;&quot;{}\">{&lt;A}</a>");
    gives("<a>  <b/>  </a>", "<a><b/></a>");
    gives("declare boundary-space preserve; <a> <b/> </a>", "<a> <b/> </a>");
    gives("<a> x <b/>&#32;</a>", "<a> x <b/> </a>");
    gives("<a>{' '}<b/></a>", "<a> <b/></a>");
    gives("<a><![CDATA[<&{]]></a>", "<a>&lt;&amp;{</a>");
    gives("<!--c-->, <?p d?>, <a><!--x--><?q?></a>", "<!--c--><?p d?><a><!--x--><?q?></a>");
    gives("<a>{attribute b { 1 }, 'x'}</a>", "<a b=\"1\">x</a>");
    gives("count(<a>{'', ''}</a>/text())", "1");
    gives("count(<a>{''}</a>/text())", "0");
    gives("string(<a b='x&#10;y\n z'/>/@b)", "x\ny  z");
    refused("<a></b>", "XQST0118");
    refused("<a b='1' b='2'/>", "XQST0040");
    refused("<a b='1'c='2'/>", "XPST0003");
    refused("<a>}</a>", "XPST0003");
    refused("<a>&none;</a>", "XPST0003");
    refused("<a b='<'/>", "XPST0003");
    refused("<a>", "XPST0003");
    refused("<!-- a -- b -->", "XPST0003");
    refused("<?xml d?>", "XPST0003");
    refused("<p:a/>", "XPST0081");
    refused("<a>&#0;</a>", "XQST0090");
    fails("<a>{1, attribute b { 1 }}</a>", "XQTY0024");
    fails("<a b='1'>{attribute b { 1 }}</a>", "XQDY0025");
    fails("<a>{true#0}</a>", "XQTY0105");
    fails("<a>{map { }}</a>", "XQTY0105");
    gives("<a>{[1, [2, 3]]}</a>", "<a>1 2 3</a>");
}

#[test]
fn namespaces_of_constructors() {
    gives("<a xmlns='urn:a' xmlns:p='urn:p'><p:b/></a>", "<a xmlns=\"urn:a\" xmlns:p=\"urn:p\"><p:b/></a>");
    gives("namespace-uri(<a xmlns='urn:a'><b/></a>/*)", "urn:a");
    gives("<a xmlns='urn:a'>{<b xmlns=''/>}</a>", "<a xmlns=\"urn:a\"><b xmlns=\"\"/></a>");
    gives("declare default element namespace 'urn:d'; <a/>", "<a xmlns=\"urn:d\"/>");
    gives("declare namespace p = 'urn:p'; <a p:x='1'/>", "<a xmlns:p=\"urn:p\" p:x=\"1\"/>");
    gives("<a xmlns:p='urn:p'>{in-scope-prefixes(<b/>)[. ne 'xml']}</a>", "<a xmlns:p=\"urn:p\">p</a>");
    let copy = "declare copy-namespaces %; let $e := <e xmlns:p='urn:p' xmlns:q='urn:q' q:x='1'/> \
                return sort(in-scope-prefixes(<f xmlns:r='urn:r'>{$e}</f>/e))";
    gives(&copy.replace('%', "preserve, inherit"), "p q r xml");
    gives(&copy.replace('%', "preserve, no-inherit"), "p q xml");
    gives(&copy.replace('%', "no-preserve, inherit"), "q r xml");
    gives(&copy.replace('%', "no-preserve, no-inherit"), "q xml");
    refused("<a xmlns:p='urn:p' xmlns:p='urn:q'/>", "XQST0071");
    refused("<a xmlns:xml='urn:p'/>", "XQST0070");
    refused("<a xmlns:xmlns='urn:p'/>", "XQST0070");
    refused("<a xmlns:p=''/>", "XQST0085");
    refused("<a xmlns='{1}'/>", "XQST0022");
    refused("<a xmlns:p='urn:p' xmlns:q='urn:p' p:x='' q:x=''/>", "XQST0040");
}

#[test]
fn computed_constructors() {
    gives(
        "element a { attribute b { 1, 2 }, 'x', comment { 'c' }, processing-instruction p { ' d' } }",
        "<a b=\"1 2\">x<!--c--><?p d?></a>",
    );
    gives("element { 'a' } { }", "<a/>");
    gives("element { QName('urn:p', 'p:a') } { 1 }", "<p:a xmlns:p=\"urn:p\">1</p:a>");
    gives("element Q{urn:p}a { }", "<a xmlns=\"urn:p\"/>");
    gives("document { <a/>, 'x' } instance of document-node()", "true");
    gives("text { 1, 2 }", "1 2");
    gives("count(text { () })", "0");
    gives("<a>{namespace p { 'urn:p' }}</a>", "<a xmlns:p=\"urn:p\"/>");
    gives("<p:a xmlns:p='urn:q'>{namespace { '' } { 'urn:p' }}</p:a>/namespace-uri-for-prefix('', .)", "urn:p");
    gives("count((<a/>, <a/>) | <a/>)", "3");
    gives("<a/> is <a/>", "false");
    gives("element a { } instance of element(a, xs:untyped)", "true");
    fails("element { 1 } { }", "XPTY0004");
    fails("element { 'p:a' } { }", "XQDY0074");
    fails("element { '1' } { }", "XQDY0074");
    fails("element { QName('http://www.w3.org/2000/xmlns/', 'xmlns:a') } { }", "XQDY0096");
    fails("attribute { 'xmlns' } { }", "XQDY0044");
    fails("attribute xml:id { 'a b' } ! <a>{.}</a>", "XQDY0091");
    fails("attribute xml:space { 'x' } ! <a>{.}</a>", "XQDY0092");
    fails("comment { 'a--b' }", "XQDY0072");
    fails("processing-instruction p { '?>' }", "XQDY0026");
    fails("processing-instruction xml { '' }", "XQDY0064");
    fails("processing-instruction { 'a b' } { '' }", "XQDY0041");
    fails("document { attribute a { } }", "XPTY0004");
    fails("namespace xml { 'urn:x' }", "XQDY0101");
    fails("<a>{namespace p { 'urn:p' }, namespace p { 'urn:q' }}</a>", "XQDY0102");
    fails("element a { namespace { '' } { 'urn:p' } }", "XQDY0102");
}

#[test]
fn switch_and_typeswitch() {
    gives(
        "for $x in (1, 2, 'a', 9) return switch ($x) case 1 return 'one' case 2 case 'a' return 'two' default return '?'",
        "one two two ?",
    );
    gives("switch (()) case () return 'none' default return 'some'", "none");
    gives("switch (xs:double('NaN')) case xs:double('NaN') return 1 default return 2", "1");
    gives("switch (1) case 1 return 'a' case 1 div 0 return 'b' default return 'c'", "a");
    gives("switch (<a>x</a>) case 'x' return 1 default return 2", "1");
    fails("switch ((1, 2)) case 1 return 1 default return 2", "XPTY0004");
    refused("switch (1) default return 2", "XPST0003");
    let test = "typeswitch (%) case $i as xs:integer | xs:string return 'i' || $i case element(a) return 'a' \
                case $n as node()+ return count($n) default $d return 'd' || count($d)";
    for (value, expected) in
        [("5", "i5"), ("'s'", "is"), ("<a/>", "a"), ("(<b/>, <c/>)", "2"), ("(1, 2)", "d2"), ("()", "d0")]
    {
        gives(&test.replace('%', value), expected);
    }
    refused("typeswitch (1) case xs:none return 1 default return 2", "XPST0051");
    refused("typeswitch (1) case $x as xs:integer return 1 default return $x", "XPST0008");
}

#[test]
fn try_and_catch() {
    const ERR: &str = "declare namespace err = 'http://www.w3.org/2005/xqt-errors'; ";
    gives("try { 1 div 0 } catch * { 'caught' }", "caught");
    gives(&format!("{ERR}try {{ 1 div 0 }} catch err:FOAR0001 {{ local-name-from-QName($err:code) }}"), "FOAR0001");
    gives(
        "try { error(xs:QName('local:e'), 'why', (1, 2)) } catch local:e { $err:description, $err:value }",
        "why 1 2",
    );
    gives("try { error() } catch *:none { 1 } catch err:* { 2 }", "2");
    gives("try { error(QName('urn:e', 'e')) } catch Q{urn:x}* | Q{urn:e}e { 'both' }", "both");
    gives("try { 1\n + <a>x</a> } catch * { $err:line-number }", "1");
    gives("try { 'ok' } catch * { 'no' }", "ok");
    gives("try { } catch * { 1 }", "");
    gives("let $x := 1 return try { $x, error() } catch * { $x + 1 }", "2");
    fails("try { 1 div 0 } catch err:XPTY0004 { 1 }", "FOAR0001");
    fails("try { 1 div 0 } catch * { error(xs:QName('err:FORG0001')) }", "FORG0001");
    // Errors that are found before do not count.
    refused("try { $none } catch * { 1 }", "XPST0008");
    refused("try { 1 }", "XPST0003");
}

#[test]
fn strings_and_extensions() {
    gives("``[a`{1 + 1}`b`{'c', 'd'}`{}]]]``", "a2bc d{}]]");
    gives("``[]``", "");
    gives("``[`{}`x]``", "x");
    gives("``[&amp;\"']``", "&amp;amp;\"'");
    refused("``[`{1}", "XPST0003");
    gives("declare namespace x = 'urn:x'; (# x:y any text #) { 1 }", "1");
    refused("declare namespace x = 'urn:x'; (# x:y #) { }", "XQST0079");
    refused("(# x:y #) { 1 }", "XPST0081");
    gives("ordered { 1, 2 }, unordered { 3 }", "1 2 3");
    gives("(: a (: b :) :) 1 (::)", "1");
    refused("(: a 1", "XPST0003");
    gives("\"&lt;&#x41;&quot;\"\"\"", "&lt;A\"\"");
    refused("'&nbsp;'", "XPST0003");
}

#[test]
fn inline_functions_and_annotations() {
    refused("%private function() { 1 }", "XQST0125");
    refused("%xs:x function() { 1 }", "XQST0045");
    gives("let $f := function($x) { <a>{$x}</a> } return $f(1)", "<a>1</a>");
    gives("function($x) { for $y in $x order by $y return $y }((2, 1))", "1 2");
    gives("declare namespace p = 'urn:p'; declare function p:f() { 1 }; (p:f#0)() + p:f()", "2");
}

#[test]
fn paths_have_no_namespace_axis() {
    gives_for("<r><a/><b/></r>", "/r/(a, b)/name()", "a b");
    refused("<a/>/namespace::*", "XPST0003");
    refused("<a/>/namespace-node()", "XQST0134");
    gives_for("<r><a/><a/></r>", "count(/r/a ! <x>{.}</x>/a)", "2");
}
