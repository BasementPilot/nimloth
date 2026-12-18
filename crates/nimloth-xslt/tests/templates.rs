//! Template rules, modes, named templates and parameters (§6, §10).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{f, fails, gives, invalid, local};
use nimloth_xdm::{AtomicValue, Item, Sequence};
use nimloth_xslt::Transformation;

#[test]
fn built_in_rules() {
    gives("", "<a>x<b y='z'>1</b><!--c--><?p i?></a>", "x1");
    let mode = |m: &str| format!("<xsl:mode on-no-match='{m}'/><xsl:template match='b'>B</xsl:template>");
    let source = "<a q='1'>x<b/><!--c--><?p i?></a>";
    gives(&mode("shallow-copy"), source, "<a q=\"1\">xB<!--c--><?p i?></a>");
    gives(&mode("deep-copy"), source, source.replace('\'', "\"").as_str());
    gives(&mode("shallow-skip"), source, "B");
    gives(&mode("deep-skip"), "<a><b/></a>", "");
    gives(&mode("text-only-copy"), source, "xB");
    fails(&mode("fail"), source, "XTDE0555");
    invalid("<xsl:mode on-no-match='other'/>", "XTSE0020");
    gives("<xsl:mode/><xsl:mode/>", "<a>1</a>", "1");
    invalid("<xsl:mode on-no-match='fail'/><xsl:mode on-no-match='deep-skip'/>", "XTSE0545");
    gives("<xsl:mode/><xsl:mode on-no-match='fail' visibility='public' name='m'/>", "<a>1</a>", "1");
}

#[test]
fn rules_by_priority() {
    let rules = "<xsl:template match='*'>1</xsl:template><xsl:template match='a'>2</xsl:template>\
                 <xsl:template match='a[@x]'>3</xsl:template><xsl:template match='a' priority='4'>\
                 <xsl:next-match/>4</xsl:template>";
    gives(rules, "<a/>", "24");
    gives(rules, "<a x=''/>", "34");
    gives(rules, "<b/>", "1");
    // The last of equal ones, unless the mode says that this is an error.
    let equal = "<xsl:template match='a'>1</xsl:template><xsl:template match='a'>2</xsl:template>";
    gives(equal, "<a/>", "2");
    fails(&format!("<xsl:mode on-multiple-match='fail'/>{equal}"), "<a/>", "XTDE0540");
    // Each part of a union is a rule.
    gives("<xsl:template match='a|*'>1<xsl:next-match/></xsl:template>", "<a/>", "11");
}

#[test]
fn modes() {
    gives(
        "<xsl:template match='a'>a<xsl:apply-templates select='.' mode='m'/></xsl:template>\
         <xsl:template match='a' mode='m n'>m<xsl:apply-templates mode='#current'/></xsl:template>\
         <xsl:template match='b' mode='m'>b</xsl:template><xsl:template match='b'>wrong</xsl:template>\
         <xsl:template match='c' mode='#all'>c</xsl:template>",
        "<a><b/><c/></a>",
        "ambc",
    );
    invalid("<xsl:template match='a' mode='#all m'/>", "XTSE0550");
    invalid("<xsl:template match='a' mode='m m'/>", "XTSE0550");
    invalid("<xsl:template mode='m' name='n'/>", "XTSE0500");
    invalid("<xsl:template/>", "XTSE0500");
    // Declared modes.
    let sheet = |rest: &str| {
        format!(
            "<xsl:package name='urn:p' version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>{rest}</xsl:package>"
        )
    };
    let compile = |text: &str| nimloth_xslt::Stylesheet::parse(&sheet(text));
    assert!(compile("<xsl:template match='a' mode='m'/>").unwrap_err().is("XTSE3085"));
    assert!(compile("<xsl:mode name='m'/><xsl:mode/><xsl:template match='a' mode='m'/>").is_ok());
}

#[test]
fn typed_modes() {
    let typed = "<xsl:mode typed='yes'/><xsl:template match='a'>a</xsl:template>";
    fails(typed, "<a/>", "XTTE3100");
    gives(&typed.replace("yes", "no"), "<a/>", "a");
    gives(&typed.replace("yes", "unspecified"), "<a/>", "a");
}

