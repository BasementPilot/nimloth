//! Large inputs: positions in patterns, recursion over sequences, counting of siblings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{compile, document};
use nimloth_functions::EvaluationLimits;
use nimloth_xdm::Result;
use nimloth_xslt::Transformation;

fn transform(declarations: &str, source: &str, max_steps: u64) -> Result<String> {
    let stylesheet = compile(declarations)?;
    let limits = EvaluationLimits::default().max_steps(max_steps);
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

/// The conditions of rules, which have an index, and the same behind `not(not())`, which have none.
fn same_rules(version: &str, pattern: &str, conditions: &[&str], source: &str) -> String {
    let rules = |hidden: bool| {
        let rules: String = conditions
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let condition = if hidden { format!("not(not({c}))") } else { (*c).to_owned() };
                let pattern = pattern.replace('C', &condition);
                format!("<xsl:template match=\"{pattern}\" priority='{}'>{i} <xsl:next-match/></xsl:template>", i % 3)
            })
            .collect();
        format!(
            "<xsl:template match='/' version='{version}'><xsl:apply-templates select='//* | //@* | //text()'/></xsl:template>
             <xsl:template match='node() | @*' priority='-5'>,</xsl:template>{}",
            rules.replace("<xsl:template ", &format!("<xsl:template version='{version}' expand-text='yes' "))
        )
    };
    let found = transform(&rules(false), source, u64::MAX).unwrap_or_else(|e| e.code().local_name().to_owned());
    let plain = transform(&rules(true), source, u64::MAX).unwrap_or_else(|e| e.code().local_name().to_owned());
    assert_eq!(found, plain, "{version} {pattern}");
    found
}

#[test]
fn rules_by_their_conditions() {
    let source = "<r n='5'><a i='5' n='1'><c>x</c></a><a i='5.0' n='2'/><a i='x'><c>5</c><c>7</c></a><b i='X'/><a i=' 5 '/>\
        <a i='-0' n='NaN'/><b i='0'><a i=''/></b><c>x</c><a/><a i='9007199254740992'/></r>";
    let conditions = [
        "@i = '5'",
        "@i = 5",
        "5 = @i",
        "@i eq '5'",
        "@i = 5.0",
        "@i = 0",
        "@i = -0e0",
        "@i = ''",
        "@i = 'x'",
        "@i = 'X'",
        "@i = ('x', 5)",
        "@i = '5' or @i = 'x'",
        "@i = 'x' and @n",
        "@i = '5' and @n = 1",
        "@i = 9007199254740993",
        "@n",
        "@i",
        "c",
        "@zz",
        "exists(@n)",
        "boolean(c)",
        "exists(boolean(@zz))",
        "exists(@i = 'no')",
        "not(@n)",
        "@n = 1",
        "@n = 2",
        "@n = 3",
        "@n = number('NaN')",
        "@n != 1",
        "c = 'x'",
        "c = 5",
        "c = 7",
        "c = '7'",
        "c/text() = 'x'",
        "name() = 'a'",
        "name() = 'b'",
        "local-name() = 'c'",
        "local-name(.) = 'i'",
        "name(..) = 'r'",
        ". = 'x'",
        ". = '5'",
        "self::a/@i = 'x'",
        "@i = ../@n",
        "@i = true()",
        "@i &lt; 5",
        "@i = ()",
        "1 = 1",
        "@i = 'x' or 1 = 1",
    ];
    for version in ["3.0", "1.0"] {
        for pattern in [
            "a[C]",
            "*[C]",
            "@*[C]",
            "text()[C]",
            "r/a[C]",
            "a[C][1]",
            "a[2][C]",
            "a[C]/c",
            "(a|b)[C]",
            "a[C] | b[C]",
            ".[C]",
            "node()[C]",
        ] {
            same_rules(version, pattern, &conditions, source);
        }
    }
    let named = ["@i = '5'", "@i = 5", "@i = 'x'", "@i = 7", "@i = '7'"];
    assert_eq!(
        same_rules("3.0", "a[C]", &named, "<r><a i='5'/><a i='5.0'/><a i='7'/><a/><a i='x'/></r>"),
        ",1 0 ,,1 ,,4 3 ,,,2 ,,"
    );
}

#[test]
fn rules_with_another_collation() {
    let rules: String = ["x", "y", "z", "w", "v"].iter().map(|v| format!("<xsl:template match=\"a[@i = '{v}']\" default-collation='http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'>{v}</xsl:template>")).collect();
    assert_eq!(transform(&rules, "<r><a i='X'/><a i='y'/><a i='q'/></r>", u64::MAX).unwrap(), "xy");
}

#[test]
fn work_does_not_grow_with_the_rules() {
    let source =
        format!("<r>{}</r>", (0..2_000).map(|i| format!("<a i='{}' n{}='1'/>", i % 300, i % 300)).collect::<String>());
    for pattern in
        ["a[@i = N]", "a[@i = 'N']", "a[@nN]", "*[@nN]", "a[name() = 'a' and @i = 'N']", "a[@i = 'N' or @i = 'xN']"]
    {
        let rules: String = (0..300)
            .map(|i| {
                format!(
                    "<xsl:template match=\"{}\"><xsl:if test=\"@i = 7\">{i} </xsl:if></xsl:template>",
                    pattern.replace('N', &i.to_string())
                )
            })
            .collect();
        let found = transform(&rules, &source, 100_000).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        assert_eq!(found, "7 ".repeat(7), "{pattern}");
    }
}
