//! Limits of steps, stack and time; tests run on small stacks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, document, gives};
use pegnix_functions::EvaluationLimits;
use pegnix_xdm::{CancellationToken, ErrorCategory};
use pegnix_xslt::{Stylesheet, Transformation};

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
fn steps() {
    let limits = || EvaluationLimits { max_steps: 10_000, ..EvaluationLimits::default() };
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
    assert!(run.into_result().unwrap_err().to_string().contains("PGNX0008"));
    let many = common::sheet(&"<xsl:template match='a[1]'>x</xsl:template>".repeat(2000));
    let compiled = Stylesheet::builder().cancellation(token).compile(&document("main.xsl", &many).root());
    assert!(compiled.unwrap_err().to_string().contains("PGNX0008"));
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs a large stack")]
fn deep_stylesheets_and_sources() {
    let deep = |n: usize| {
        format!("<xsl:template match='/'>{}{}</xsl:template>", "<xsl:if test='1'>".repeat(n), "</xsl:if>".repeat(n))
    };
    gives(&deep(200), "<r/>", "");
    let parse = pegnix_xml::ParseOptions { max_depth: 200_001, ..pegnix_xml::ParseOptions::default() };
    let parse = |text: &str| pegnix_xml::parse_str(text, &parse).unwrap().root();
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
