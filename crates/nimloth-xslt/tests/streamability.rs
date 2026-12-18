//! Whether constructs that are declared to be streamable follow the rules of
//! §19. Every table has bodies of constructs that do, and bodies of those that
//! do not.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, compile_with, document, sheet};
use nimloth_xdm::{Error, ErrorCategory};
use nimloth_xslt::{Stylesheet, StylesheetBuilder};

fn checked() -> StylesheetBuilder {
    Stylesheet::builder().check_streamability(true)
}

fn check(declarations: &str) -> Result<(), Error> {
    if let Err(e) = compile(declarations) {
        panic!("{e}, also without the check\n{declarations}");
    }
    compile_with(checked(), declarations).map(|_| ())
}

#[track_caller]
fn accepts(declarations: &str) {
    if let Err(e) = check(declarations) {
        panic!("{e}\n{declarations}");
    }
}

#[track_caller]
fn rejects(declarations: &str) -> String {
    match check(declarations) {
        Ok(()) => panic!("expected XTSE3430\n{declarations}"),
        Err(e) if e.is("XTSE3430") => e.to_string(),
        Err(e) => panic!("expected XTSE3430, got {e}\n{declarations}"),
    }
}

/// Declarations that the constructs refer to.
const OTHERS: &str = "<xsl:mode streamable='yes'/><xsl:mode name='still'/>\
    <xsl:template name='none'><xsl:context-item use='absent'/><xsl:param name='p'/><xsl:param name='s' as='xs:string'/></xsl:template>\
    <xsl:template name='any'/>\
    <xsl:template name='text'><xsl:context-item as='xs:string' use='optional'/></xsl:template>\
    <xsl:attribute-set name='good' streamable='yes'><xsl:attribute name='x' select='@x'/></xsl:attribute-set>\
    <xsl:attribute-set name='bad'><xsl:attribute name='x' select='@x'/></xsl:attribute-set>\
    <xsl:variable name='map' select='map { 1: 2 }'/><xsl:variable name='nodes' as='node()*'/>\
    <xsl:variable name='typed' as='function(xs:string) as xs:string' select='upper-case#1'/>\
    <xsl:function name='f:plain' as='item()*'><xsl:param name='a'/><xsl:param name='b' as='xs:string?'/></xsl:function>\
    <xsl:function name='f:text' as='xs:string'><xsl:param name='a' as='xs:string'/><xsl:sequence select='$a'/></xsl:function>\
    <xsl:function name='f:absorb' streamability='absorbing' as='xs:integer'><xsl:param name='a' as='node()*'/>\
      <xsl:sequence select='count($a//*)'/></xsl:function>\
    <xsl:function name='f:inspect' streamability='inspection' as='xs:string'><xsl:param name='a' as='node()'/>\
      <xsl:sequence select='name($a)'/></xsl:function>\
    <xsl:function name='f:filter' streamability='filter' as='element()?'><xsl:param name='a' as='element()'/>\
      <xsl:sequence select='$a[@size gt 1000]'/></xsl:function>\
    <xsl:function name='f:shallow' streamability='shallow-descent' as='node()*'><xsl:param name='a' as='element()'/>\
      <xsl:param name='b' as='xs:string' /><xsl:sequence select='$a/node()[position() mod 2 = 1]'/></xsl:function>\
    <xsl:function name='f:deep' streamability='deep-descent' as='node()*'><xsl:param name='a' as='element()'/>\
      <xsl:sequence select='$a//node()'/></xsl:function>\
    <xsl:function name='f:ascent' streamability='ascent' as='element()*'><xsl:param name='a' as='element()'/>\
      <xsl:sequence select='$a/ancestor::section[last()]'/></xsl:function>";

/// Checks contents of `<xsl:template match='a'>`.
#[track_caller]
fn bodies(good: &[&str], bad: &[&str]) {
    let rule = |body: &str| format!("{OTHERS}<xsl:template match='a'>{body}</xsl:template>");
    good.iter().for_each(|body| accepts(&rule(body)));
    for body in bad {
        rejects(&rule(body));
    }
}

/// The same for expressions whose values are read.
#[track_caller]
fn expressions(good: &[&str], bad: &[&str]) {
    for body in good {
        bodies(&[&format!("<o>{{{body}}}</o>")], &[]);
    }
    for body in bad {
        bodies(&[], &[&format!("<o>{{{body}}}</o>")]);
    }
}

