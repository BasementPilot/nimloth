//! Instructions of sequence constructors (§8, §11, §15 to §17).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{fails, gives, invalid, refuses, yields};

#[test]
fn literal_results() {
    yields("<a b='{1+1}' c='{{}}'>x{2}{{y}}</a>", "<r/>", "<a b=\"2\" c=\"{}\">x2{y}</a>");
    yields("<a xsl:expand-text='no'>{1}</a>", "<r/>", "<a>{1}</a>");
    refuses("<a b='{1'/>", "<r/>", "XTSE0350");
    refuses("<a b='1}'/>", "<r/>", "XTSE0370");
    refuses("<a xsl:other=''/>", "<r/>", "XTSE0805");
    refuses("<a b='{1 to}'/>", "<r/>", "XPST0003");
    refuses("{$x}", "<r/>", "XPST0008");
    refuses("{f:none()}", "<r/>", "XPST0017");
    // Namespaces, aliases and prefixes that are not wanted.
    yields("<a xmlns='urn:a' xmlns:p='urn:p' p:q='1'/>", "<r/>", "<a xmlns=\"urn:a\" xmlns:p=\"urn:p\" p:q=\"1\"/>");
    yields("<a xmlns:p='urn:p'/>", "<r/>", "<a xmlns:p=\"urn:p\"/>");
    yields("<a xmlns:p='urn:p' xsl:exclude-result-prefixes='p'/>", "<r/>", "<a/>");
    gives(
        "<xsl:namespace-alias stylesheet-prefix='f' result-prefix='xsl'/><xsl:template match='/'><f:if test='1'/></xsl:template>",
        "<r/>",
        "<xsl:if xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" test=\"1\"/>",
    );
    refuses("<a xsl:exclude-result-prefixes='nope'/>", "<r/>", "XTSE0808");
    // Attribute sets.
    let sets = "<xsl:attribute-set name='s' use-attribute-sets='t'><xsl:attribute name='b'>1</xsl:attribute></xsl:attribute-set>\
                <xsl:attribute-set name='t'><xsl:attribute name='a' select='position()'/><xsl:attribute name='b'>0</xsl:attribute></xsl:attribute-set>";
    gives(
        &format!("{sets}<xsl:template match='/'><e xsl:use-attribute-sets='s' c='2'/></xsl:template>"),
        "<r/>",
        "<e a=\"1\" b=\"1\" c=\"2\"/>",
    );
    // A circle only matters where it is used.
    let circle =
        "<xsl:attribute-set name='s' use-attribute-sets='t'/><xsl:attribute-set name='t' use-attribute-sets='s'/>";
    let with = |element: &str| format!("{circle}<xsl:template match='/'>{element}</xsl:template>");
    gives(&with("<e/>"), "<r/>", "<e/>");
    fails(&with("<e xsl:use-attribute-sets='s'/>"), "<r/>", "XTDE0640");
    invalid(
        "<xsl:attribute-set name='s' use-attribute-sets='t' streamable='yes'/><xsl:attribute-set name='t'/>",
        "XTSE0730",
    );
    invalid("<xsl:template match='/' extension-element-prefixes='xsl'/>", "XTSE0085");
    invalid("<xsl:attribute-set name='s' use-attribute-sets='t'/>", "XTSE0710");
}

