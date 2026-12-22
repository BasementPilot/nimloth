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

/// All results for the children of one node are needed again and again, however many there are.
#[test]
fn many_positions_for_many_children() {
    const RULES: usize = 14;
    let source = format!("<r>{}</r>", (0..42_000).map(|i| format!("<n{}/>", i % RULES)).collect::<String>());
    let rules: String =
        (0..RULES).map(|i| format!("<xsl:template match='n{i}[position() mod 3000 = 1]'>x</xsl:template>")).collect();
    assert_eq!(transform(&rules, &source, 5_000_000).unwrap(), "x".repeat(RULES));
}

/// Patterns match what they select as expressions, also if paths start at the root in parentheses.
#[test]
fn rooted_paths_inside_patterns() {
    let source = "<a x='1'><b>1<c>2</c></b><c xml:id='i1'>3</c><z><y/><c/></z></a>";
    let patterns = [
        "x/(zz | //c)",
        "z/(zz | //c)",
        "zz/(b | /a)",
        "z/(b | /a)",
        "zz//(q | //c)",
        "a//(q | //c)",
        "a/(//b)",
        "zz/(//b)",
        "y/(/a)",
        "y/(/)",
        "zz/(/)",
        "@x/(//c)",
        "@zz/(//c)",
        "b/(id('i1'))",
        "zz/(id('i1'))",
        "y/(//c)[1]",
        "y/(//c)[2]",
        "zz/(//c)[1]",
        "y/((//c)[1] | b)",
        "y/(//c except //b/c)",
        "zz/(//c except //b/c)",
        "y/(//c intersect //z/c)",
        "a/(//c intersect c)",
        "y/(//c except c)",
        "y/(//b)/c",
        "zz/(//b)/c",
        "z/((//b)/c | y)",
        "y/(//c[1])",
        "a/((//b))",
        "(a)/(b/c)",
        "a/( //b )",
        "z/(c/(//b))",
        // Any node can be where a path starts, also for a part of a pattern.
        "//c[text()] except descendant-or-self::c",
        "//* except descendant-or-self::*",
        "//c intersect descendant-or-self::c",
        "(//c | b)[2]",
        "(//c except c)[1]",
        "c except //c[1]",
        "a//c except b/c",
        "a//c except c",
        "(a//c except c)[last()]",
        // `//` does not lead to attributes.
        "self::node()",
        "descendant-or-self::node()",
        "@x/self::node()",
        "@x/descendant-or-self::node()",
        "(a/@x | b)/self::node()",
        // Paths that depend on where they start and lead elsewhere.
        "y/(//c) except zz",
        "y/(//c) except c",
        "zz/(//c) except c",
        "(y/(//c) | b)[2]",
        "(y/(//c) | b) intersect (//c)[1]",
        "(//c | b)[last()] except z",
        "(b | //z) except c",
        "(c | //b) except b",
        "x/((c | //b) except b)",
        "z/((c | //b) except y)",
        "z/((c | //b)[1])",
        "zz/((c | //b)[1])",
        "((c | //b)[1] except b)/c",
        "(//c except c)/(//b) except z",
        "a/(((b | //c) except c) intersect (//c | b))",
        "(b/c | //c)[position() > 1]",
        "(//a | b)[1]",
        "((//c | y)[2] | //z)[1]",
    ];
    for pattern in patterns {
        let rules = "<xsl:template match='/'><xsl:variable name='all' select='/ | //node() | //@*'/>
               <xsl:variable name='matched' as='xs:boolean*'><xsl:apply-templates select='$all' mode='m'/></xsl:variable>
               <xsl:variable name='selected' select='for $n in $all return exists($n intersect //(PATTERN))'/>
               {deep-equal($matched, $selected)} {count($selected[.])}</xsl:template>
             <xsl:template match='PATTERN' mode='m' priority='1' as='xs:boolean'><xsl:sequence select='true()'/></xsl:template>
             <xsl:template match='/ | node() | @*' mode='m' as='xs:boolean'><xsl:sequence select='false()'/></xsl:template>";
        let rules = rules.replace("PATTERN", &pattern.replace('\'', "&quot;"));
        let found = transform(&rules, source, u64::MAX).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        assert!(found.trim().starts_with("true"), "{pattern}: {found}");
    }
    // Without parentheses, they cannot be there.
    for pattern in ["a/id('i1')", "a/$v", "a/(b)/id('i1')"] {
        let rules = format!("<xsl:template match=\"{pattern}\"/>");
        assert_eq!(transform(&rules, source, u64::MAX).unwrap_err().code().local_name(), "XTSE0340", "{pattern}");
    }
}