#[test]
fn only_on_demand() {
    let twice = "<xsl:mode streamable='yes'/><xsl:template match='a'>{b, c}</xsl:template>";
    let message = rejects(twice);
    assert!(message.contains("'b, c' reads the streamed document more than once"), "{message}");
    assert!(message.contains("main.xsl"), "{message}");
    // What is not declared to be streamable can do everything.
    accepts(&twice.replace("streamable='yes'", ""));
}

#[test]
fn operators() {
    expressions(
        &[
            "1 + b",
            "@a + @b + b",
            "@a, @b",
            "../@a || b",
            "b = 1 and @c",
            "b = (1, 2)",
            "if (@a) then b else c",
            "if (b) then 1 else 2",
            "for $i in 1 to 3 return $i + @a",
            "let $x := string(b) return $x || $x",
            "some $i in (1, 2) satisfies @a = $i",
            "b instance of element()",
            ". is ..",
            "@a castable as xs:integer",
            "b cast as xs:integer?",
            "(b | c) ! 1",
            "b union $nodes",
            "b except $nodes",
            "* except @x",
            "[1, 2](@a)",
            "map { 'a': string(b), 'b': string(c) } ? a",
            "map { @a: 1 } ? (b)",
            "[string(b)]",
            "array { data(b) }",
            "-b",
            "b treat as element()*",
            "$map(b)",
            "$typed(b)",
            "$map ? (string(b))",
        ],
        &[
            "b, c",
            "b + c",
            "b = c",
            "(b, @c)",
            "(@a, b)",
            "for $i in 1 to 3 return b",
            "for $i in b return $i",
            "let $x := b return 1",
            "some $i in (1, 2) satisfies b = $i",
            "if (b) then c else 2",
            "if (b) then @b else 2",
            "[b]",
            "array { b }",
            "map { 'a': b }",
            "map { b: 1, 'a': c }?b",
            ". instance of document-node(element(x)), b",
            ". treat as document-node(element(x))",
            "(b | ..) ! name()",
            "$nodes[1](b)",
            "function() { 1 }(b, c)",
            "function($x) { $x }(b)",
            "b ! (c, d)",
        ],
    );
}

#[test]
fn axes_and_paths() {
    expressions(
        &[
            "b/c/d",
            "b/@c",
            "../@a",
            "ancestor::x/@a",
            "ancestor-or-self::*/name()",
            "b/../name()",
            "descendant::b",
            ".//b",
            "b//c",
            "b//c/@d",
            "descendant::b/c",
            ".//b/c",
            "self::node()//b/c",
            "b//text()",
            "descendant::b/ancestor::c/name()",
            "b[1]",
            "b[@c = 2][3]",
            "descendant::b[1]/c",
            "@a/b",
            "@a//b",
            "(descendant::b)[1]/c",
            "head(descendant::b)/c",
            "outermost(.//b)/c",
            "b ! c",
            "text()/../name()",
        ],
        &[
            "../b",
            "following-sibling::b",
            "preceding::b",
            "b/following-sibling::c",
            "b[c]",
            "b[. = 1]",
            "b[last()]",
            "@a[following-sibling::*]",
            "ancestor::x/b",
            "ancestor::x",
            "//b",
            "//b/ancestor::c/name()",
            "text()/..",
            "/",
            ".//b[c]",
            "descendant::b[1]/c[d]",
            ".//b[2]/c",
            "b/descendant::c/../d",
            "innermost(.//b)",
            "root()/b",
            "(/)/b",
        ],
    );
    // With a document as the context item, '/' is that.
    let document = |body: &str| format!("{OTHERS}<xsl:template match='/'>{body}</xsl:template>");
    accepts(&document("{/a/b, /@x}"));
    accepts(&document("{//b/c}"));
    accepts(&document("{root()//b}"));
    rejects(&document("{/a/b, /a/c}"));
}