#[test]
fn constructed_nodes() {
    yields(
        "<xsl:element name='{\"a\"}'><xsl:attribute name='b' select='1 to 3' separator='-'/></xsl:element>",
        "<r/>",
        "<a b=\"1-2-3\"/>",
    );
    yields(
        "<xsl:element name='p:a' namespace='urn:p'><xsl:attribute name='p:b' namespace='urn:q'/></xsl:element>",
        "<r/>",
        "<p:a xmlns:p=\"urn:p\" xmlns:p_0=\"urn:q\" p_0:b=\"\"/>",
    );
    refuses("<xsl:element name='{\"1\"}'/>", "<r/>", "XTDE0820");
    refuses("<xsl:element name='p:a'/>", "<r/>", "XTDE0830");
    refuses("<xsl:element name='a' namespace='http://www.w3.org/2000/xmlns/'/>", "<r/>", "XTDE0835");
    refuses("<a><xsl:attribute name='{\"1\"}'/></a>", "<r/>", "XTDE0850");
    refuses("<a><xsl:attribute name='{\"xmlns\"}'/></a>", "<r/>", "XTDE0855");
    refuses("<a><xsl:attribute name='p:a'/></a>", "<r/>", "XTDE0860");
    refuses("<a>x<xsl:attribute name='a'/></a>", "<r/>", "XTDE0410");
    refuses("<xsl:document><xsl:attribute name='a'/></xsl:document>", "<r/>", "XTDE0420");
    yields("<xsl:comment>a--b-</xsl:comment>", "<r/>", "<!--a- -b- -->");
    yields("<xsl:processing-instruction name='p'>  a?>b</xsl:processing-instruction>", "<r/>", "<?p a? >b?>");
    refuses("<xsl:processing-instruction name='{\"XML\"}'/>", "<r/>", "XTDE0890");
    refuses("<xsl:comment select='1'>x</xsl:comment>", "<r/>", "XTSE0940");
    refuses("<xsl:attribute name='a' select='1'>x</xsl:attribute>", "<r/>", "XTSE0840");
    refuses("<xsl:value-of select='1'>x</xsl:value-of>", "<r/>", "XTSE0870");
    refuses("<xsl:processing-instruction name='p' select='1'>x</xsl:processing-instruction>", "<r/>", "XTSE0880");
    // Namespace nodes.
    yields("<a><xsl:namespace name='p' select='\"urn:p\"'/></a>", "<r/>", "<a xmlns:p=\"urn:p\"/>");
    refuses("<a><xsl:namespace name='xmlns' select='\"u\"'/></a>", "<r/>", "XTDE0920");
    refuses("<a><xsl:namespace name='xml' select='\"u\"'/></a>", "<r/>", "XTDE0925");
    refuses("<a><xsl:namespace name='p' select='\"\"'/></a>", "<r/>", "XTDE0930");
    refuses("<a><xsl:namespace name='p'/></a>", "<r/>", "XTSE0910");
    refuses(
        "<a><xsl:namespace name='p'>u</xsl:namespace><xsl:namespace name='p'>v</xsl:namespace></a>",
        "<r/>",
        "XTDE0430",
    );
    refuses("<a><xsl:namespace name=''>u</xsl:namespace></a>", "<r/>", "XTDE0440");
    refuses("<a><xsl:sequence select='abs#1'/></a>", "<r/>", "XTDE0450");
}

#[test]
fn sequences_and_text() {
    yields(
        "<a><xsl:sequence select='1, 2, \"x\"'/><xsl:sequence select='3'/><b/><xsl:sequence select='4'/></a>",
        "<r/>",
        "<a>1 2 x 3<b/>4</a>",
    );
    yields("<xsl:value-of select='1 to 3'/>|<xsl:value-of select='1 to 3' separator=','/>", "<r/>", "1 2 3|1,2,3");
    yields("<xsl:text>{1} </xsl:text><xsl:text/> <b/>", "<r/>", "1 <b/>");
    yields("<xsl:copy-of select='//b'/><xsl:copy-of select='1 to 2'/>", "<r><b c='1'>x</b></r>", "<b c=\"1\">x</b>1 2");
    yields("<xsl:for-each select='*'><xsl:copy>{name()}</xsl:copy></xsl:for-each>", "<r a='1'/>", "<r>r</r>");
    yields("<xsl:copy select='*'>x</xsl:copy><xsl:copy select='()'>y</xsl:copy>", "<r/>", "<r>x</r>");
    refuses("<xsl:copy select='1, 2'/>", "<r/>", "XTTE3180");
    refuses("<xsl:for-each select='1'><xsl:sequence select='a'/></xsl:for-each>", "<r/>", "XPTY0020");
    refuses("<xsl:text><b/></xsl:text>", "<r/>", "XTSE0010");
    refuses("<xsl:sequence select='1'>x</xsl:sequence>", "<r/>", "XTSE3185");
}

