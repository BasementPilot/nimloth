//! Limits of steps, stack and time; tests run on small stacks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, document, gives};
use nimloth_functions::EvaluationLimits;
use nimloth_xdm::{CancellationToken, ErrorCategory};
use nimloth_xslt::{Stylesheet, Transformation};

fn category(declarations: &str, limits: EvaluationLimits) -> ErrorCategory {
    let sheet = compile(declarations).unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).source(source.root()).limits(limits).run();
    run.into_result().map(|r| r.principal().serialize()).unwrap_err().category()
}

#[test]
fn endless_recursion() {
    for body in [
        "<xsl:template match='/' name='t'><xsl:call-template name='t'/>x</xsl:template>",
        "<xsl:template match='/'><xsl:apply-templates select='.'/>x</xsl:template>",
        "<xsl:function name='f:f'><xsl:param name='n'/><xsl:sequence select='1 + f:f($n + 1)'/></xsl:function><xsl:template match='/'>{f:f(1)}</xsl:template>",
        "<xsl:template match='/'><xsl:try><xsl:apply-templates select='.'/><xsl:catch>c</xsl:catch></xsl:try></xsl:template>",
    ] {
        assert_eq!(category(body, EvaluationLimits::default()), ErrorCategory::Limit, "{body}");
    }
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs a large stack")]
fn deep_recursion_works() {
    gives(
        "<xsl:template match='/' name='t'><xsl:param name='n' select='20000'/><xsl:if test='$n gt 0'><xsl:call-template name='t'><xsl:with-param name='n' select='$n - 1'/></xsl:call-template></xsl:if><xsl:if test='$n = 0'>end</xsl:if></xsl:template>",
        "<r/>",
        "end",
    );
}

#[test]
fn calls_at_the_end_of_templates() {
    // They take no stack.
    let count = "<xsl:call-template name='t'><xsl:with-param name='n' select='$n - 1'/><xsl:with-param name='s' select='$s + $n'/></xsl:call-template>";
    let sheet = format!(
        "<xsl:template match='/' name='t'><xsl:param name='n' select='100000'/><xsl:param name='s' select='0'/>\
         <xsl:if test='$n mod 50000 = 0'>.</xsl:if>\
         <xsl:choose><xsl:when test='$n = 0'>{{$s}}</xsl:when><xsl:otherwise>{count}</xsl:otherwise></xsl:choose></xsl:template>"
    );
    gives(&sheet, "<r/>", "...5000050000");
    // Only where nothing follows, and the results stay where they belong.
    gives(
        "<xsl:template match='/'><a><xsl:call-template name='t'/></a><xsl:call-template name='t'/></xsl:template>\
         <xsl:template name='t'><xsl:param name='n' select='2' tunnel='yes'/><b n='{$n}'/><xsl:if test='$n > 0'>\
         <xsl:call-template name='t'><xsl:with-param name='n' select='$n - 1' tunnel='yes'/></xsl:call-template></xsl:if></xsl:template>",
        "<r/>",
        "<a><b n=\"2\"/><b n=\"1\"/><b n=\"0\"/></a><b n=\"2\"/><b n=\"1\"/><b n=\"0\"/>",
    );
    // The result has the type of the template that declares one.
    let typed = "<xsl:template match='/' as='xs:integer'><xsl:call-template name='t'/></xsl:template>\
                 <xsl:template name='t'><xsl:sequence select='\"x\"'/></xsl:template>";
    common::fails(typed, "<r/>", "XTTE0505");
    // Without end.
    let endless = "<xsl:template match='/' name='t'><xsl:call-template name='t'/></xsl:template>";
    let limits = EvaluationLimits::default().max_steps(100_000);
    assert_eq!(category(endless, limits), ErrorCategory::Limit);
}

#[test]
fn steps() {
    let limits = || EvaluationLimits::default().max_steps(10_000);
    for body in [
        "<xsl:for-each select='1 to 1000000'><a/></xsl:for-each>",
        "<xsl:iterate select='1 to 1000000'><xsl:next-iteration/></xsl:iterate>",
        "<xsl:for-each-group select='1 to 1000000' group-by='.'/>",
        "<xsl:perform-sort select='1 to 1000000'><xsl:sort/></xsl:perform-sort>",
        "<xsl:variable name='a'><xsl:for-each select='1 to 100'><b/></xsl:for-each></xsl:variable><xsl:for-each select='1 to 1000'><xsl:copy-of select='$a'/></xsl:for-each>",
        "<xsl:evaluate xpath='\"count((1 to 1000000) ! (. + 1))\"'/>",
        "<xsl:try select='count((1 to 1000000) ! (. + 1))'><xsl:catch select='0'/></xsl:try>",
    ] {
        let sheet = format!("<xsl:template match='/'>{body}</xsl:template>");
        assert_eq!(category(&sheet, limits()), ErrorCategory::Limit, "{body}");
    }
    let many = common::sheet(&"<xsl:template match='a[1]'>x</xsl:template>".repeat(500));
    let e = Stylesheet::builder().max_steps(100).compile(&document("main.xsl", &many).root()).unwrap_err();
    assert_eq!(e.category(), ErrorCategory::Limit);
}

#[test]
fn cancelling() {
    let token = CancellationToken::new();
    token.cancel();
    let sheet =
        compile("<xsl:template match='/'><xsl:for-each select='1 to 1000000'>{.}</xsl:for-each></xsl:template>")
            .unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).source(source.root()).cancellation(token.clone()).run();
    assert!(run.into_result().unwrap_err().to_string().contains("NMLT0008"));
    let many = common::sheet(&"<xsl:template match='a[1]'>x</xsl:template>".repeat(2000));
    let compiled = Stylesheet::builder().cancellation(token).compile(&document("main.xsl", &many).root());
    assert!(compiled.unwrap_err().to_string().contains("NMLT0008"));
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs a large stack")]
fn deep_stylesheets_and_sources() {
    let deep = |n: usize| {
        format!("<xsl:template match='/'>{}{}</xsl:template>", "<xsl:if test='1'>".repeat(n), "</xsl:if>".repeat(n))
    };
    gives(&deep(200), "<r/>", "");
    let parse = nimloth_xml::ParseOptions::default().max_depth(200_001);
    let parse = |text: &str| nimloth_xml::parse_str(text, &parse).unwrap().root();
    let error = Stylesheet::builder().compile(&parse(&common::sheet(&deep(150_000)))).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    // Sources are copied and walked without a deep stack.
    let source = parse(&format!("{}x{}", "<a>".repeat(100_000), "</a>".repeat(100_000)));
    let copies = compile("<xsl:template match='/'><xsl:variable name='c'><xsl:copy-of select='.'/></xsl:variable>{count($c//a)}</xsl:template>").unwrap();
    let result = Transformation::new(&copies).source(source.clone()).run().into_result().unwrap();
    assert_eq!(result.principal().serialize().unwrap(), "100000");
    let walks = compile("").unwrap();
    let result = Transformation::new(&walks).source(source).run().into_result();
    assert!(
        result.map_or_else(|e| e.category() == ErrorCategory::Limit, |r| r.principal().serialize().unwrap() == "x")
    );
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn many_threads_share_a_stylesheet() {
    let sheet = compile("<xsl:template match='/'>{sum(//n)}</xsl:template>").unwrap();
    let source = document("in.xml", "<r><n>1</n><n>2</n></r>");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let result = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
                assert_eq!(result.principal().serialize().unwrap(), "3");
            });
        }
    });
}