#[test]
fn functions() {
    expressions(
        &[
            "name()",
            "string()",
            "string(b)",
            "sum(b/c)",
            "count(b)",
            "exists(b) or @c",
            "copy-of(b)/c/../d",
            "snapshot(b)/ancestor::*",
            "b ! position()",
            "tail(b)/c",
            "insert-before(b, 2, 'x')",
            "subsequence(b, @from)",
            "generate-id()",
            "has-children()",
            "lang('en')",
            "deep-equal(b, $nodes)",
            "for-each(b, upper-case#1)",
            "for-each(b, $typed)",
            "for-each(b, function($x as xs:string) { $x })",
            "fold-left(b, 0, function($a, $b as xs:integer) { $a + $b })",
            "for-each-pair(b, (1, 2), function($a as xs:string, $b) { $b })",
            "xml-to-json(b)",
            "current()/@x",
            "b/current()/name()",
            "xs:integer(b)",
            "xs:numeric(b)",
            "upper-case(?)(b)",
            "b => string-join('-')",
            "regex-group(1)",
            "function-lookup(xs:QName('fn:name'), 0)",
        ],
        &[
            "reverse(b)",
            "sort(b)",
            "filter(b, function($x) { true() })",
            "path()",
            "id('x')",
            "for-each(b, function($x) { $x })",
            "for-each-pair(b, c, concat#2)",
            "fold-right(b, 0, function($a, $b) { 1 })",
            "string-join((b, c))",
            "insert-before(b, 2, c)",
            "name#0()",
            "string(?)(b), string#0()",
            "b/last()",
            "last()",
            "b/current()/c",
            "error()",
            "current-group()",
        ],
    );
}

#[test]
fn declared_functions() {
    expressions(
        &[
            "f:plain((), b)",
            "f:text(b)",
            "f:absorb(b)",
            "f:absorb(b/c)",
            "f:inspect(.)",
            "f:inspect(b)",
            "f:filter(.)/b",
            "b/f:filter(.)/c",
            "f:shallow(., @x)/c",
            "f:shallow(b, 'x')",
            "f:deep(b)/@x",
            "f:ascent(.)/@x",
            "f:ascent($nodes[1])",
            "f:plain(?, 'x')(1)",
        ],
        &[
            "f:plain(b, 'x')",
            "f:text(b) || c",
            "f:absorb(.//b)",
            "f:absorb(b) + f:absorb(c)",
            "f:filter(..)/b",
            "f:shallow(b, c)",
            "f:shallow(.//b, 'x')",
            "f:shallow(.., 'x')",
            "f:deep(b)/c",
            "f:deep(.//b)",
            "f:ascent(b)/@x",
            "f:ascent(.)/b",
            "f:absorb(?)(b)",
            "f:filter#1(b)",
            "let $f := f:plain(b, ?) return 1",
        ],
    );
    let function = |category: &str, ty: &str, body: &str| {
        format!(
            "{OTHERS}<xsl:function name='f:x' streamability='{category}'><xsl:param name='n' as='{ty}'/>\
             <xsl:param name='m'/>{body}</xsl:function>"
        )
    };
    let select = |category: &str, ty: &str, body: &str| {
        function(category, ty, &format!("<xsl:sequence select=\"{}\"/>", body.replace('<', "&lt;")))
    };
    for (category, ty, body) in [
        ("absorbing", "node()*", "count($n/*)"),
        ("absorbing", "node()", "name($n), string($n/x)"),
        ("absorbing", "node()", "name($n/..) || name($n)"),
        ("absorbing", "element()*", "$n ! (name() || f:x(*, 1))"),
        ("inspection", "node()?", "$n/@a = $n/../@a"),
        ("filter", "node()", "$n[@a]"),
        ("filter", "node()", "$n/@a"),
        ("shallow-descent", "element()", "$n/*/b[2]"),
        ("deep-descent", "element()", "$n/descendant::a[@b]"),
        ("ascent", "element()", "$n/ancestor::*[1]"),
        ("ascent", "element()*", "$n/ancestor::*[1]"),
        ("f:own", "node()*", "$n/following::*"),
        ("absorbing", "node()", "(1 to 3) ! name($n)"),
    ] {
        accepts(&select(category, ty, body));
    }
    for (category, ty, body) in [
        ("absorbing", "node()*", "$n"),
        ("absorbing", "node()*", "count($n/*) + count($n/@*)"),
        ("absorbing", "node()", "$n/a || $n/b"),
        ("absorbing", "node()", "for $i in 1 to 3 return string($n)"),
        ("absorbing", "node()*", "(1 to 3) ! string($n[1])"),
        ("absorbing", "node()", "string($n/..)"),
        ("absorbing", "node()", "function() { $n }"),
        ("absorbing", "node()", "string(.)"),
        ("inspection", "node()", "string($n)"),
        ("inspection", "node()*", "name($n[1])"),
        ("inspection", "node()", "$n/@a"),
        ("filter", "node()", "$n/b"),
        ("filter", "node()", "$n/.."),
        ("filter", "node()*", "$n"),
        ("shallow-descent", "element()", "$n//*"),
        ("shallow-descent", "element()", "name($n)"),
        ("shallow-descent", "element()", "(1 to 5) ! $n"),
        ("deep-descent", "element()", "$n/*"),
        ("deep-descent", "element()", "$n/descendant::a/b"),
        ("ascent", "element()", "$n/*"),
    ] {
        rejects(&select(category, ty, body));
    }
    // A pattern in the function cannot refer to the parameter.
    let number = |count: &str| {
        function("absorbing", "node()", &format!("<xsl:number value='1'/><xsl:number select='$m' count='{count}'/>"))
    };
    accepts(&number("a[@b]"));
    rejects(&number("a[@b = $n/@b]"));
}