#[test]
fn conditions_and_loops() {
    yields("<xsl:if test='*'>1</xsl:if><xsl:if test='0'>2</xsl:if>", "<r/>", "1");
    let choose = "<xsl:choose><xsl:when test='a'>a</xsl:when><xsl:when test='b'>b</xsl:when><xsl:otherwise>o</xsl:otherwise></xsl:choose>";
    let all = format!("<xsl:for-each select='*/*'>{choose}</xsl:for-each>");
    yields(&all, "<r><x><a/><b/></x><x><b/></x><x/></r>", "abo");
    refuses("<xsl:choose/>", "<r/>", "XTSE0010");
    refuses("<xsl:choose><xsl:otherwise/><xsl:when test='1'/></xsl:choose>", "<r/>", "XTSE0010");
    refuses("<xsl:if/>", "<r/>", "XTSE0010");
    refuses("<xsl:if test='1' other=''/>", "<r/>", "XTSE0090");
    refuses("<xsl:nothing/>", "<r/>", "XTSE0010");
    yields(
        "<xsl:for-each select='1 to 3'>{.}/{last()}<xsl:if test='position() lt 3'>,</xsl:if></xsl:for-each>",
        "<r/>",
        "1/3,2/3,3/3",
    );
}

#[test]
fn iterate() {
    let sum = "<xsl:iterate select='1 to 5'><xsl:param name='s' select='0'/><xsl:on-completion>={$s}</xsl:on-completion>\
               <xsl:choose><xsl:when test='. = 4'><xsl:break select='\"stop\"'/></xsl:when><xsl:otherwise>{$s},<xsl:next-iteration>\
               <xsl:with-param name='s' select='$s + .'/></xsl:next-iteration></xsl:otherwise></xsl:choose></xsl:iterate>";
    yields(sum, "<r/>", "0,1,3,stop");
    yields(&sum.replace(". = 4", "0"), "<r/>", "0,1,3,6,10,=15");
    yields("<xsl:iterate select='()'><xsl:on-completion select='\"e\"'/>x</xsl:iterate>", "<r/>", "e");
    refuses("<xsl:iterate select='1'><xsl:break/>x</xsl:iterate>", "<r/>", "XTSE3120");
    refuses(
        "<xsl:iterate select='1'><xsl:for-each select='1'><xsl:break/></xsl:for-each></xsl:iterate>",
        "<r/>",
        "XTSE3120",
    );
    refuses("<xsl:iterate select='1'><xsl:param name='p' as='xs:integer'/></xsl:iterate>", "<r/>", "XTSE3520");
    refuses(
        "<xsl:iterate select='1'><xsl:next-iteration><xsl:with-param name='p'/></xsl:next-iteration></xsl:iterate>",
        "<r/>",
        "XTSE3130",
    );
    // A long loop does not need the stack.
    yields(
        "<xsl:iterate select='1 to 100000'><xsl:param name='s' select='0'/><xsl:on-completion select='$s'/><xsl:next-iteration><xsl:with-param name='s' select='$s + 1'/></xsl:next-iteration></xsl:iterate>",
        "<r/>",
        "100000",
    );
}

#[test]
fn variables() {
    yields("<xsl:variable name='v'><b>1</b></xsl:variable>{$v instance of document-node()}{$v/b + 1}", "<r/>", "true2");
    yields("<xsl:variable name='v' as='element()*'><b/><c/></xsl:variable>{count($v)}", "<r/>", "2");
    yields("<xsl:variable name='v'/>[{$v}]{$v instance of xs:string}", "<r/>", "[]true");
    yields("<xsl:variable name='v' select='1'/><xsl:variable name='v' select='$v + 1'/>{$v}", "<r/>", "2");
    refuses("<xsl:variable name='v' as='xs:integer' select='\"x\"'/>", "<r/>", "XTTE0570");
    refuses("<xsl:variable name='v' select='1'>x</xsl:variable>", "<r/>", "XTSE0620");
    refuses("<xsl:variable name='v' select='$v'/>", "<r/>", "XPST0008");
    fails(
        "<xsl:variable name='v' select='$w'/><xsl:variable name='w' select='$v'/><xsl:template match='/'>{$v}</xsl:template>",
        "<r/>",
        "XTDE0640",
    );
    invalid("<xsl:variable name='v'/><xsl:variable name='v'/>", "XTSE0630");
    fails("<xsl:param name='p' required='yes'/><xsl:template match='/'/>", "<r/>", "XTDE0050");
}