#[test]
fn keys_that_are_asked_for_again_and_again() {
    // The Muenchian method asks for each group as often as it has members, which
    // must not take time for all of its members each time.
    let items = |count: usize| format!("<r>{}</r>", "<i k='a'/>".repeat(count));
    let declarations = "<xsl:key name='k' match='i' use='@k'/><xsl:template match='/'>\
        {count(r/i[. is key('k', @k)[1]])}</xsl:template>";
    let steps = |count: usize| {
        let source = document("in.xml", &items(count));
        let sheet = compile(declarations).unwrap();
        let run = Transformation::new(&sheet).source(source.root()).run();
        let steps = run.steps();
        assert_eq!(run.into_result().unwrap().principal().serialize().unwrap(), "1");
        steps
    };
    let (few, many) = (steps(200), steps(2000));
    assert!(many < 12 * few, "{few} {many}");
}

#[test]
fn keys_with_several_values_and_in_subtrees() {
    let source = "<r><a><i k='x y'/><i k='y'/></a><b><i k='x'/><i k='z'/></b></r>";
    let key = "<xsl:key name='k' match='i' use='tokenize(@k)'/>";
    for (call, expected) in [
        ("key('k', 'x')", "1 3"),
        ("key('k', ('y', 'x'))", "1 2 3"),
        ("key('k', ('x', 'none'))", "1 3"),
        ("key('k', 'x', r/b)", "3"),
        ("key('k', ('x', 'y'), r/a)", "1 2"),
        ("key('k', 'none')", ""),
        ("key('k', ())", ""),
    ] {
        let template = format!("<xsl:template match='/'>{{{call} ! (count(preceding::i) + 1)}}</xsl:template>");
        gives(&format!("{key}{template}"), source, expected);
    }
}

#[test]
fn keys_obey_the_limit_of_lengths() {
    let key = "<xsl:key name='k' match='i' use='1'/><xsl:template match='/'>{count(key('k', 1))}</xsl:template>";
    let source = document("in.xml", &format!("<r>{}</r>", "<i/>".repeat(50)));
    let sheet = compile(key).unwrap();
    for (length, fits) in [(50, true), (49, false)] {
        let limits = EvaluationLimits::default().max_sequence_length(length);
        let result = Transformation::new(&sheet).source(source.root()).limits(limits).run().into_result();
        assert_eq!(result.is_ok(), fits, "{length}");
    }
}

/// Writing a number takes the more steps the more digits it has, wherever it is written.
#[test]
fn long_numbers_as_text() {
    let sheet = |mode: &str, content: &str| {
        format!(
            "{mode}<xsl:template match='/'><xsl:variable name='n' select='xs:integer(string-join((1 to 5000) ! 7))'/>
             <xsl:for-each select='1 to 400'>{content}</xsl:for-each></xsl:template>"
        )
    };
    let text_only = "<xsl:mode on-no-match='text-only-copy'/>";
    for (mode, content) in [
        ("", "<a><xsl:sequence select='$n'/></a>"),
        ("", "<a><xsl:copy-of select='$n'/></a>"),
        ("", "<a><xsl:value-of select='$n'/></a>"),
        ("", "<xsl:message select='$n'/>"),
        (text_only, "<a><xsl:apply-templates select='$n'/></a>"),
        ("", "<a><xsl:where-populated><xsl:sequence select='$n'/></xsl:where-populated></a>"),
    ] {
        let sheet = sheet(mode, content);
        let limits = |steps| EvaluationLimits::default().max_steps(steps);
        assert_eq!(category(&sheet, limits(300_000)), ErrorCategory::Limit, "{content}");
    }
}