#[test]
fn instructions() {
    bodies(
        &[
            "<div class='{@c}'><xsl:apply-templates/></div>",
            "<xsl:value-of select='sum(b/@value)'/>",
            "<xsl:apply-templates select='b'><xsl:with-param name='p' select='string(@x)'/></xsl:apply-templates>",
            "<xsl:apply-templates select='copy-of(b)' mode='still'><xsl:sort select='c'/></xsl:apply-templates>",
            "<xsl:apply-templates select='b' mode='#current'/>",
            "<xsl:apply-imports/>",
            "<xsl:next-match/>",
            "<xsl:call-template name='none'><xsl:with-param name='s' select='b'/></xsl:call-template>",
            "<xsl:call-template name='none'><xsl:with-param name='p' as='xs:string' select='b'/>\
             <xsl:with-param name='s' select='\"\"'/></xsl:call-template>",
            "<xsl:call-template name='text'/>",
            "<xsl:choose><xsl:when test='@x'>{b}</xsl:when><xsl:when test='@y'><xsl:copy-of select='c'/></xsl:when>\
             <xsl:otherwise>{d}</xsl:otherwise></xsl:choose>",
            "<xsl:if test='b'>1</xsl:if>",
            "<xsl:copy><xsl:copy-of select='@*'/><xsl:apply-templates/></xsl:copy>",
            "<xsl:copy select='b'><xsl:value-of select='c'/></xsl:copy>",
            "<xsl:copy use-attribute-sets='good'/>",
            "<o xsl:use-attribute-sets='good'/>",
            "<xsl:element name='{name()}' use-attribute-sets='good'>{b}</xsl:element>",
            "<xsl:for-each select='b'><o>{c}</o></xsl:for-each>",
            "<xsl:for-each select='.//b'><o>{@c}{../@d}</o></xsl:for-each>",
            "<xsl:for-each select='.//b/@c'><o>{.}</o></xsl:for-each>",
            "<xsl:for-each select='copy-of(b)'><xsl:sort select='c'/>{c}{d}</xsl:for-each>",
            "<xsl:for-each select='b | c'><o>{.}</o></xsl:for-each>",
            "<xsl:iterate select='b'><xsl:param name='p' select='0'/><xsl:on-completion select='$p'/>\
             <xsl:next-iteration><xsl:with-param name='p' select='$p + string-length(.)'/></xsl:next-iteration></xsl:iterate>",
            "<xsl:iterate select='copy-of(b)'>{c, d}</xsl:iterate>",
            "<xsl:fork><xsl:sequence select='string(b)'/><xsl:sequence select='string(c)'/></xsl:fork>",
            "<o><xsl:fork><xsl:sequence><xsl:attribute name='x' select='@x'/></xsl:sequence><xsl:sequence select='b'/></xsl:fork></o>",
            "<xsl:sequence><xsl:map><xsl:map-entry key='1' select='string(b)'/><xsl:map-entry key='2' select='string(c)'/></xsl:map></xsl:sequence>",
            "<xsl:variable name='v' select='string(b)'/>{$v, $v}",
            "<xsl:variable name='v'><xsl:copy-of select='b'/></xsl:variable>{$v/b/c, $v/b/d}",
            "<xsl:variable name='v' as='xs:string' select='b'/>{$v}",
            "<xsl:try select='string(b)'><xsl:catch select='1'/></xsl:try>",
            "<xsl:analyze-string select='b' regex='x'><xsl:matching-substring>{.}</xsl:matching-substring></xsl:analyze-string>",
            "<xsl:number value='@n' format='{@f}'/>",
            "<xsl:perform-sort select='copy-of(b)'><xsl:sort select='c'/></xsl:perform-sort>",
            "<xsl:message select='b'/>",
            "<xsl:comment select='b'/><xsl:processing-instruction name='{name()}'/>",
            "<xsl:result-document href='{@x}.xml'><xsl:copy-of select='.'/></xsl:result-document>",
            "<xsl:where-populated><o>{b}</o></xsl:where-populated><xsl:on-empty select='@x/string()'/>",
            "<xsl:document><xsl:copy-of select='b'/></xsl:document>",
            "<xsl:evaluate xpath='@x'/>",
            "<xsl:assert test='b'/>",
            "<xsl:namespace name='p' select='@x'/>",
        ],
        &[
            "<xsl:sequence select='b'/>",
            "<xsl:sequence select='@x'/>",
            "<xsl:copy-of select='b'/><xsl:copy-of select='c'/>",
            "<xsl:value-of select='b'/><o x='{c}'/>",
            "<xsl:apply-templates select='b'><xsl:sort/></xsl:apply-templates>",
            "<xsl:apply-templates select='b' mode='still'/>",
            "<xsl:apply-templates select='.//b'/>",
            "<xsl:apply-templates select='..'/>",
            "<xsl:apply-templates select='b'><xsl:with-param name='p' select='@x'/></xsl:apply-templates>",
            "<xsl:next-match/>{b}",
            "<xsl:call-template name='any'/>",
            "<xsl:call-template name='none'><xsl:with-param name='p' select='b'/><xsl:with-param name='s' select='1'/></xsl:call-template>",
            "<xsl:choose><xsl:when test='b'>{c}</xsl:when></xsl:choose>",
            "<xsl:if test='b'>{c}</xsl:if>",
            "<xsl:copy select='b'>{c, d}</xsl:copy>",
            "<xsl:copy use-attribute-sets='bad'/>",
            "<o xsl:use-attribute-sets='good bad'/>",
            "<xsl:element name='x' use-attribute-sets='bad'/>",
            "<xsl:for-each select='b'><xsl:sort select='@x'/></xsl:for-each>",
            "<xsl:for-each select='.//b'>{c}</xsl:for-each>",
            "<xsl:for-each select='b'>{c, d}</xsl:for-each>",
            "<xsl:for-each select='b | c/d'><o>{.}</o></xsl:for-each>",
            "<xsl:for-each select='b | c'><o>{d}</o></xsl:for-each>",
            "<xsl:for-each select='b'><xsl:sequence select='.'/></xsl:for-each>",
            "<xsl:iterate select='b'><xsl:param name='p' select='..'/></xsl:iterate>",
            "<xsl:iterate select='b'><xsl:param name='p'/><xsl:next-iteration><xsl:with-param name='p' select='.'/></xsl:next-iteration></xsl:iterate>",
            "<xsl:iterate select='b'><xsl:on-completion select='@x'/></xsl:iterate>",
            "<xsl:iterate select='.//b'>{c}</xsl:iterate>",
            "<o><xsl:fork><xsl:sequence select='b'/><xsl:sequence select='c'/></xsl:fork></o>",
            "<xsl:sequence><xsl:map><xsl:map-entry key='1' select='b'/></xsl:map></xsl:sequence>",
            "<xsl:variable name='v' select='b'/>",
            "<xsl:variable name='v' select='@x'/>",
            "<xsl:variable name='v' as='element()' select='b'/>",
            "<xsl:try select='string(b)'><xsl:catch select='string(c)'/></xsl:try>",
            "<xsl:number/>",
            "<xsl:number select='b'/>",
            "<xsl:perform-sort select='b'><xsl:sort select='c'/></xsl:perform-sort>",
            "<xsl:evaluate xpath='\"1\"' context-item='.'/>",
            "<xsl:result-document href='{b}'>{c}</xsl:result-document>",
            "<xsl:merge><xsl:merge-source select='b'><xsl:merge-key select='@x'/></xsl:merge-source><xsl:merge-action/></xsl:merge>",
            "<xsl:value-of select='1' version='1.0'/>",
        ],
    );
}