/// `child-or-top` also selects the root of a tree that has no document node, whatever is around the path.
#[test]
fn paths_from_parentless_elements() {
    let rules = "<xsl:variable name='t' as='element()'><b><a><a/></a><c/></b></xsl:variable>
        <xsl:template match='/'><xsl:for-each select='$t/descendant-or-self::*'><xsl:apply-templates select='.' mode='m'/></xsl:for-each></xsl:template>
        <xsl:template match='PATTERN' mode='m' priority='1'>1</xsl:template><xsl:template match='*' mode='m'>0</xsl:template>";
    for (pattern, expected) in [
        ("b/a", "0100"),
        ("(b/a)[1]", "0100"),
        ("(b/a)[last()]", "0100"),
        ("b/a except c", "0100"),
        ("b/a except b/a", "0000"),
        ("b/a intersect b/a", "0100"),
        ("b//a except c", "0110"),
        ("(b/a | c)[1]", "0101"),
        ("(b | a)[1]", "1110"),
        ("b except self::b", "0000"),
        ("z/a except c", "0000"),
    ] {
        assert_eq!(transform(&rules.replace("PATTERN", pattern), "<r/>", u64::MAX).unwrap(), expected, "{pattern}");
    }
}

/// The same for `(node())[1]` as for `node()[1]`: only children and attributes can be at the top.
#[test]
fn positions_at_the_top() {
    let rules = "<xsl:variable name='e' as='element()'><a><b/></a></xsl:variable>
        <xsl:variable name='x' as='attribute()'><xsl:attribute name='x'/></xsl:variable>
        <xsl:template match='/'><xsl:for-each select='$e, $e/b, $x'><xsl:apply-templates select='.' mode='m'/></xsl:for-each></xsl:template>
        <xsl:template match='PATTERN' mode='m' priority='1'>1</xsl:template><xsl:template match='node() | @*' mode='m'>0</xsl:template>";
    for (pattern, expected) in [
        ("(node())[1]", "110"),
        ("node()[1]", "110"),
        ("(@node())[1]", "001"),
        ("(@node())[1]/b", "000"),
        ("(descendant::a)[1]", "000"),
        ("descendant::a[1]", "000"),
        ("(descendant::node())[last()]", "010"),
        ("(descendant-or-self::*)[last()]", "010"),
        ("(a | b)[1]", "110"),
        ("(a/b | q)[1]", "010"),
    ] {
        assert_eq!(transform(&rules.replace("PATTERN", pattern), "<r/>", u64::MAX).unwrap(), expected, "{pattern}");
    }
}

/// What patterns select from any place is collected once.
#[test]
fn patterns_from_anywhere() {
    let source = format!("<r>{}</r>", "<a>t<c/></a>".repeat(1_000));
    for (pattern, count) in [
        ("(b/a | //c)[position() > 1]", "999"),
        ("(b | $v) except c", "0"),
        ("(//a | b)[1]", "1"),
        ("b/(//c) except a", "0"),
    ] {
        let rules = "<xsl:variable name='v' select='//b'/><xsl:template match='/'><xsl:variable name='all' as='item()*'>
              <xsl:apply-templates select='//node()' mode='m'/></xsl:variable><xsl:value-of select='count($all)'/></xsl:template>
            <xsl:template match='PATTERN' mode='m' priority='1' as='item()*'><xsl:sequence select='1'/></xsl:template>
            <xsl:template match='node()' mode='m' as='item()*'/>";
        let found = transform(&rules.replace("PATTERN", pattern), &source, 60_000_000);
        assert_eq!(found.unwrap_or_else(|e| panic!("{pattern}: {e}")), count, "{pattern}");
    }
}