#[test]
fn parameters() {
    let call = |with: &str, param: &str| {
        format!(
            "<xsl:template match='/'><xsl:call-template name='t'>{with}</xsl:call-template></xsl:template>\
             <xsl:template name='t'>{param}[{{$p}}]</xsl:template>"
        )
    };
    let with = "<xsl:with-param name='p' select='1 to 2'/>";
    gives(&call(with, "<xsl:param name='p'/>"), "<a/>", "[1 2]");
    gives(&call("", "<xsl:param name='p' select='7'/>"), "<a/>", "[7]");
    fails(&call("", "<xsl:param name='p' as='xs:date' select='2'/>"), "<a/>", "XTTE0590");
    gives(&call("", "<xsl:param name='p'/>"), "<a/>", "[]");
    gives(&call("", "<xsl:param name='p' as='xs:integer*'/>"), "<a/>", "[]");
    gives(
        &call("<xsl:with-param name='p'><b>3</b></xsl:with-param>", "<xsl:param name='p' as='xs:integer'/>"),
        "<a/>",
        "[3]",
    );
    fails(&call(with, "<xsl:param name='p' as='xs:integer'/>"), "<a/>", "XTTE0590");
    fails(&call("", "<xsl:param name='p' as='xs:integer'/>"), "<a/>", "XTDE0700");
    fails(&call("", "<xsl:param name='p' required='yes'/>"), "<a/>", "XTSE0690");
    invalid(&call(with, "<xsl:variable name='p' select='1'/>"), "XTSE0680");
    invalid(&call(&with.repeat(2), "<xsl:param name='p'/>"), "XTSE0670");
    invalid(&call(with, &"<xsl:param name='p'/>".repeat(2)), "XTSE0580");
    invalid(&call(with, "<xsl:param name='p' select='1' required='yes'/>"), "XTSE0010");
    invalid("<xsl:template name='t'/><xsl:template name='t'/>", "XTSE0660");
    invalid("<xsl:template match='/'><xsl:call-template name='t'/></xsl:template>", "XTSE0650");
    // Rules ignore parameters that they do not have.
    gives(
        "<xsl:template match='/'><xsl:apply-templates><xsl:with-param name='p' select='1'/></xsl:apply-templates></xsl:template>",
        "<a>x</a>",
        "x",
    );
}

#[test]
fn tunnel_parameters() {
    let rules = "<xsl:template match='/'><xsl:apply-templates><xsl:with-param name='t' select='1' tunnel='yes'/>\
                 </xsl:apply-templates></xsl:template><xsl:template match='b'><xsl:param name='t' tunnel='yes' select='0'/>{$t}\
                 <xsl:apply-templates><xsl:with-param name='t' select='$t + 1' tunnel='yes'/></xsl:apply-templates></xsl:template>\
                 <xsl:template match='c'><xsl:param name='t'/>[{$t}]</xsl:template>";
    gives(rules, "<a><b><b><c/></b></b></a>", "12[]");
    fails(
        "<xsl:template match='/'><xsl:param name='t' tunnel='yes' required='yes'/></xsl:template>",
        "<a/>",
        "XTDE0700",
    );
}

#[test]
fn next_match_and_imports() {
    let files = common::files(&[(
        "b.xsl",
        &common::sheet(
            "<xsl:template match='a'>(b<xsl:apply-templates/>)</xsl:template><xsl:template name='n'>bn</xsl:template>",
        ),
    )]);
    let main = "<xsl:import href='b.xsl'/><xsl:template match='a'><xsl:param name='p'/>a<xsl:apply-imports/><xsl:call-template name='n'/></xsl:template>\
                <xsl:template name='n'>an</xsl:template>";
    let sheet = common::compile_with(nimloth_xslt::Stylesheet::builder().resources(files), main).unwrap();
    let source = common::document("in.xml", "<a>x</a>");
    let result = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
    assert_eq!(result.principal().serialize().unwrap(), "a(bx)an");
    // There is no current rule in for-each and in functions.
    fails(
        "<xsl:template match='/'><xsl:for-each select='*'><xsl:next-match/></xsl:for-each></xsl:template>",
        "<a/>",
        "XTDE0560",
    );
    fails(
        "<xsl:template match='/' name='n'><xsl:for-each select='1'><xsl:apply-imports/></xsl:for-each></xsl:template>",
        "<a/>",
        "XTDE0560",
    );
}

#[test]
fn results_of_templates() {
    let as_type = |ty: &str, content: &str| format!("<xsl:template match='/' as='{ty}'>{content}</xsl:template>");
    gives(&as_type("xs:integer", "<xsl:sequence select=\"xs:untypedAtomic('12')\"/>"), "<a/>", "12");
    fails(&as_type("xs:integer", "<xsl:sequence select=\"'x'\"/>"), "<a/>", "XTTE0505");
    fails(&as_type("element()", ""), "<a/>", "XTTE0505");
    // Context items.
    let context = |c: &str| {
        format!(
            "<xsl:template match='/'><xsl:call-template name='t'/></xsl:template><xsl:template name='t'>{c}{{exists(.)}}</xsl:template>"
        )
    };
    gives(&context("<xsl:context-item as='document-node()' use='required'/>"), "<a/>", "true");
    fails(&context("<xsl:context-item as='element()' use='required'/>"), "<a/>", "XTTE0590");
    fails(&context("<xsl:context-item use='absent'/>"), "<a/>", "XPDY0002");
    invalid(&context("<xsl:context-item use='absent' as='item()'/>"), "XTSE3088");
    fails(
        "<xsl:function name='f:f'><xsl:call-template name='t'/></xsl:function><xsl:template name='t'><xsl:context-item use='required'/></xsl:template>\
         <xsl:template match='/'>{f:f()}</xsl:template>",
        "<a/>",
        "XTTE3090",
    );
}