#[test]
fn groups() {
    let adjacent =
        |body: &str| format!("<xsl:for-each-group select='b' group-adjacent='@c'>{body}</xsl:for-each-group>");
    let fork = |attributes: &str, body: &str| {
        format!("<xsl:fork><xsl:for-each-group select='b' {attributes}>{body}</xsl:for-each-group></xsl:fork>")
    };
    let good = [
        adjacent("<g k='{current-grouping-key()}' v='{sum(current-group()/@value)}'/>"),
        adjacent("<g>{c}</g>"),
        adjacent("<xsl:apply-templates select='current-group() except .'/>"),
        "<xsl:for-each-group select='b' group-starting-with='b[@c]'><g><xsl:copy-of select='current-group()'/></g></xsl:for-each-group>".into(),
        "<xsl:for-each-group select='copy-of(b)' group-by='c'><xsl:sort select='d'/>{current-group()/e, count(current-group())}\
         <xsl:for-each select='1 to 3'>{current-group()[1]}</xsl:for-each></xsl:for-each-group>".into(),
        fork("group-by='@c'", "<g>{current-group()}</g>"),
        fork("group-by='@c'", "<xsl:sort select='current-grouping-key()'/><g>{current-group()}</g>"),
        // A document that is not the streamed one.
        "<xsl:for-each-group select='copy-of(b)' group-adjacent='@c'><xsl:source-document href='x.xml' streamable='yes'>\
         {/x[@c = current-group()/@c]}</xsl:source-document></xsl:for-each-group>".into(),
    ];
    let bad = [
        adjacent("{current-group(), current-group()}"),
        adjacent("<xsl:sort select='@c'/>"),
        adjacent("<xsl:for-each select='1 to 3'>{current-group()}</xsl:for-each>"),
        adjacent("<xsl:copy select='..'><xsl:copy-of select='current-group()'/></xsl:copy>"),
        adjacent("<xsl:sequence select='current-group()'/>"),
        "<xsl:for-each-group select='b' group-adjacent='c'/>".into(),
        "<xsl:for-each-group select='b' group-by='@c'/>".into(),
        "<xsl:for-each-group select='.//b' group-adjacent='@c'>{c}</xsl:for-each-group>".into(),
        "<xsl:for-each-group select='b' group-starting-with='b[c]'/>".into(),
        "<xsl:for-each-group select='b' group-ending-with='b[3]'/>".into(),
        fork("group-by='c'", ""),
        fork("group-by='@c'", "<xsl:sort select='d'/>"),
        adjacent("<xsl:source-document href='x.xml'><xsl:copy-of select='current-group()'/></xsl:source-document>"),
    ];
    good.iter().for_each(|body| bodies(&[body], &[]));
    bad.iter().for_each(|body| bodies(&[], &[body]));
}

