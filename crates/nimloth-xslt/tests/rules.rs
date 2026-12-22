//! Rules of XSLT 3.0 that say "must", with an example for each that a stylesheet can
//! show. The rules with an error code of their own are in `error_codes.rs` and
//! the other tests; those for streaming processors and for the documentation are left out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;

/// The section, the content of a template for `<a/>`, and the result, or the code of
/// the error after an exclamation mark.
type Rule = (&'static str, &'static str, &'static str);

const TEMPLATES: &[Rule] = &[
    ("2.2 booleans", "<xsl:value-of select='1' disable-output-escaping=' no '/>", "1"),
    ("2.2 booleans", "<xsl:value-of select='1' disable-output-escaping='0'/>", "1"),
    ("2.2 booleans", "<xsl:value-of select='1' disable-output-escaping='No'/>", "!XTSE0020"),
    ("2.14 what is not evaluated", "<xsl:if test='false()'><xsl:sequence select='1 div 0'/></xsl:if>", ""),
    ("2.14 what is not evaluated", "<xsl:if test='false()'><xsl:sequence select='1 + \"a\"'/></xsl:if>", ""),
    (
        "2.14 what is not evaluated",
        "<xsl:choose><xsl:when test='true()'>1</xsl:when><xsl:when test='error()'/></xsl:choose>",
        "1",
    ),
    ("3.1 no attributes of XSLT", "<a xsl:none='1'/>", "!XTSE0805"),
    ("3.1 no attributes of XSLT", "<xsl:value-of xsl:select='1'/>", "!XTSE0090"),
    ("3.2 extension attributes", "<xsl:value-of select='1' f:select='2'/>", "1"),
    ("5.1.2 namespace of the attribute", "<xsl:value-of select='1' xsl:xpath-default-namespace='x'/>", "!XTSE0090"),
    ("5.1.2 namespace of the attribute", "<a xpath-default-namespace='x'/>", "<a xpath-default-namespace=\"x\"/>"),
    ("5.1.3 reserved namespaces", "<xsl:variable name='xs:a' select='1'/>", "!XTSE0080"),
    ("5.1.3 reserved namespaces", "<a xml:none='1'/>", "<a xml:none=\"1\"/>"),
    ("5.6 curly brackets", "<a b='{{x}}{1}'/>", "<a b=\"{x}1\"/>"),
    ("5.6 curly brackets", "<a b='}'/>", "!XTSE0370"),
    ("5.6 curly brackets", "<a b='{1'/>", "!XTSE0350"),
    ("5.6 curly brackets", "a}b", "!XTSE0370"),
    ("5.6.2 expand-text", "<xsl:text expand-text='maybe'>{1}</xsl:text>", "!XTSE0020"),
    ("5.6.2 expand-text", "<xsl:text expand-text='0'>{1}</xsl:text>", "{1}"),
    (
        "5.7.3 namespaces of elements",
        "<xsl:element name='p:a' namespace='urn:a'><xsl:attribute name='p:b' namespace='urn:b'/></xsl:element>",
        "<p:a xmlns:p=\"urn:a\" xmlns:p_0=\"urn:b\" p_0:b=\"\"/>",
    ),
    ("5.7.3 the prefix xmlns", "<a><xsl:namespace name='xmlns' select='\"x\"'/></a>", "!XTDE0920"),
    ("5.7.3 the prefix xml", "<a><xsl:namespace name='xml' select='\"x\"'/></a>", "!XTDE0925"),
    (
        "5.7.3 the prefix xml",
        "<a><xsl:namespace name='x' select='\"http://www.w3.org/XML/1998/namespace\"'/></a>",
        "!XTDE0925",
    ),
    (
        "7.2 parameters",
        "<xsl:apply-templates><xsl:with-param name='p'/><xsl:with-param name='p'/></xsl:apply-templates>",
        "!XTSE0670",
    ),
    (
        "10.1.3 parameters",
        "<xsl:apply-templates><xsl:with-param name='p'/><xsl:with-param name='p' tunnel='yes'/></xsl:apply-templates>",
        "!XTSE0670",
    ),
    ("8.3 xsl:try", "<xsl:try select='1'>a<xsl:catch/></xsl:try>", "!XTSE3140"),
    ("8.3 xsl:try", "<xsl:try select='1'><xsl:catch/><xsl:fallback/></xsl:try>", "1"),
    ("8.3.1 rollback", "<xsl:try>a<b/><xsl:sequence select='error()'/><xsl:catch>c</xsl:catch></xsl:try>", "c"),
    ("8.4.2 xsl:on-empty", "<a><xsl:on-empty>1</xsl:on-empty><xsl:on-empty>2</xsl:on-empty></a>", "!XTSE0010"),
    ("8.4.2 xsl:on-empty", "<a><xsl:on-empty>1</xsl:on-empty><b/></a>", "!XTSE0010"),
    ("8.4.2 xsl:on-empty", "<a><xsl:on-empty>1</xsl:on-empty>b</a>", "!XTSE0010"),
    ("8.4.2 xsl:on-empty", "<a><xsl:on-empty>1</xsl:on-empty><xsl:fallback/></a>", "<a>1</a>"),
    ("9.1 select or content", "<xsl:variable name='v' select='1'>a</xsl:variable>", "!XTSE0620"),
    ("9.1 visibility", "<xsl:variable name='v' select='1' visibility='private'/>", "!XTSE0020"),
    ("9.6 static", "<xsl:variable name='v' select='1' static='yes'/>", "!XTSE0020"),
    ("9.6 static", "<xsl:variable name='v' select='1' static='no'/>{$v}", "1"),
    (
        "9.10 tunnel",
        "<xsl:iterate select='1'><xsl:param name='p' select='1'/><xsl:next-iteration><xsl:with-param name='p' tunnel='yes'/></xsl:next-iteration></xsl:iterate>",
        "!XTSE0020",
    ),
    (
        "9.10 tunnel",
        "<xsl:evaluate xpath='\"$p\"'><xsl:with-param name='p' select='1' tunnel='yes'/></xsl:evaluate>",
        "!XTSE0020",
    ),
    ("11.1.1 type and validation", "<a xsl:type='xs:string' xsl:validation='lax'/>", "!XTSE1505"),
    ("11.1.1 validation", "<a xsl:validation='none'/>", "!XTSE0020"),
    ("11.1.2 xml:id", "<a xml:id='  b  c '/>", "<a xml:id=\"b c\"/>"),
    (
        "11.1.2 xml:id",
        "<xsl:variable name='t'><a><xsl:attribute name='xml:id' select='\" b \"'/></a></xsl:variable>{count($t/id('b'))}",
        "1",
    ),
    ("11.3 select or content", "<a><xsl:attribute name='b' select='1'>c</xsl:attribute></a>", "!XTSE0840"),
    ("11.3 attributes first", "<a>b<xsl:attribute name='b'/></a>", "!XTDE0410"),
    ("11.7 no empty namespace", "<a><xsl:namespace name='p'/></a>", "!XTSE0910"),
    ("11.8 comments", "<xsl:comment>a--b---</xsl:comment>", "<!--a- -b- - - -->"),
    (
        "11.6 processing instructions",
        "<xsl:processing-instruction name='p'>a?>b</xsl:processing-instruction>",
        "<?p a? >b?>",
    ),
    ("11.10 select or content", "<xsl:sequence select='1'>a</xsl:sequence>", "!XTSE3185"),
    ("12.1 start-at", "<xsl:number value='1, 2' start-at='{\"-1 x\"}'/>", "!XTDE0030"),
    ("12.1 start-at", "<xsl:number value='1, 2' format='1.1' start-at='-1 5'/>", "-1.6"),
    ("12.1 start-at", "<xsl:number value='1, 2' start-at='{\"1 +5\"}'/>", "!XTDE0030"),
    ("12.1 start-at", "<xsl:number value='1, 2' start-at='+5'/>", "!XTSE0020"),
    ("12.4 unknown tokens", "<xsl:number value='5' format='\u{20ac}'/>", "\u{20ac}5\u{20ac}"),
    ("12.4 at least 1000", "<xsl:number value='1000' format='I'/> <xsl:number value='1000' format='a'/>", "Mall"),
    ("12.4 outside the range", "<xsl:number value='0' format='a'/><xsl:number value='0' format='I'/>", "00"),
    ("12.4 languages", "<xsl:number value='1' lang='{\"!\"}'/>", "!XTDE0030"),
    ("12.4 languages", "<xsl:number value='1' lang=''/>", "1"),
    ("12.4 grouping-size", "<xsl:number value='1' grouping-size='x' grouping-separator=','/>", "!XTDE0030"),
    ("12.4 grouping-size", "<xsl:number value='1000' grouping-size=' 3 ' grouping-separator=','/>", "1,000"),
    (
        "13.1.2 data-type",
        "<xsl:perform-sort select='2, 1'><xsl:sort data-type='{\"none\"}'/></xsl:perform-sort>",
        "!XTDE0030",
    ),
    ("13.1.3 lang", "<xsl:perform-sort select='2, 1'><xsl:sort lang='{\"!\"}'/></xsl:perform-sort>", "!XTDE0030"),
    (
        "13.1.3 case-order",
        "<xsl:perform-sort select='2, 1'><xsl:sort case-order='{\"none\"}'/></xsl:perform-sort>",
        "!XTDE0030",
    ),
    (
        "13.1.3 codepoints",
        "<xsl:perform-sort select='\"a\", \"B\"'><xsl:sort collation='http://www.w3.org/2005/xpath-functions/collation/codepoint'/></xsl:perform-sort>",
        "B a",
    ),
    (
        "13.4 no fallback",
        "<xsl:perform-sort select='2, 1'><xsl:sort collation='http://www.w3.org/2013/collation/UCA?lang=xx;fallback=no'/></xsl:perform-sort>",
        "!XTDE1035",
    ),
    (
        "13.4 fallback",
        "<xsl:perform-sort select='2, 1'><xsl:sort collation='http://www.w3.org/2013/collation/UCA?lang=xx'/></xsl:perform-sort>",
        "1 2",
    ),
    ("14.1 one key", "<xsl:for-each-group select='1' group-adjacent='()'/>", "!XTTE1100"),
    ("14.1 one key", "<xsl:for-each-group select='1' group-adjacent='()' composite='yes'>a</xsl:for-each-group>", "a"),
    ("14.1 one attribute", "<xsl:for-each-group select='1'/>", "!XTSE1080"),
    ("17.1 xsl:analyze-string", "<xsl:analyze-string select='\"a\"' regex='a'/>", "!XTSE1130"),
    (
        "17.1 xsl:analyze-string",
        "<xsl:analyze-string select='\"a\"' regex='a'><xsl:non-matching-substring/><xsl:matching-substring/></xsl:analyze-string>",
        "!XTSE0010",
    ),
    (
        "17 regular expressions",
        "<xsl:analyze-string select='\"a\"' regex='('><xsl:matching-substring/></xsl:analyze-string>",
        "!XTDE1140",
    ),
    (
        "17 regular expressions",
        "<xsl:analyze-string select='\"a\"' regex='a' flags='?'><xsl:matching-substring/></xsl:analyze-string>",
        "!XTDE1145",
    ),
    ("18.1 href", "<xsl:source-document href='%zz'/>", "!FODC0005"),
    ("18.1.1 type and validation", "<xsl:source-document href='a' type='xs:string' validation='lax'/>", "!XTSE1505"),
    ("20.1 type of the references", "<xsl:sequence select='document(1)'/>", "!XPTY0004"),
    ("20.4.4 unknown properties", "[{system-property('xsl:none')}]", "[]"),
    ("20.4.4 names", "{system-property('a b')}", "!XTDE1390"),
    (
        "20.4.4 properties",
        "<xsl:value-of select=\"('version', 'vendor', 'vendor-url', 'product-name', 'product-version', 'is-schema-aware', 'supports-serialization', 'supports-backwards-compatibility', 'supports-namespace-axis', 'supports-streaming', 'supports-dynamic-evaluation', 'supports-higher-order-functions', 'xpath-version', 'xsd-version') ! (system-property('xsl:' || .) != '')\"/>",
        "true true true true true true true true true true true true true true",
    ),
    (
        "27 features",
        "<xsl:value-of select=\"('supports-streaming', 'supports-dynamic-evaluation', 'supports-serialization', 'supports-higher-order-functions') ! system-property('xsl:' || .), element-available('xsl:evaluate')\"/>",
        "no yes yes yes true",
    ),
    ("21.3 maps", "<xsl:map><xsl:sequence select='1'/></xsl:map>", "!XTTE3375"),
    ("21.3 maps", "<xsl:map select='map{}'/>", "!XTSE0090"),
    (
        "22.3 options",
        "<xsl:copy-of select=\"json-to-xml('1', map{'none': 1})\"/>",
        "<number xmlns=\"http://www.w3.org/2005/xpath-functions\">1</number>",
    ),
    ("22.3 options", "<xsl:copy-of select=\"json-to-xml('1', map{'liberal': 1})\"/>", "!XPTY0004"),
    ("22.3 grammar", "<xsl:copy-of select=\"json-to-xml('[1,]')\"/>", "!FOJS0001"),
    (
        "22.3 escaped",
        "<xsl:copy-of select=\"json-to-xml('{&quot;\\\\&quot;: &quot;\\\\&quot;}', map{'escape': true()})\"/>",
        "<map xmlns=\"http://www.w3.org/2005/xpath-functions\"><string key=\"\\\\\" escaped-key=\"true\" escaped=\"true\">\\\\</string></map>",
    ),
    (
        "22.4 keys",
        "<xsl:variable name='m'><map xmlns='http://www.w3.org/2005/xpath-functions'><null key='a'/><null key='\\u0061' escaped-key='true'/></map></xsl:variable>{xml-to-json($m)}",
        "!FOJS0006",
    ),
    ("23.1 terminate", "<xsl:message terminate='yes'/>", "!XTMM9000"),
    ("23.2 assertions are not enabled", "<xsl:assert test='false()'/>", ""),
    ("23.2 the host enables assertions", "<xsl:if test='false()'><xsl:assert test='error()'/></xsl:if>", ""),
    ("24.1 names", "{function-available('a b')}", "!XTDE1400"),
    ("24.1.4 names", "{type-available('a b')}", "!XTDE1428"),
    ("24.2.2 names", "{element-available('a b')}", "!XTDE1440"),
    (
        "24.2.2 unknown instructions",
        "<f:x xsl:extension-element-prefixes='f'><xsl:fallback>1</xsl:fallback><xsl:fallback>2</xsl:fallback></f:x>",
        "12",
    ),
    ("24.2.2 unknown instructions", "<xsl:if test='false()'><f:x xsl:extension-element-prefixes='f'/></xsl:if>", ""),
    ("25.1 href", "<xsl:result-document href='%zz'/>", "!FODC0005"),
    ("25.1 method", "<xsl:result-document method='{\"none\"}'/>", "!XTSE1570"),
    ("25.4 type or validation", "<xsl:copy-of select='.' type='xs:string' validation='lax'/>", "!XTSE1505"),
    ("27.7 grammar of XPath 3.1", "{map{'a': [1, 2]}?a?2 => string()}", "2"),
    (
        "15.2 merging",
        "<xsl:merge><xsl:merge-source name='a' select='1, 3'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='2, 3'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "123",
    ),
    (
        "15.3 sources",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTSE3190",
    ),
    (
        "15.4 not sorted",
        "<xsl:merge><xsl:merge-source name='a' select='2, 1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='2, 1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTDE2220",
    ),
    (
        "15.4 keys alike",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.' order='descending'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTDE2210",
    ),
    (
        "15.4 keys alike",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.' order='{\"ascending\"}'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTDE2210",
    ),
    (
        "15.4 keys alike",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.' data-type='number'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTDE2210",
    ),
    (
        "15.4 as many keys",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTSE2200",
    ),
    (
        "15.3 one attribute",
        "<xsl:merge><xsl:merge-source name='a' for-each-item='1' for-each-source='\"a\"' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}</xsl:merge-action></xsl:merge>",
        "!XTSE3195",
    ),
    (
        "15.6 one xsl:merge-action",
        "<xsl:merge><xsl:merge-source name='a' select='1'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source name='b' select='1'><xsl:merge-key select='.'/></xsl:merge-source> </xsl:merge>",
        "!XTSE0010",
    ),
    (
        "5.8 the base URI",
        "<a xml:base='b/'><xsl:value-of select='static-base-uri()'/></a>",
        "<a xml:base=\"b/\">http://example.com/b/</a>",
    ),
    ("12.4 several numbers", "<xsl:number value='1, 2, 3' format='(A.1)'/>", "(A.2.3)"),
    ("8.5 numbers of xsl:try", "<xsl:try select='1'/>", "!XTSE0010"),
    ("19.10 no streaming here", "<xsl:fork><xsl:sequence select='1'/><xsl:sequence select='2'/></xsl:fork>", "1 2"),
];

const DECLARATIONS: &[Rule] = &[
    ("3.7 no text", "text", "!XTSE0120"),
    ("3.7.3 other elements", "<f:data a='{'><xsl:none/></f:data><xsl:template match='/'>1</xsl:template>", "1"),
    ("3.7.3 other elements", "<data/>", "!XTSE0130"),
    ("3.13.2 shadow attributes", "<xsl:variable name='v' select='1'/><xsl:template _name='{$v}'/>", "!XPST0008"),
    ("5.1.3 reserved namespaces", "<xsl:function name='fn:a'/>", "!XTSE0080"),
    ("5.4 one character", "<xsl:decimal-format digit='ab'/>", "!XTSE0020"),
    ("5.4 one character", "<xsl:decimal-format digit=''/>", "!XTSE0020"),
    ("6.1 match or name", "<xsl:template/>", "!XTSE0500"),
    ("6.1 no match", "<xsl:template name='a' mode='b'/>", "!XTSE0500"),
    ("6.1 no match", "<xsl:template name='a' priority='1'/>", "!XTSE0500"),
    ("6.1 no name", "<xsl:template match='a' visibility='public'/>", "!XTSE0500"),
    ("6.6.1 the unnamed mode", "<xsl:mode visibility='public'/>", "!XTSE0020"),
    ("6.6.1 the unnamed mode", "<xsl:mode visibility='private'/><xsl:template match='/'>1</xsl:template>", "1"),
    ("6.6.2 modes", "<xsl:template match='a' mode=''/>", "!XTSE0550"),
    ("6.6.2 modes", "<xsl:template match='a' mode='#all b'/>", "!XTSE0550"),
    ("6.6.2 modes", "<xsl:template match='a' mode='b b'/>", "!XTSE0550"),
    ("6.6.2 modes", "<xsl:template match='/'><xsl:apply-templates mode='a b'/></xsl:template>", "!XTSE0020"),
    ("6.7.6 on-no-match", "<xsl:mode on-no-match='fail'/>", "!XTDE0555"),
    (
        "9.2 parameters of functions",
        "<xsl:function name='f:a'><xsl:param name='b' select='1'/></xsl:function>",
        "!XTSE0760",
    ),
    (
        "9.2 parameters of functions",
        "<xsl:function name='f:a'><xsl:param name='b'>1</xsl:param></xsl:function>",
        "!XTSE0760",
    ),
    (
        "9.2 parameters of functions",
        "<xsl:function name='f:a'><xsl:param name='b' tunnel='yes'/></xsl:function>",
        "!XTSE0020",
    ),
    (
        "9.2 parameters of functions",
        "<xsl:function name='f:a'><xsl:param name='b' required='no'/></xsl:function>",
        "!XTSE0020",
    ),
    ("9.2 parameters of stylesheets", "<xsl:param name='a' tunnel='yes'/>", "!XTSE0020"),
    ("9.2.2 mandatory", "<xsl:param name='a' required='yes' select='1'/>", "!XTSE0010"),
    (
        "9.2.2 mandatory",
        "<xsl:template name='a'><xsl:param name='b' required='yes'>1</xsl:param></xsl:template>",
        "!XTSE0010",
    ),
    ("9.6 static", "<xsl:variable name='a' static='yes' select='1' visibility='public'/>", "!XTSE0020"),
    ("9.6 static", "<xsl:variable name='a' static='yes'/>", "!XTSE0010"),
    ("9.6 static", "<xsl:param name='a' static='yes' select='1'>b</xsl:param>", "!XTSE0620"),
    (
        "9.11 dependencies",
        "<xsl:variable name='a' select='$b + 1'/><xsl:variable name='b' select='1'/><xsl:template match='/'>{$a}</xsl:template>",
        "2",
    ),
    (
        "9.11 dependencies",
        "<xsl:variable name='a' select='$b'/><xsl:variable name='b' select='$a'/><xsl:template match='/'>{$a}</xsl:template>",
        "!XTDE0640",
    ),
    (
        "10.1.1 context items",
        "<xsl:template match='/' name='a'><xsl:context-item use='absent' as='item()'/></xsl:template>",
        "!XTSE3088",
    ),
    (
        "10.1.3 parameters",
        "<xsl:template name='a'><xsl:param name='b'/><xsl:param name='b' tunnel='yes'/></xsl:template>",
        "!XTSE0580",
    ),
    (
        "10.2.3 streamable",
        "<xsl:attribute-set name='a' streamable='yes' use-attribute-sets='b'/><xsl:attribute-set name='b'/>",
        "!XTSE0730",
    ),
    (
        "10.3.4 two names of one attribute",
        "<xsl:function name='f:a' override='yes' override-extension-function='no'/>",
        "!XTSE0020",
    ),
    (
        "10.3.4 two names of one attribute",
        "<xsl:function name='f:a' override='yes' override-extension-function='1'/><xsl:template match='/'>1</xsl:template>",
        "1",
    ),
    (
        "18.2.1 select or content",
        "<xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='a' select='1'>b</xsl:accumulator-rule></xsl:accumulator>",
        "!XTSE0010",
    ),
    ("18.2.2 names", "<xsl:mode use-accumulators='#all a'/>", "!XTSE3300"),
    ("18.2.2 names", "<xsl:mode use-accumulators='a'/>", "!XTSE3300"),
    (
        "20.2.1 composite",
        "<xsl:key name='a' match='a' use='1' composite='yes'/><xsl:key name='a' match='a' use='1'/>",
        "!XTSE1222",
    ),
    (
        "22.1 schema for JSON",
        "<xsl:import-schema namespace='http://www.w3.org/2005/xpath-functions'/>\
         <xsl:template match='/'>{json-to-xml('1', map{'validate': true()})/* instance of element(fn:number, fn:numberType)}</xsl:template>",
        "true",
    ),
    ("26 method", "<xsl:output method='none'/>", "!XTSE1570"),
    ("26 method", "<xsl:output method='f:none'/>", "!NMLT0002"),
    ("26 doctype-public", "<xsl:output doctype-public='{'/>", "!SEPM0016"),
    ("26 top level", "<xsl:template match='/'><xsl:output/></xsl:template>", "!XTSE0010"),
    (
        "18.2.3 accumulators",
        "<xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='a' select='$value + 1'/></xsl:accumulator><xsl:mode use-accumulators='a'/><xsl:template match='a'>{accumulator-before('a')}</xsl:template>",
        "1",
    ),
    (
        "18.2.3 accumulators",
        "<xsl:accumulator name='a' initial-value='0' as='xs:string'><xsl:accumulator-rule match='a' select='1'/></xsl:accumulator><xsl:mode use-accumulators='a'/><xsl:template match='a'>{accumulator-before('a')}</xsl:template>",
        "!XPTY0004",
    ),
    (
        "18.2.1 one at a precedence",
        "<xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='a' select='1'/></xsl:accumulator><xsl:accumulator name='a' initial-value='0'><xsl:accumulator-rule match='a' select='1'/></xsl:accumulator>",
        "!XTSE3350",
    ),
    ("18.2.3 accumulators", "<xsl:template match='/'>{accumulator-before('none')}</xsl:template>", "!XTDE3340"),
];

/// Stylesheets that are not made by [`common::sheet`].
const STYLESHEETS: &[Rule] = &[
    ("3.7 version", "<xsl:stylesheet XSL version='three'/>", "!XTSE0110"),
    (
        "3.7 version",
        "<xsl:stylesheet XSL version=' 3.0 '><xsl:template match='/'>1</xsl:template></xsl:stylesheet>",
        "1",
    ),
    ("3.7.2 default-mode", "<xsl:stylesheet XSL version='3.0' default-mode='#default'/>", "!XTSE0020"),
    // The name must be an absolute URI, but the suite has a test with another one.
    ("3.5 name", "<xsl:package XSL version='3.0' name='a'/>", ""),
    (
        "3.5.4.1 declared modes",
        "<xsl:package XSL version='3.0'><xsl:template match='/' mode='a'/></xsl:package>",
        "!XTSE3085",
    ),
    ("3.8 version", "<a XSL xsl:version='three'/>", "!XTSE0110"),
    ("3.8 version", "<a XSL/>", "!XTSE0150"),
    ("3.8 simplified", "<a XSL xsl:version='3.0'><xsl:value-of select='1'/></a>", "<a>1</a>"),
    (
        "3.10 other declarations",
        "<xsl:stylesheet XSL version='4.0'><xsl:new><xsl:none a='{'/></xsl:new><xsl:template match='/'>1</xsl:template></xsl:stylesheet>",
        "1",
    ),
    (
        "3.10 other attributes",
        "<xsl:stylesheet XSL version='4.0' new='1'><xsl:template match='/' new='1'><xsl:value-of select='1' new='1'/></xsl:template></xsl:stylesheet>",
        "1",
    ),
];

#[test]
fn every_rule() {
    let head = "xmlns:xsl='http://www.w3.org/1999/XSL/Transform' exclude-result-prefixes='#all'";
    let transform = |text: &str| {
        let sheet = nimloth_xslt::Stylesheet::builder().compile(&common::document("main.xsl", text).root())?;
        let source = common::document("in.xml", "<a/>");
        let result = nimloth_xslt::Transformation::new(&sheet).source(source.root()).run().into_result()?;
        Ok(result.principal().serialize()?.replace("<?xml version=\"1.0\" encoding=\"UTF-8\"?>", ""))
    };
    let mut wrong = Vec::new();
    let mut check = |rule: &Rule, found: nimloth_xdm::Result<String>| {
        let (section, text, expected) = rule;
        let as_expected = match (&found, expected.strip_prefix('!')) {
            (Ok(found), None) => found == expected,
            (Err(e), Some(code)) => e.code().local_name() == code,
            _ => false,
        };
        if !as_expected {
            let found = found.unwrap_or_else(|e| e.to_string());
            wrong.push(format!("§{section}: {text}\n  expected: {expected}\n  found:    {found}"));
        }
    };
    for rule in TEMPLATES {
        check(rule, run(&format!("<xsl:template match='/'>{}</xsl:template>", rule.1), "<a/>"));
    }
    for rule in DECLARATIONS {
        check(rule, run(rule.1, "<a/>"));
    }
    for rule in STYLESHEETS {
        let head = if rule.1.contains("xsl:version") || rule.1 == "<a XSL/>" {
            &head[..head.find(" ex").unwrap()]
        } else {
            head
        };
        check(rule, transform(&rule.1.replace("XSL", head)));
    }
    assert!(wrong.is_empty(), "{} rules:\n{}", wrong.len(), wrong.join("\n"));
}

/// Patterns of names and kinds have a short way. A predicate that is always true takes
/// the long one, which has to find the same.
#[test]
fn simple_patterns() {
    let source =
        "<r a='1'><!--c--><o><i s='2'>t</i><i/><p:o xmlns:p='urn:f'><i/></p:o></o><i/><?q x?><o>u<r><o/></r></o></r>";
    let patterns = [
        "r",
        "o",
        "i",
        "f:o",
        "*",
        "f:*",
        "*:o",
        "@*",
        "@a",
        "@s",
        "node()",
        "text()",
        "comment()",
        "processing-instruction()",
        "processing-instruction(q)",
        "element()",
        "element(i)",
        "attribute(s)",
        "document-node()",
        "/",
        "/r",
        "/*",
        "/i",
        "/@a",
        "o/i",
        "r/o/i",
        "/r/o/i",
        "o/@s",
        "i/@s",
        "*/*/*",
        "r/o/r/o",
        "@*|node()",
        "o|i/@s|/r",
        "(o|r)/i",
        "(/|r)/o",
        "/node()",
        "/comment()",
        "o/text()",
        "o/node()|/r/@a",
        "i/text()",
        "self::o/i",
        "o//i",
        "//i",
        "o/descendant::i",
        "child-or-top::i/@s",
    ];
    let visit = |pattern: &str| {
        run(
            &format!(
                "<xsl:mode name='m' on-no-match='deep-skip'/><xsl:template match='{pattern}' mode='m'>Y</xsl:template>
                 <xsl:template match='/'><xsl:variable name='e' as='element()*'><i s='3'><o><i/></o></i><r><i/></r></xsl:variable>
                 <xsl:variable name='a' as='attribute()*'><xsl:attribute name='s'/></xsl:variable>
                 <xsl:for-each select='/, //node(), //@*, $e//(.|node()|@*), $a'><xsl:variable name='n' as='item()*'>
                 <xsl:apply-templates select='.' mode='m'/></xsl:variable>{{if (exists($n)) then 1 else 0}}</xsl:for-each></xsl:template>"
            ),
            source,
        )
    };
    assert!(visit("(document-node())").unwrap().contains('1'));
    let mut found = 0;
    for pattern in patterns {
        // Other axes are not allowed in patterns.
        let Ok(short) = visit(pattern) else { continue };
        let long = visit(&format!("({pattern})[true()]")).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        assert_eq!(short, long, "{pattern}");
        found += usize::from(short.contains('1'));
    }
    assert!(found > 35, "{found}");
}

#[test]
fn rules_without_content() {
    // They have no result, but their parameters and types count.
    let source = "<r><a/><b/><a>t</a><c/></r>";
    let rest = "<xsl:template match='c'>c</xsl:template>";
    assert_eq!(run(&format!("<xsl:template match='a|b'/>{rest}"), source).unwrap(), "c");
    let required = "<xsl:template match='a'><xsl:param name='p' required='yes'/></xsl:template>";
    assert!(run(required, source).unwrap_err().is("XTDE0700"));
    assert!(run("<xsl:template match='a' as='item()'/>", source).unwrap_err().is("XTTE0505"));
    let typed = "<xsl:template match='a'><xsl:context-item as='element(x)' use='required'/></xsl:template>";
    assert!(run(typed, source).unwrap_err().is("XTTE0590"));
}

#[test]
fn many_names() {
    // More names than are remembered, in two modes and with names that no rule has.
    let names: Vec<String> = (0..300).map(|i| format!("n{i}")).collect();
    let mut rules = String::from(
        "<xsl:template match='/'><xsl:apply-templates select='r/*'/>|<xsl:apply-templates select='r/*' mode='m'/></xsl:template>",
    );
    for (i, name) in names.iter().enumerate().filter(|(i, _)| i % 3 != 0) {
        rules += &format!(
            "<xsl:template match='{name}'>{i},</xsl:template><xsl:template match='{name}' mode='m'>m{i},</xsl:template>"
        );
    }
    let content: String = names.iter().chain(&names).map(|n| format!("<{n}/>")).collect();
    let expected = |start: &str| -> String {
        (0..600).map(|i| i % 300).filter(|i| i % 3 != 0).map(|i| format!("{start}{i},")).collect()
    };
    let result = run(&rules, &format!("<r>{content}</r>")).unwrap();
    assert_eq!(result, format!("{}|{}", expected(""), expected("m")));
}
