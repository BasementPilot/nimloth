//! Large inputs: positions in patterns, recursion over sequences, counting of siblings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{compile, document};
use nimloth_functions::EvaluationLimits;
use nimloth_xdm::Result;
use nimloth_xslt::Transformation;

fn transform(declarations: &str, source: &str, max_steps: u64) -> Result<String> {
    let stylesheet = compile(declarations)?;
    let limits = EvaluationLimits { max_steps, ..EvaluationLimits::default() };
    let source = document("in.xml", source);
    Transformation::new(&stylesheet).limits(limits).source(source.root()).run().into_result()?.principal().serialize()
}

const SOURCE: &str = "<r><a/><b/><a/><g><a/><a/><b/></g><a/><b/><a k='1' l='2' m='3'/></r>";

/// The positions, among all elements, of those that a pattern matches.
fn matched(pattern: &str) -> String {
    let rules = format!(
        "<xsl:template match='/'><xsl:apply-templates select='//*'/></xsl:template>
         <xsl:template match='{pattern}' priority='2'>{{position()}} </xsl:template><xsl:template match='*'/>"
    );
    transform(&rules, SOURCE, u64::MAX).unwrap().trim().to_owned()
}

#[test]
fn positions_in_patterns() {
    // 1 r, 2 a, 3 b, 4 a, 5 g, 6 a, 7 a, 8 b, 9 a, 10 b, 11 a
    for (pattern, expected) in [
        ("a[1]", "2 6"),
        ("a[2]", "4 7"),
        ("a[last()]", "7 11"),
        ("a[position() mod 2 = 1]", "2 6 9"),
        ("*[3]", "4 8"),
        ("a[9]", ""),
        ("a[0]", ""),
        ("a[1.5]", ""),
        ("a[position() > 1][1]", "4 7"),
        ("a[position() > 1][@k]", "11"),
        ("a[@k][1]", "11"),
        ("a[1][@k]", ""),
        ("a[4][@k][@l = 2]", "11"),
        ("a[position() > 1][last()]", "7 11"),
        ("g/a[2]", "7"),
        ("r//a[3]", "9"),
        ("(//a)[3]", "6"),
        ("descendant::a[3]", "6"),
        ("a[2] | b[2]", "4 7 10"),
        ("/*[1]", "1"),
    ] {
        assert_eq!(matched(pattern), expected, "{pattern}");
    }
    let attributes = "<xsl:template match='/'><xsl:apply-templates select='//@*'/></xsl:template>
        <xsl:template match='@*[2]'>{name()}</xsl:template><xsl:template match='@*'/>";
    assert_eq!(transform(attributes, SOURCE, u64::MAX).unwrap(), "l");
    // An error in a predicate means that the node does not match.
    assert_eq!(matched("a[1 + error()]"), "");
}

#[test]
fn positions_belong_to_one_tree() {
    let rules = "<xsl:template match='/'><xsl:for-each select='1 to 12'>
           <xsl:variable name='t'><xsl:for-each select='1 to .'><a/></xsl:for-each></xsl:variable>
           <xsl:apply-templates select='$t/a'/>,</xsl:for-each></xsl:template>
         <xsl:template match='a[last()]'>{position()}</xsl:template><xsl:template match='a'/>";
    let found = transform(rules, "<r/>", u64::MAX).unwrap();
    assert_eq!(found.split_whitespace().collect::<String>(), "1,2,3,4,5,6,7,8,9,10,11,12,");
}

#[test]
fn work_grows_with_the_input() {
    // The calls that are in each other need a large stack, which programs in WebAssembly do not have.
    let last = if cfg!(target_family = "wasm") { 200 } else { 4_000 };
    let source = format!("<r>{}</r>", (1..=4_000).map(|i| format!("<a i='{i}'/>")).collect::<String>());
    for (rules, end) in [
        ("<xsl:template match='a[3]'>x</xsl:template><xsl:template match='a[last()]'>y</xsl:template>", "xy"),
        ("<xsl:template match='a[position() mod 2000 = 0]'>x</xsl:template>", "xx"),
        (
            "<xsl:template match='a[last()]'>{count(preceding-sibling::a)}</xsl:template><xsl:template match='a'><xsl:if test='count(preceding-sibling::a) = 7'>x</xsl:if></xsl:template>",
            "x3999",
        ),
        ("<xsl:template match='a'><xsl:if test='../a[@i = current()/@i + 1]/@i = 9'>x</xsl:if></xsl:template>", "x"),
        (
            "<xsl:function name='f:t'><xsl:param name='s'/><xsl:param name='n'/>
            <xsl:sequence select='if (empty($s)) then $n else f:t(tail($s), $n + 1)'/></xsl:function>
          <xsl:template match='/'>{f:t(//a[@i le LAST], 0)}</xsl:template>",
            "LAST",
        ),
        (
            "<xsl:template name='t'><xsl:param name='s'/><xsl:param name='n'/><xsl:choose>
            <xsl:when test='$s'><xsl:call-template name='t'><xsl:with-param name='s' select='$s[position() gt 1]'/>
              <xsl:with-param name='n' select='$n + 1'/></xsl:call-template></xsl:when>
            <xsl:otherwise>{$n}</xsl:otherwise></xsl:choose></xsl:template>
          <xsl:template match='/'><xsl:call-template name='t'><xsl:with-param name='s' select='//a[@i le LAST]'/>
            <xsl:with-param name='n' select='0'/></xsl:call-template></xsl:template>",
            "LAST",
        ),
    ] {
        let (rules, end) =
            (rules.replace("[@i le LAST]", &format!("[@i &lt;= {last}]")), end.replace("LAST", &last.to_string()));
        assert_eq!(transform(&rules, &source, 2_000_000).unwrap_or_else(|e| panic!("{rules}: {e}")), end, "{rules}");
    }
}