#[test]
fn template_rules() {
    let rule = |attributes: &str, body: &str| format!("{OTHERS}<xsl:template {attributes}>{body}</xsl:template>");
    for pattern in [
        "a",
        "a/b//c",
        "/",
        "@*",
        "text()",
        "a[@b = 1]",
        "a[../@c]",
        "a[name() = local-name()]",
        "document-node()",
        "a | b[@c]",
        "(a except b)/c",
        "a[self::b]",
        "a[current()/@x = @y]",
        "a[f:inspect(.) = 'x']",
        "a[ancestor::b[@c][1]]",
        "document-node(element(a))",
        "text()[. = 'x']",
        "@x[. = 3]",
    ] {
        accepts(&rule(&format!("match=\"{pattern}\""), ""));
    }
    for pattern in [
        "a[b]",
        "a[1]",
        "a[last()]",
        "a[. = 'x']",
        "a[position() lt 3]",
        "a[@x + 1]",
        "$nodes",
        "doc('x.xml')",
        "id('x')",
        "root()/a",
        "a[number(@x)]",
        "a[current() = 'x']",
        "a[some $i in 1 satisfies b]",
        "a[$map?1]",
    ] {
        let message = rejects(&rule(&format!("match=\"{pattern}\""), ""));
        assert!(message.contains("the pattern"), "{message}");
    }
    let types = [("xs:string", "<xsl:sequence select='b'/>"), ("xs:string", "<xsl:sequence select='.'/>")];
    for (ty, body) in types {
        accepts(&rule(&format!("match='a' as='{ty}'"), body));
        rejects(&rule("match='a' as='node()'", body));
    }
    accepts(&rule("match='a'", "<xsl:param name='p' select='@x'/>{$p}"));
    rejects(&rule("match='a'", "<xsl:param name='p' select='b'/>"));
    // Only the modes of the rule count.
    accepts(&rule("match='a[b]' mode='still'", "{b, c}"));
    rejects(&rule("match='a[b]' mode='still #unnamed'", ""));
    rejects(&rule("match='a[b]' mode='#all'", ""));
    // Attributes and text have no descendants that could be read.
    accepts(&rule("match='@*'", "{., .}"));
    accepts(&rule("match='text()'", "{., .}"));
    // Both values come from the same node, in one pass.
    accepts(&rule("match='a'", "{., .}"));
    rejects(&rule("match='a'", "{., b}"));
    rejects(&rule("match='a'", "{.}{.}"));
}