#[test]
fn functions() {
    gives(
        "<xsl:function name='f:fac' as='xs:integer'><xsl:param name='n' as='xs:integer'/><xsl:sequence select='if ($n le 1) then 1 else $n * f:fac($n - 1)'/></xsl:function>\
         <xsl:template match='/'>{f:fac(20)} {(1 to 3) ! f:fac#1(.)} {f:fac(?)(4)}</xsl:template>",
        "<r/>",
        "2432902008176640000 1 2 6 24",
    );
    let function = |body: &str| {
        format!("<xsl:function name='f:f'>{body}</xsl:function><xsl:template match='/'>{{f:f(1)}}</xsl:template>")
    };
    fails(&function("<xsl:param name='a' as='xs:string'/>"), "<r/>", "XPTY0004");
    fails(&function("<xsl:param name='a'/><xsl:sequence select='.'/>"), "<r/>", "XPDY0002");
    invalid(&function("<xsl:param name='a' select='1'/>"), "XTSE0760");
    invalid(&function("<xsl:param name='a'/>").repeat(2), "XTSE0770");
    invalid("<xsl:function name='f'/>", "XTSE0740");
    invalid("<xsl:function name='fn:f'/>", "XTSE0080");
    fails(
        "<xsl:function name='f:f' as='xs:integer'/><xsl:template match='/'>{f:f()}</xsl:template>",
        "<r/>",
        "XTTE0780",
    );
    // Functions with a memory give the same nodes again.
    gives(
        "<xsl:function name='f:n' new-each-time='no'><xsl:param name='a'/><b/></xsl:function><xsl:function name='f:m' new-each-time='yes'><b/></xsl:function>\
         <xsl:template match='/'>{f:n(1) is f:n(1)} {f:n(1) is f:n(2)} {f:m() is f:m()}</xsl:template>",
        "<r/>",
        "true false false",
    );
}

#[test]
fn catching_errors() {
    yields(
        "<xsl:try>a<xsl:sequence select='1 div 0'/><xsl:catch errors='err:FOAR0001'>{$err:code}</xsl:catch></xsl:try>",
        "<r/>",
        "err:FOAR0001",
    );
    yields(
        "<xsl:try select='error(xs:QName(\"f:e\"), \"d\", 7)'><xsl:catch errors='f:x' select='0'/><xsl:catch errors='f:*'>{$err:description}{$err:value}</xsl:catch></xsl:try>",
        "<r/>",
        "d7",
    );
    refuses("<xsl:try select='1 div 0'><xsl:catch errors='*:X'/></xsl:try>", "<r/>", "FOAR0001");
    // The partial result is gone.
    yields("<a><xsl:try><b/><xsl:sequence select='1 div 0'/><xsl:catch/></xsl:try></a>", "<r/>", "<a/>");
    refuses("<xsl:try>x</xsl:try>", "<r/>", "XTSE0010");
    refuses("<xsl:try select='1'>x<xsl:catch/></xsl:try>", "<r/>", "XTSE3140");
    refuses("<xsl:try><xsl:catch select='1'>x</xsl:catch></xsl:try>", "<r/>", "XTSE3150");
    yields(
        "<xsl:try><xsl:try select='1 div 0'><xsl:catch select='error()'/></xsl:try><xsl:catch>{$err:code}{$err:line-number}</xsl:catch></xsl:try>",
        "<r/>",
        "err:FOER00001",
    );
}

#[test]
fn conditional_content() {
    let source = "<r><x/><x/></r>";
    yields("<a><xsl:on-empty>none</xsl:on-empty></a>", source, "<a>none</a>");
    yields(
        "<a><xsl:on-non-empty>head</xsl:on-non-empty><xsl:copy-of select='*/x'/><xsl:on-empty>none</xsl:on-empty></a>",
        source,
        "<a>head<x/><x/></a>",
    );
    yields("<a><xsl:on-non-empty>head</xsl:on-non-empty><xsl:copy-of select='*/y'/></a>", source, "<a/>");
    yields(
        "<xsl:where-populated><a/></xsl:where-populated><xsl:where-populated><a b='1'/><c><d/></c></xsl:where-populated>",
        source,
        "<c><d/></c>",
    );
    refuses("<a><xsl:on-empty/>x</a>", source, "XTSE0010");
}