#[test]
fn sorted_selections() {
    let sorted = |sort: &str| {
        format!(
            "<xsl:template match='/*'><xsl:apply-templates select='*'>{sort}</xsl:apply-templates></xsl:template><xsl:template match='n'>{{.}},</xsl:template>"
        )
    };
    let source = "<a><n>10</n><n>9</n><n>b</n><n>A</n></a>";
    gives(&sorted("<xsl:sort/>"), source, "10,9,A,b,");
    gives(&sorted("<xsl:sort data-type='number' order='descending'/>"), source, "10,9,b,A,");
    gives(&sorted("<xsl:sort data-type='number' stable='yes'/>"), source, "b,A,9,10,");
    gives(
        &sorted("<xsl:sort select='string-length()'/><xsl:sort select='.' order='{\"descending\"}'/>"),
        source,
        "b,A,9,10,",
    );
    fails(&sorted("<xsl:sort order='up'/>"), source, "XTSE0020");
    fails(&sorted("<xsl:sort order='{.}'/>"), source, "XTDE0030");
    fails(&sorted("<xsl:sort collation='urn:none'/>"), source, "XTDE1035");
    fails(&sorted("<xsl:sort select='if (. = \"b\") then 1 else \"x\"'/>"), source, "XTDE1030");
    fails(&sorted("<xsl:sort select='1, 2'/>"), source, "XTTE1020");
    invalid(&sorted("<xsl:sort select='1'>x</xsl:sort>"), "XTSE1015");
    invalid(&sorted("<xsl:sort/><xsl:sort stable='yes'/>"), "XTSE1017");
}

#[test]
fn starting() {
    let sheet = common::compile(
        "<xsl:param name='g' select='0'/><xsl:param name='u' as='xs:integer' select='5'/>\
         <xsl:template name='xsl:initial-template'>I{$g}{$u}</xsl:template>\
         <xsl:template name='t'><xsl:param name='p'/>T{$p}</xsl:template>\
         <xsl:template match='a' mode='m'>M</xsl:template>\
         <xsl:function name='f:f' visibility='public' as='xs:integer'><xsl:param name='x' as='xs:integer'/><xsl:sequence select='$x + 1'/></xsl:function>\
         <xsl:function name='f:hidden'><xsl:sequence select='1'/></xsl:function>",
    )
    .unwrap();
    let number = |n: i64| Sequence::one(Item::Atomic(AtomicValue::integer(n)));
    let text = |t: Transformation<'_>| t.run().into_result().and_then(|r| r.principal().serialize());
    let new = || Transformation::new(&sheet);
    assert_eq!(text(new()).unwrap(), "I05");
    assert_eq!(text(new().parameter(local("g"), number(3)).parameter(local("u"), number(4))).unwrap(), "I34");
    assert_eq!(
        text(new().initial_template(local("t")).template_parameter(local("p"), number(2), false)).unwrap(),
        "T2"
    );
    let source = common::document("in.xml", "<a/>");
    assert_eq!(text(new().source(source.root()).initial_mode(Some(local("m")))).unwrap(), "M");
    assert_eq!(text(new().initial_function(f("f"), vec![number(1)])).unwrap(), "2");
    let code = |t: Transformation<'_>, code: &str| {
        let e = text(t).unwrap_err();
        assert!(e.is(code), "{code}: {e}");
    };
    code(new().initial_template(local("x")), "XTDE0040");
    code(new().initial_function(f("f"), vec![]), "XTDE0041");
    code(new().initial_function(f("hidden"), vec![]), "XTDE0041");
    code(new().initial_function(f("f"), vec![Sequence::empty()]), "XPTY0004");
    code(new().initial_mode(Some(local("m"))), "XTDE0044");
    code(new().source(source.root()).initial_mode(Some(local("x"))), "XTDE0045");
    let words = Sequence::one(Item::Atomic(AtomicValue::string("x")));
    code(new().parameter(local("u"), words), "XTTE0590");
}

#[test]
fn global_context() {
    let item = |attributes: &str| {
        format!(
            "<xsl:global-context-item {attributes}/><xsl:variable name='g' select='name(/*)'/><xsl:template match='/'>{{$g}}</xsl:template>"
        )
    };
    gives(&item("as='document-node()' use='required'"), "<a/>", "a");
    fails(&item("as='element()'"), "<a/>", "XTTE0590");
    fails(&item("use='absent'"), "<a/>", "XPDY0002");
    let sheet = common::compile("<xsl:global-context-item use='required'/><xsl:template name='xsl:initial-template'/>")
        .unwrap();
    assert!(Transformation::new(&sheet).run().into_result().unwrap_err().is("XTDE3086"));
}