#[test]
fn other_declarations() {
    let source = |attributes: &str, body: &str| {
        format!(
            "<xsl:template name='t'><xsl:source-document href='x.xml' {attributes}>{body}</xsl:source-document></xsl:template>"
        )
    };
    accepts(&source("streamable='yes'", "{/a/b}"));
    accepts(&source("streamable='no'", "{/a/b, /a/c}"));
    accepts(&source("streamable='yes'", "<xsl:source-document href='y.xml'>{/a/b, /a/c}</xsl:source-document>{a}"));
    rejects(&source("streamable='yes'", "{/a/b, /a/c}"));
    rejects(&source("streamable='yes'", "<xsl:copy-of select='/a/b'/><xsl:sequence select='.'/>"));
    // They are found everywhere.
    for around in ["<xsl:function name='f:x'>_</xsl:function>", "<xsl:variable name='x'>_</xsl:variable>"] {
        let inner = "<xsl:source-document streamable='yes' href='x.xml'>{a, b}</xsl:source-document>";
        rejects(&around.replace('_', inner));
    }

    let set = |attributes: &str, select: &str| {
        format!(
            "<xsl:attribute-set name='s' {attributes}><xsl:attribute name='x' select='{select}'/></xsl:attribute-set>"
        )
    };
    accepts(&set("streamable='yes'", "@x"));
    accepts(&set("", "b"));
    rejects(&set("streamable='yes'", "b"));
    rejects(&format!("{}{}", set("streamable='yes'", "1"), set("", "1")));

    let accumulator = |initial: &str, ty: &str, rule: &str| {
        format!(
            "<xsl:accumulator name='x' streamable='yes' initial-value='{initial}' as='{ty}'><xsl:accumulator-rule {rule}/></xsl:accumulator>"
        )
    };
    accepts(&accumulator("0", "xs:integer", "match='a' select='$value + 1'"));
    accepts(&accumulator("0", "xs:double", "match='a' select='if (@x > $value) then @x else $value'"));
    accepts(&accumulator("()", "item()*", "match='text()' select='string(.)'"));
    rejects(&accumulator("count(//x)", "xs:integer", "match='a' select='1'"));
    rejects(&accumulator("()", "item()*", "match='a' select='$value, .'"));
    rejects(&accumulator("()", "xs:string?", "match='a' select='.'"));
    rejects(&accumulator("0", "xs:integer", "match='a[b]' select='1'"));
    accepts(&accumulator("0", "xs:integer", "match='a[b]' select='b'").replace("streamable='yes'", ""));

    let merge = |attributes: &str, select: &str| {
        format!(
            "<xsl:template name='t'><xsl:merge><xsl:merge-source for-each-source='\"x.xml\"' {attributes} select='{select}'>\
             <xsl:merge-key select='c, d'/></xsl:merge-source><xsl:merge-action>{{current-merge-group()/e, current-merge-group()/f}}\
             </xsl:merge-action></xsl:merge></xsl:template>"
        )
    };
    accepts(&merge("streamable='yes'", "a/b"));
    accepts(&merge("", "a//b"));
    rejects(&merge("streamable='yes'", "a//b"));
    rejects(&merge("streamable='yes' sort-before-merge='yes'", "a/b"));
}

#[test]
fn accumulators_after_reading() {
    let with = |body: &str| {
        format!(
            "<xsl:mode streamable='yes' use-accumulators='x'/><xsl:accumulator name='x' streamable='yes' initial-value='0'>\
             <xsl:accumulator-rule match='a' select='$value + 1'/></xsl:accumulator>\
             <xsl:template match='a'>{body}</xsl:template>"
        )
    };
    accepts(&with("{accumulator-before('x')}{b}"));
    accepts(&with("<xsl:apply-templates/>{accumulator-after('x')}"));
    accepts(&with("{accumulator-after('x')}"));
    accepts(&with("<o>{b}</o><o><p>{accumulator-after('x')}</p></o>"));
    // It reads the rest of the element itself.
    rejects(&with("{accumulator-after('x')}<xsl:apply-templates/>"));
    rejects(&with("{@b ! accumulator-after('x')}{..!accumulator-after('x')}"));
    rejects(&with("{accumulator-after(b)}"));
    rejects(&with("{accumulator-before(b)}"));
    let rule = |phase: &str| {
        format!(
            "<xsl:accumulator name='x' streamable='yes' initial-value='0'><xsl:accumulator-rule match='a' select='1'/></xsl:accumulator>\
             <xsl:accumulator name='y' streamable='yes' initial-value='0'><xsl:accumulator-rule match='a' phase='{phase}' \
             select='accumulator-after(\"x\")'/></xsl:accumulator>"
        )
    };
    accepts(&rule("end"));
    rejects(&rule("start"));
}