#[test]
fn messages() {
    let sheet = common::compile("<xsl:template match='/'><xsl:message>a<b/></xsl:message><xsl:message select='1' error-code='f:c'/><xsl:assert test='0' select='2'/></xsl:template>").unwrap();
    let source = common::document("in.xml", "<r/>");
    let new = || nimloth_xslt::Transformation::new(&sheet).source(source.root());
    let outcome = new().assertions(true).run();
    assert_eq!(outcome.messages().len(), 3);
    assert_eq!(outcome.messages()[0].content().string_value(), "a");
    assert_eq!(outcome.messages()[1].code().unwrap().local_name(), "c");
    assert!(outcome.messages()[2].is_terminating() && !outcome.messages()[1].is_terminating());
    assert!(outcome.result().unwrap_err().is("XTMM9001"));
    assert!(new().run().into_result().is_ok());
    refuses("<xsl:message terminate='yes'/>", "<r/>", "XTMM9000");
    refuses("<xsl:message terminate='{1+2}'/>", "<r/>", "XTDE0030");
}

#[test]
fn evaluate() {
    refuses("<xsl:evaluate xpath='\"count(*)\"'/>", "<r/>", "XPDY0002");
    yields(
        "<xsl:evaluate xpath='\"$a + count(*)\"' context-item='.'><xsl:with-param name='a' select='1'/></xsl:evaluate>",
        "<r/>",
        "2",
    );
    yields("<xsl:evaluate xpath='\"$a\"' with-params='map { QName(\"\", \"a\"): 5 }' as='xs:integer?'/>", "<r/>", "5");
    refuses("<xsl:evaluate xpath='\"1 +\"'/>", "<r/>", "XTDE3160");
    refuses("<xsl:evaluate xpath='\"1\"' context-item='1, 2'/>", "<r/>", "XTTE3210");
    refuses("<xsl:evaluate xpath='\"f:hidden()\"'/>", "<r/>", "XTDE3160");
    let sheet = common::compile("<xsl:template match='/'><xsl:evaluate xpath='\"1\"'/></xsl:template>").unwrap();
    let source = common::document("in.xml", "<r/>");
    let outcome = nimloth_xslt::Transformation::new(&sheet).source(source.root()).allow_evaluate(false).run();
    assert!(outcome.into_result().unwrap_err().is("XTDE3175"));
}

#[test]
fn forwards_and_backwards() {
    let version = |v: &str, content: &str| format!("<xsl:for-each select='*' version='{v}'>{content}</xsl:for-each>");
    yields("<a xsl:version='9.0'><xsl:new><xsl:fallback>f</xsl:fallback></xsl:new></a>", "<r/>", "<a>f</a>");
    // Without a fallback the error is static, so also where nothing is evaluated.
    refuses("<a xsl:version='9.0'><xsl:new/></a>", "<r/>", "XTSE0010");
    refuses("<a xsl:version='9.0'><xsl:if test='false()'><xsl:new/></xsl:if></a>", "<r/>", "XTSE0010");
    refuses("<a xsl:version='3.0'><xsl:new><xsl:fallback/></xsl:new></a>", "<r/>", "XTSE0010");
    // Elements of XSLT 3.0 that are no instructions count as well.
    yields("<a xsl:version='9.0'><xsl:key><xsl:fallback>f</xsl:fallback></xsl:key></a>", "<r/>", "<a>f</a>");
    refuses("<a xsl:version='9.0'><xsl:key/></a>", "<r/>", "XTSE0010");
    yields("<a xsl:version='9.0'><xsl:new use-when='false()'/></a>", "<r/>", "<a/>");
    refuses(&version("x", ""), "<r/>", "XTSE0110");
    yields("<a xsl:version='1.0'><xsl:value-of select='1, 2'/></a>", "<r/>", "<a>1</a>");
    yields("<a xsl:version='1.0' b='{&quot;3&quot; + 1}'/>", "<r/>", "<a b=\"4\"/>");
    refuses("<a xsl:version='1.0'>{\"3\" + 1}</a>", "<r/>", "XPTY0004");
    refuses("<f:x xsl:extension-element-prefixes='f'/>", "<r/>", "XTDE1450");
    yields(
        "{element-available('xsl:if')}{element-available('xsl:new')}{function-available('f:x')}{function-available('abs')}",
        "<r/>",
        "truefalsefalsetrue",
    );
}