/// Ways through the ancestors, names of attributes and prefixes, however many there are.
#[test]
fn no_work_is_done_again_and_again() {
    let depth = if cfg!(target_family = "wasm") { 100 } else { 400 };
    let nested = format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
    let rules = "<xsl:template match='/'><xsl:for-each select='//a'><xsl:apply-templates select='.' mode='m'/></xsl:for-each></xsl:template>
        <xsl:template match='z//a//a//a//a' mode='m'>x</xsl:template>
        <xsl:template match='a//a//a//a//a' mode='m'>y</xsl:template><xsl:template match='a' mode='m'/>";
    assert_eq!(transform(rules, &nested, 5_000_000).unwrap(), "y".repeat(depth - 4));

    let rules = "<xsl:template match='/'><xsl:for-each select='//a'><xsl:apply-templates select='.' mode='m'/></xsl:for-each></xsl:template>
        <xsl:template match='r//a except a/a' mode='m'>x</xsl:template><xsl:template match='a' mode='m'>y</xsl:template>";
    assert_eq!(transform(rules, &format!("<r>{nested}</r>"), 5_000_000).unwrap(), "x".repeat(depth));
    // Paths from the root are the same for all places.
    let siblings = format!("<r>{}</r>", "<a/>".repeat(4_000));
    let rules = "<xsl:template match='/'><xsl:apply-templates select='r/a'/></xsl:template>
        <xsl:template match='r/(/r/a)[last() - 1]'>x</xsl:template><xsl:template match='a'/>";
    assert_eq!(transform(rules, &siblings, 1_000_000).unwrap(), "x");

    let start = std::time::Instant::now();
    let many: String = (0..40_000).map(|i| format!(" a{i}='{i}'")).collect();
    let copy = "<xsl:template match='/'><xsl:variable name='c'><xsl:copy-of select='.'/></xsl:variable>
        <xsl:variable name='d'><d><xsl:for-each select='1 to 40000'><xsl:attribute name='a{. mod 39999}' select='.'/></xsl:for-each></d></xsl:variable>
        {count($c/r/@*)} {$c/r/@a39999} {count($d/d/@*)} {$d/d/@a0} {$d/d/@a1}</xsl:template>";
    assert_eq!(transform(copy, &format!("<r{many}/>"), u64::MAX).unwrap().trim(), "40000 39999 39999 39999 40000");
    let prefixes = "<xsl:template match='/'><xsl:variable name='c'><o xmlns:p_2='urn:2'>
          <xsl:for-each select='1 to 12000, 7'><xsl:attribute name='p:a' namespace='u{.}' select='.'/></xsl:for-each>
          <xsl:attribute name='b' namespace='u5'/><xsl:attribute name='p:c' namespace='urn:2'/></o></xsl:variable>
        <xsl:for-each select='$c/o/@*[position() = (1 to 4, last() - 1, last())]'>{name()} </xsl:for-each></xsl:template>";
    assert_eq!(transform(prefixes, "<r/>", u64::MAX).unwrap().trim(), "p:a p_0:a p_1:a p_3:a p_4:b p_2:c");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());

    // Every namespace that is copied counts.
    let source = format!(
        "<r{}>{}</r>",
        (0..1_000).map(|i| format!(" xmlns:p{i}='u{i}'")).collect::<String>(),
        "<e/>".repeat(1_000)
    );
    let copies = "<xsl:template match='/'><xsl:for-each select='r/e'><xsl:variable name='c' as='element()'><xsl:copy-of select='.'/></xsl:variable>
        <xsl:if test='empty($c)'>x</xsl:if></xsl:for-each></xsl:template>";
    assert!(transform(copies, &source, 40_000).is_err());
    assert_eq!(transform(copies, &source, 400_000).unwrap(), "");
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

/// Of a condition that asks for nodes, the first one is enough.
#[test]
fn conditions_that_ask_for_nodes() {
    let source = format!("<a>{}</a>", "<b/>".repeat(3_000));
    let each = |inner: &str| {
        format!("<xsl:template match='/'><xsl:for-each select='a/b'>{inner}</xsl:for-each></xsl:template>")
    };
    let rules = [
        each("<xsl:if test='following-sibling::b'>.</xsl:if>"),
        each("<xsl:choose><xsl:when test='following-sibling::b'>.</xsl:when><xsl:otherwise/></xsl:choose>"),
        each("<xsl:if test='../b[. >> current()]'>.</xsl:if>"),
        "<xsl:template match='/'><xsl:apply-templates select='a/b'/></xsl:template><xsl:template match='b'/>
         <xsl:template match='b[following-sibling::b]' priority='2'>.</xsl:template>"
            .to_owned(),
    ];
    for (rules, steps) in rules.iter().zip([200_000, 200_000, u64::MAX, 200_000]) {
        assert_eq!(transform(rules, &source, steps).unwrap(), ".".repeat(2_999), "{rules}");
    }
}