/// Functions of schemas are constructor functions, and overriding components
/// are checked with what `xsl:original` is.
#[test]
fn packages_and_schemas() {
    let schema = "<xsl:import-schema namespace='urn:f'><xs:schema targetNamespace='urn:f'>\
                  <xs:simpleType name='size'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema></xsl:import-schema>";
    let rule = "<xsl:mode streamable='yes'/><xsl:template match='a'>";
    accepts(&format!("{schema}{rule}{{f:size(b)}}</xsl:template>"));
    rejects(&format!("{schema}{rule}{{f:size(b), f:size(c)}}</xsl:template>"));

    let package = sheet(
        "<xsl:mode name='m' streamable='yes' visibility='public'/>\
         <xsl:function name='f:x' streamability='absorbing' visibility='public'><xsl:param name='a' as='node()'/>\
         <xsl:sequence select='string($a)'/></xsl:function>\
         <xsl:function name='f:y' streamability='filter' visibility='abstract'><xsl:param name='a' as='node()'/></xsl:function>\
         <xsl:attribute-set name='s' streamable='yes' visibility='public'/>",
    );
    let package = package
        .replace("<xsl:stylesheet ", "<xsl:package name='urn:p' ")
        .replace("</xsl:stylesheet>", "</xsl:package>");
    let using = |content: &str, builder: StylesheetBuilder| {
        let builder = builder.package(document("p.xsl", &package).root());
        compile_with(
            builder,
            &format!("<xsl:use-package name='urn:p'><xsl:override>{content}</xsl:override></xsl:use-package>"),
        )
        .map(|_| ())
    };
    let function = |name: &str, category: &str, body: &str| {
        format!(
            "<xsl:function name='f:{name}' streamability='{category}' visibility='public'><xsl:param name='a' as='node()'/>\
             <xsl:sequence select='{body}'/></xsl:function>"
        )
    };
    let code = |result: Result<(), Error>| result.err().map(|e| e.code().to_string());
    let error = |content: &str| code(using(content, checked()));
    assert_eq!(error(&function("x", "absorbing", "xsl:original($a) || \"x\"")), None);
    assert_eq!(
        error(&function("x", "absorbing", "xsl:original($a) || xsl:original($a)")).as_deref(),
        Some("err:XTSE3430")
    );
    assert_eq!(error(&function("y", "filter", "$a/@x")), None);
    assert_eq!(error("<xsl:template match='a' mode='m'>{b}</xsl:template>"), None);
    assert_eq!(error("<xsl:template match='a' mode='m'>{b, c}</xsl:template>").as_deref(), Some("err:XTSE3430"));
    // Compatible components have the same category, checked or not.
    for content in [function("x", "unclassified", "1"), "<xsl:attribute-set name='s'/>".to_owned()] {
        assert_eq!(code(using(&content, Stylesheet::builder())).as_deref(), Some("err:XTSE3070"), "{content}");
    }
}

/// Expressions that are in each other are not analysed again and again.
#[test]
fn large_constructs() {
    let rule = |body: &str| format!("<xsl:mode streamable='yes'/><xsl:template match='a'><o>{body}</o></xsl:template>");
    let limited = |declarations: &str| compile_with(checked().max_steps(3_000_000), declarations).map(|_| ());
    let steps = "//b".repeat(30);
    limited(&rule(&format!("{{self::node(){steps}}}"))).unwrap();
    limited(&rule(&format!("{{b{}}}", "/b".repeat(60)))).unwrap();
    let nested = format!("{}@x{}", ".//b[@c][".repeat(30), "]".repeat(30));
    assert!(limited(&rule(&format!("{{{nested}}}"))).unwrap_err().is("XTSE3430"));
    let nested = format!("{}@x{}", "..[@c][".repeat(30), "]/@d".repeat(30));
    limited(&rule(&format!("{{{nested}}}"))).unwrap();
    let union = format!("b{}", " | b".repeat(60));
    limited(&rule(&format!("<xsl:for-each select='{union}'>{{.}}</xsl:for-each>"))).unwrap();
    // As deep as documents can be, or as the stack of programs in WebAssembly permits.
    let depth = if cfg!(target_family = "wasm") { 400 } else { 4_000 };
    let deep = format!("{}{}", "<i>".repeat(depth), "</i>".repeat(depth));
    limited(&rule(&deep)).unwrap();
    let few = compile_with(checked().max_steps(600), &rule(&format!("{{self::node(){steps}}}"))).map(|_| ());
    assert_eq!(few.unwrap_err().category(), ErrorCategory::Limit);
}