/// Names whose namespaces are those around the element are written without looking for
/// prefixes; everything else takes the long way.
#[test]
fn namespaces_of_nested_elements() {
    let source = "<a xmlns:p='urn:p' xmlns='urn:d'><p:b p:c='1'><d/></p:b></a>";
    let copy = "<xsl:mode on-no-match='shallow-copy'/>";
    gives(copy, source, "<a xmlns=\"urn:d\" xmlns:p=\"urn:p\"><p:b p:c=\"1\"><d/></p:b></a>");
    // Another namespace for a prefix, none any more, and the first one again.
    yields(
        "<p:a xmlns:p='urn:1'><p:b xmlns:p='urn:2'><p:c xmlns:p='urn:1'/></p:b><p:d/></p:a>",
        "<r/>",
        "<p:a xmlns:p=\"urn:1\"><p:b xmlns:p=\"urn:2\"><p:c xmlns:p=\"urn:1\"/></p:b><p:d/></p:a>",
    );
    yields(
        "<a xmlns='urn:1'><b xmlns=''><c/></b><d/></a>",
        "<r/>",
        "<a xmlns=\"urn:1\"><b xmlns=\"\"><c/></b><d/></a>",
    );
    // An attribute whose prefix means something else on its element, and one without prefix.
    yields(
        "<a xmlns:p='urn:1'><b><xsl:attribute name='p:x' namespace='urn:2'>1</xsl:attribute></b></a>",
        "<r/>",
        "<a xmlns:p=\"urn:1\"><b xmlns:p_0=\"urn:2\" p_0:x=\"1\"/></a>",
    );
    yields(
        "<a xmlns:p='urn:1'><b><xsl:attribute name='x' namespace='urn:1'>1</xsl:attribute></b></a>",
        "<r/>",
        "<a xmlns:p=\"urn:1\"><b p:x=\"1\"/></a>",
    );
    // Without `inherit-namespaces` the children do not have them.
    yields(
        "<a xmlns:p='urn:1' xsl:inherit-namespaces='no'><b p:x='1'/><c/></a>",
        "<r/>",
        "<a xmlns:p=\"urn:1\"><b p:x=\"1\"/><c/></a>",
    );
    // More namespaces than are searched one by one.
    let many: String = (0..20).map(|i| format!(" xmlns:n{i}='urn:{i}'")).collect();
    yields(
        &format!("<a{many}><n19:b n3:x='1'/></a>"),
        "<r/>",
        &format!("<a{}><n19:b n3:x=\"1\"/></a>", sorted_declarations(20)),
    );
}

fn sorted_declarations(count: usize) -> String {
    let mut names: Vec<(String, usize)> = (0..count).map(|i| (format!("n{i}"), i)).collect();
    names.sort();
    names.iter().map(|(name, i)| format!(" xmlns:{name}=\"urn:{i}\"")).collect()
}

#[test]
fn siblings_with_and_without_the_same_rule() {
    gives(
        "<xsl:template match='/r'><xsl:apply-templates select='*'><xsl:with-param name='t' select='7' tunnel='yes'/></xsl:apply-templates></xsl:template>\
         <xsl:template match='a'><xsl:param name='t' tunnel='yes'/>a{position()}{$t}<xsl:next-match/></xsl:template>\
         <xsl:template match='*' priority='-1'>*{position()}</xsl:template>",
        "<r><a/><a/><b/><a/></r>",
        "a17*1a27*2*3a47*4",
    );
}

#[test]
fn text_of_single_items() {
    let source = "<r a='1'>x<b>y</b><!--c-->z</r>";
    yields("<xsl:value-of select='r'/>|<xsl:value-of select='r/b'/>|<xsl:value-of select='r/@a'/>", source, "xyz|y|1");
    yields("<xsl:value-of select='r/comment()'/>|<xsl:value-of select='r/text()' separator=','/>", source, "c|xz");
    yields(
        "<xsl:value-of select='()'/>|<xsl:value-of select='1.50, true()' separator='-'/>|{r/text()[2]}",
        source,
        "|1.5-true|z",
    );
    yields("<e a='{r/b}{r/@a}-{1, 2}'/>", source, "<e a=\"y1-1 2\"/>");
}
