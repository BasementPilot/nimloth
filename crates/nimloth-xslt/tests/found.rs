//! Mistakes that a search for them found. Each case failed before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, compile_with, document, fails, files, gives, run, sheet, yields};
use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, Resources};
use nimloth_xslt::Transformation;

/// Instructions that end an iteration did nothing beside `xsl:on-non-empty`.
#[test]
fn iterations_that_end_beside_conditional_content() {
    let head = "<xsl:on-non-empty><s/></xsl:on-non-empty>";
    yields(
        &format!(
            "<o><xsl:iterate select='1 to 5'>{head}<v>{{.}}</v><xsl:if test='. = 2'><xsl:break/></xsl:if></xsl:iterate></o>"
        ),
        "<r/>",
        "<o><s/><v>1</v><s/><v>2</v></o>",
    );
    yields(
        &format!(
            "<xsl:iterate select='1 to 5'><xsl:param name='t' select='0'/><xsl:on-completion>{{$t}}</xsl:on-completion>\
             {head}<xsl:next-iteration><xsl:with-param name='t' select='$t + .'/></xsl:next-iteration></xsl:iterate>"
        ),
        "<r/>",
        "15",
    );
    yields(
        "<xsl:iterate select='1 to 9'><xsl:on-completion>completed</xsl:on-completion><xsl:choose>\
         <xsl:when test='. = 2'><xsl:on-non-empty>[</xsl:on-non-empty>x<xsl:break>stop</xsl:break></xsl:when>\
         <xsl:otherwise>{.}</xsl:otherwise></xsl:choose></xsl:iterate>",
        "<r/>",
        "1[xstop",
    );
}

/// An error was taken for one of a global variable if there had been one like it.
#[test]
fn errors_like_those_of_global_variables() {
    let global = "<xsl:variable name='g' select='1 div 0'/>";
    let attempt = "<xsl:try select='1 div 0'><xsl:catch select='\"caught\"'/></xsl:try>";
    gives(
        &format!(
            "{global}<xsl:template match='a[$g]'>x</xsl:template>\
             <xsl:template match='/'><o><xsl:apply-templates/>{attempt}</o></xsl:template>"
        ),
        "<a/>",
        "<o>caught</o>",
    );
    gives(
        &format!("{global}<xsl:template match='/'><xsl:message select='$g'/>{attempt}</xsl:template>"),
        "<a/>",
        "caught",
    );
    // Those of the variable itself stay errors of the stylesheet.
    let used = "<xsl:try select='$g'><xsl:catch select='\"caught\"'/></xsl:try>";
    fails(&format!("{global}<xsl:template match='/'>{used}</xsl:template>"), "<a/>", "FOAR0001");
    let through =
        "<xsl:variable name='h' select='$g'/><xsl:function name='f:h'><xsl:sequence select='$h'/></xsl:function>";
    let used = "<xsl:try select='f:h() + 1'><xsl:catch select='\"caught\"'/></xsl:try>";
    fails(&format!("{global}{through}<xsl:template match='/'>{used}</xsl:template>"), "<a/>", "FOAR0001");
    // Inside the value they can be caught.
    let own = "<xsl:variable name='g' as='item()*'><xsl:try select='1 div 0'><xsl:catch select='2'/></xsl:try></xsl:variable>";
    gives(&format!("{own}<xsl:template match='/'>{{$g}}</xsl:template>"), "<a/>", "2");
}

/// An error in a global variable can be caught by the stylesheet that ran the other one.
#[test]
fn errors_of_global_variables_in_other_transformations() {
    let inner = "&lt;xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\">\
                 &lt;xsl:variable name=\"g\" select=\"1 div 0\"/>&lt;xsl:template name=\"xsl:initial-template\">\
                 &lt;xsl:sequence select=\"$g\"/>&lt;/xsl:template>&lt;/xsl:stylesheet>";
    let call = "<xsl:sequence select='transform(map { \"stylesheet-text\": $sheet })?output'/>";
    yields(
        &format!(
            "<xsl:variable name='sheet' as='xs:string'><xsl:text expand-text='no'>{inner}</xsl:text></xsl:variable>\
             <xsl:try>{call}<xsl:catch>caught {{local-name-from-QName($err:code)}}</xsl:catch></xsl:try>"
        ),
        "<r/>",
        "caught FOAR0001",
    );
}

/// The same for a function of the other stylesheet that is called later.
#[test]
fn errors_of_global_variables_in_functions_of_others() {
    let inner = "&lt;xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" xmlns:f=\"urn:f\" \
                 xmlns:xs=\"http://www.w3.org/2001/XMLSchema\">&lt;xsl:variable name=\"g\" select=\"1 div 0\"/>\
                 &lt;xsl:function name=\"f:x\" visibility=\"public\">&lt;xsl:param name=\"a\"/>&lt;xsl:sequence select=\"$g\"/>&lt;/xsl:function>\
                 &lt;xsl:template name=\"xsl:initial-template\" as=\"function(*)\">&lt;xsl:sequence select=\"f:x#1\"/>&lt;/xsl:template>\
                 &lt;/xsl:stylesheet>";
    let options = "map { \"stylesheet-text\": $sheet, \"delivery-format\": \"raw\" }";
    yields(
        &format!(
            "<xsl:variable name='sheet' as='xs:string'><xsl:text expand-text='no'>{inner}</xsl:text></xsl:variable>\
             <xsl:variable name='f' select='transform({options})?output'/>\
             <xsl:try select='$f(1)'><xsl:catch>caught {{local-name-from-QName($err:code)}}</xsl:catch></xsl:try>"
        ),
        "<r/>",
        "caught FOAR0001",
    );
}

/// What patterns remember must not keep all trees of a transformation in memory. The number of trees that are
/// used in turn does not matter for the result.
#[test]
fn patterns_for_many_trees() {
    let rules = "<xsl:mode name='m'/><xsl:template match='x[last()]' mode='m'>{.}</xsl:template>
                 <xsl:template match='x' mode='m'>-</xsl:template>";
    gives(
        &format!(
            "{rules}<xsl:template match='/'><xsl:variable name='t' as='document-node()*'><xsl:for-each select='1 to 20'>
               <xsl:document><x>a</x><x>{{.}}</x></xsl:document></xsl:for-each></xsl:variable>
             <xsl:for-each select='1 to 2'><xsl:apply-templates select='for $i in 1 to 2, $d in $t return $d/x[$i]' mode='m'/>
             </xsl:for-each></xsl:template>"
        ),
        "<r/>",
        &format!("{0}{1}{0}{1}", "-".repeat(20), (1..=20).map(|i| i.to_string()).collect::<String>()),
    );
}

/// The place was that of an instruction before, or none.
#[test]
fn places_beside_conditional_content() {
    let caught = "<xsl:catch>{$err:line-number}</xsl:catch>";
    let rest = "<xsl:sequence\n select='1 div 0'/>";
    yields(
        &format!("<xsl:try>\n<a/>\n<xsl:on-non-empty>x</xsl:on-non-empty>\n<b/>\n{rest}{caught}</xsl:try>"),
        "<r/>",
        "5",
    );
    yields(
        &format!("<o>\n<xsl:try\n select='1 div 0'>{caught}</xsl:try><xsl:on-empty>e</xsl:on-empty></o>"),
        "<r/>",
        "<o>2</o>",
    );
}

/// Several long lists of children were made again and again.
#[test]
fn positions_among_many_children() {
    let rules = "<xsl:template match='/'><xsl:apply-templates select='r/*'/></xsl:template>\
                 <xsl:template match='i[position() = last() + 1]' priority='4'/>\
                 <xsl:template match='*[position() = last() + 1]' priority='3'/>\
                 <xsl:template match='node()[position() = last() + 1]' priority='2'/><xsl:template match='i' priority='1'/>";
    let source = |n: usize| format!("<r>{}</r>", "<i/>".repeat(n));
    let (few, many) = (steps(rules, &source(4000)), steps(rules, &source(36_000)));
    assert!(many.1 < few.1 * 12, "{} and {}", few.1, many.1);
}

/// Descendants are never attributes or namespaces (§5.5.3).
#[test]
fn patterns_of_descendants_and_attributes() {
    for (pattern, expected) in [
        ("a/descendant-or-self::node()", "right"),
        ("a//self::node()", "right"),
        ("descendant-or-self::*//descendant-or-self::node()", "right"),
        ("a/@x/descendant-or-self::node()", "matched"),
        ("a/@x/self::node()", "matched"),
        ("a//@x", "matched"),
    ] {
        gives(
            &format!(
                "<xsl:template match='/'><xsl:apply-templates select='//@*'/></xsl:template>\
                 <xsl:template match='{pattern}' priority='1'>matched</xsl:template>\
                 <xsl:template match='@*' priority='0.2'>right</xsl:template>"
            ),
            "<a x='1'/>",
            expected,
        );
    }
}

#[test]
fn numbers_are_rounded_once() {
    for (value, expected) in [
        ("4503599627370497e0", "4503599627370497"),
        ("\"4503599627370497\"", "4503599627370497"),
        ("0.49999999999999994e0", "0"),
        ("2.5", "3"),
        ("1.4999", "1"),
    ] {
        yields(&format!("<xsl:number value='{value}'/>"), "<r/>", expected);
    }
}

fn steps(declarations: &str, source: &str) -> (String, u64) {
    let sheet = compile(declarations).unwrap();
    let limits = EvaluationLimits::default().max_steps(1 << 40);
    let outcome = Transformation::new(&sheet).limits(limits).source(document("in.xml", source).root()).run();
    let steps = outcome.steps();
    (outcome.into_result().unwrap().principal().serialize().unwrap(), steps)
}

/// The children of a node were listed again for each of them if there was more to match below.
#[test]
fn positions_in_patterns_at_several_levels() {
    let rules = "<xsl:template match='i[last()]'><L/></xsl:template><xsl:template match='t[last()]'/>";
    let source = |n: usize| format!("<r>{}</r>", format!("<i>{}</i>", "<s><t/></s>".repeat(9)).repeat(n));
    let (few, many) = (steps(rules, &source(500)), steps(rules, &source(4000)));
    assert_eq!(few.0, "<L/>");
    assert!(many.1 < few.1 * 10, "{} and {}", few.1, many.1);
}

/// Each name made a pass through the whole tree.
#[test]
fn numbers_of_many_names() {
    let source = |n: usize| format!("<r>{}</r>", (0..n).map(|i| format!("<n{0}/><n{0}/>", i)).collect::<String>());
    for number in ["level='any'", "level='single'", "level='any' from='r'"] {
        let rule = format!(
            "<xsl:template match='/'><xsl:for-each select='r/*'><xsl:number {number}/></xsl:for-each></xsl:template>"
        );
        let (few, many) = (steps(&rule, &source(200)), steps(&rule, &source(1600)));
        assert_eq!(few.0, "12".repeat(200));
        assert!(many.1 < few.1 * 10, "{number}: {} and {}", few.1, many.1);
    }
    yields(
        "<xsl:for-each select='//b | //c'><xsl:number level='any' from='a'/></xsl:for-each>",
        "<r><b/><a><b/><c/><b/></a><b/><a><c/><b/></a></r>",
        "1112311",
    );
}

/// Each item made a pass through its groups, which took no steps.
#[test]
fn many_groups_for_one_item() {
    let start = std::time::Instant::now();
    yields(
        "<xsl:variable name='g' as='xs:integer*'><xsl:for-each-group select='1' group-by='(1 to 100000, 1 to 100000)'>\
         <xsl:sequence select='count(current-group())'/></xsl:for-each-group></xsl:variable>{sum($g)}",
        "<r/>",
        "100000",
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(30));
}

/// The nodes that later predicates see were found again for each node.
#[test]
fn patterns_with_later_positions() {
    let source = |n: usize| format!("<d>{}</d>", "<a x='1'/><a/>".repeat(n));
    for pattern in ["a[@x][1]", "(d/a)[1]", "(a)[1]", "(a[@x] | a)[1]", "a[@x][last()]", "(a[@x])[last()]"] {
        let rules = format!(
            "<xsl:template match='/'><xsl:for-each select='//a'><xsl:apply-templates select='.'/></xsl:for-each></xsl:template>\
             <xsl:template match='{pattern}' priority='1'>{{count(preceding-sibling::a)}}</xsl:template><xsl:template match='a'/>"
        );
        let (few, many) = (steps(&rules, &source(200)), steps(&rules, &source(1600)));
        assert_eq!(few.0, if pattern.contains("last") { "398" } else { "0" }, "{pattern}");
        assert!(many.1 < few.1 * 10, "{pattern}: {} and {}", few.1, many.1);
    }
    // What depends on the node or on variables is not remembered.
    let sheet = |pattern: &str| {
        format!(
            "<xsl:template match='/'><xsl:apply-templates select='//a'/></xsl:template>\
             <xsl:template match='{pattern}' priority='1'>{{@n}}</xsl:template><xsl:template match='a'/>"
        )
    };
    let source = "<d><a n='1'/><a n='2'/><b><a n='3'/><a n='4'/></b></d>";
    gives(&sheet("a[@n = current()/@n][1]"), source, "1234");
    gives(&sheet("(a[@n = current()/@n])[1]"), source, "1234");
    gives(&sheet("a[@n > 1][1]"), source, "23");
    gives(&sheet("(d//a)[position() = (2, 4)]"), source, "24");
    yields(
        "<xsl:variable name='all' select='//a'/><xsl:for-each select='1 to 2'><xsl:variable name='i' select='.'/>\
         <xsl:for-each-group select='$all' group-starting-with='a[@n][$i]'>{current-group()/@n},</xsl:for-each-group>;</xsl:for-each>",
        source,
        "1 2,3 4,;1,2 3,4,;",
    );
}

#[test]
fn remembered_calls() {
    let function = |attributes: &str, body: &str| {
        format!("<xsl:function name='f:s' {attributes}><xsl:param name='q'/>{body}</xsl:function>")
    };
    for (attributes, same) in [
        ("cache='yes'", "true"),
        ("cache='yes' new-each-time='yes'", "false"),
        ("new-each-time='no'", "true"),
        ("cache='yes' new-each-time='maybe'", "true"),
        ("cache='no' new-each-time='yes'", "false"),
    ] {
        let test = "<xsl:template match='/'>{f:s(1) is f:s(1)}</xsl:template>";
        gives(&format!("{}{test}", function(attributes, "<e/>")), "<r/>", same);
    }
    let test = "<xsl:template match='/'>{f:s(QName(\"u\", \"a:x\")), f:s(QName(\"u\", \"b:x\"))}</xsl:template>";
    gives(&format!("{}{test}", function("cache='yes'", "<xsl:sequence select='string($q)'/>")), "<r/>", "a:x b:x");
}

/// Each member had positions of its own.
#[test]
fn positions_in_arrays_without_a_rule() {
    yields_with_rule("[10, (20, 30), [40]]", "[1 4][2 4][3 4][1 1]");
}

fn yields_with_rule(select: &str, expected: &str) {
    gives(
        &format!(
            "<xsl:template match='/'><xsl:apply-templates select='{select}'/></xsl:template>\
             <xsl:template match='.[. instance of xs:integer]'>[{{position(), last()}}]</xsl:template>"
        ),
        "<r/>",
        expected,
    );
}

#[test]
fn keys_give_namespaces_before_attributes() {
    gives(
        "<xsl:key name='k' match='@* | namespace-node()' use='string()'/>\
         <xsl:template match='/'>{key('k', 'u')/name()}</xsl:template>",
        "<d xmlns:p='u' z='u' y='u'/>",
        "p z y",
    );
}

#[test]
fn attributes_that_would_be_declarations() {
    for namespace in ["", "namespace=''"] {
        let content = format!("<o><xsl:attribute name='xmlns' {namespace} select='\"v\"'/></o>");
        fails(&format!("<xsl:template match='/'>{content}</xsl:template>"), "<r/>", "XTDE0855");
    }
}

/// Many nodes for the start, without the whitespace that the stylesheet does not want.
#[test]
fn many_nodes_for_the_start() {
    let rules = "<xsl:strip-space elements='*'/><xsl:template match='i'>{@n}{following-sibling::node()[1]/name()}</xsl:template>
        <xsl:template match='@n'>[{.}{../count(node())}]</xsl:template><xsl:template match='text()'>({.})</xsl:template>";
    let start = std::time::Instant::now();
    let run = |select: &str, source: &str| {
        let sheet = compile(rules).unwrap();
        let source = document("in.xml", source);
        let expression = nimloth_xpath::compile(select, &nimloth_xpath::StaticContext::default()).unwrap();
        let mut context = nimloth_xpath::DynamicContext::new();
        context.set_context_item(Some(nimloth_xdm::Item::Node(source.root())));
        let nodes = expression.evaluate(&context).unwrap();
        Transformation::new(&sheet).selection(nodes).run().into_result().unwrap().principal().serialize().unwrap()
    };
    let source = "<r> <i n='1'> </i> <j/> t <!--c--> <i n='2'>x</i> </r>";
    assert_eq!(run("//i, //i/@n, //text(), //i[1]", source), "1j2[10][21]( t )(x)1j");
    assert_eq!(run("//i[2]", source), "2");
    let many = format!("<r>{}</r>", "<i n='1'/> ".repeat(40_000));
    assert_eq!(run("/r/i", &many).len(), 40_000 * 2 - 1);
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

/// Definitions that use each other several times took twice as long for each level.
#[test]
fn definitions_that_share_others() {
    let ladder = |make: &dyn Fn(&str, &str) -> String| {
        let level = |i: usize| {
            let used = if i < 60 { format!("a{0} b{0}", i + 1) } else { String::new() };
            make(&format!("a{i}"), &used) + &make(&format!("b{i}"), &used)
        };
        (0..=60).map(level).collect::<String>()
    };
    let start = std::time::Instant::now();
    let maps = ladder(&|name, used| {
        format!(
            "<xsl:character-map name='{name}' use-character-maps='{used}'>
             <xsl:output-character character='x' string='{name}'/></xsl:character-map>"
        )
    });
    let output = "<xsl:output use-character-maps='c' omit-xml-declaration='yes'/>";
    let order =
        "<xsl:character-map name='c' use-character-maps='a0 a1'><xsl:output-character character='y' string='Y'/>
                 </xsl:character-map>";
    gives(&format!("{maps}{output}{order}<xsl:template match='/'>xy</xsl:template>"), "<r/>", "a1Y");
    let sets = ladder(&|name, used| format!("<xsl:attribute-set name='{name}' use-attribute-sets='{used}'/>"));
    let sheet =
        compile(&format!("{sets}<xsl:template match='/'><o xsl:use-attribute-sets='a0'/></xsl:template>")).unwrap();
    let source = document("in.xml", "<r/>");
    let limits = EvaluationLimits::default().max_steps(100_000);
    let outcome = Transformation::new(&sheet).limits(limits).source(source.root()).run();
    assert_eq!(outcome.into_result().unwrap_err().category(), nimloth_xdm::ErrorCategory::Limit);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// What a function says that is called after its transformation.
#[test]
fn messages_of_functions_that_leave() {
    let sheet = |messages: &str| {
        let inner = "&lt;xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" xmlns:f=\"urn:f\">\
             &lt;xsl:function name=\"f:g\">&lt;xsl:param name=\"a\"/>&lt;xsl:message select=\"$a\"/>&lt;xsl:sequence select=\"$a\"/>&lt;/xsl:function>\
             &lt;xsl:template name=\"xsl:initial-template\" as=\"function(*)\">&lt;xsl:message>first&lt;/xsl:message>&lt;xsl:sequence select=\"f:g#1\"/>&lt;/xsl:template>\
             &lt;/xsl:stylesheet>";
        format!(
            "<xsl:variable name='sheet' as='xs:string'><xsl:text expand-text='no'>{inner}</xsl:text></xsl:variable>
             <xsl:template match='/'><xsl:variable name='f' select='transform(map {{ \"stylesheet-text\": $sheet,
               \"delivery-format\": \"raw\", \"enable-messages\": {messages} }})?output'/>{{$f(5)}}</xsl:template>"
        )
    };
    let heard = |messages: &str| {
        let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let list = std::sync::Arc::clone(&found);
        let trace = move |value: &nimloth_xdm::Sequence, label: Option<&str>| {
            assert_eq!(label, Some("xsl:message"));
            list.lock().unwrap().push(value.first().unwrap().string_value().unwrap());
        };
        let source = document("in.xml", "<r/>");
        let sheet = compile(&sheet(messages)).unwrap();
        let result = Transformation::new(&sheet).trace(trace).source(source.root()).run().into_result().unwrap();
        assert_eq!(result.principal().serialize().unwrap(), "5");
        found.lock().unwrap().join(" ")
    };
    assert_eq!(heard("true()"), "first 5");
    assert_eq!(heard("false()"), "");
}

#[test]
fn aliases_for_no_namespace() {
    let alias = "<xsl:namespace-alias stylesheet-prefix='f' result-prefix='#default'/>";
    gives(
        &format!("{alias}<xsl:template match='/'><f:o f:e='1' g='2'/></xsl:template>"),
        "<r/>",
        "<o e=\"1\" g=\"2\"/>",
    );
}

#[test]
fn small_mistakes_of_stylesheets() {
    // A quote in a URI in brackets.
    yields("<xsl:variable name='d'><e xmlns=\"http://x/it's\">7</e></xsl:variable>{$d/Q{http://x/it's}e}", "<r/>", "7");
    yields("{\"Q{\"}{'}Q'}", "<r/>", "Q{}Q");
    // A method replaces one that is not known.
    gives(
        "<xsl:output name='q' method='f:foo' omit-xml-declaration='yes'/>
         <xsl:template match='/'><xsl:result-document format='q' method='xml'><o/></xsl:result-document></xsl:template>",
        "<r/>",
        "<o/>",
    );
    let params: String = (0..25).map(|i| format!("<xsl:param name='p{i}'/>")).collect();
    gives(
        &format!(
            "<xsl:function name='f:big'>{params}</xsl:function><xsl:template match='/'>\
             {{function-available('f:big'), function-available('f:big', 25), function-available('f:small')}}</xsl:template>"
        ),
        "<r/>",
        "true true false",
    );
    fails("<xsl:template match='/'><xsl:value-of __select='1'/></xsl:template>", "<r/>", "XTSE0090");
    let transform = |version: &str| {
        format!(
            "<xsl:variable name='s' as='element()'><out xsl:version='3.0'/></xsl:variable>\
             <xsl:variable name='s'><xsl:text expand-text='no'>&lt;o xsl:version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\"/></xsl:text></xsl:variable>\
             <xsl:sequence select='transform(map {{ \"stylesheet-text\": string($s), \"source-node\": /,
               \"requested-properties\": map {{ xs:QName(\"xsl:version\"): {version} }} }})?output'/>"
        )
    };
    yields(&transform("3.0"), "<r/>", "<o/>");
    yields(&transform("\"2.0\""), "<r/>", "<o/>");
    yields(&transform("\"4.0\""), "<r/>", "<o/>");
}

/// Global variables have one value for a transformation, also for functions that are called after it.
#[test]
fn global_variables_of_functions_that_leave() {
    let inner = "&lt;xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" xmlns:f=\"urn:f\">\
         &lt;xsl:strip-space elements=\"*\"/>\
         &lt;xsl:variable name=\"g\">&lt;a/>&lt;/xsl:variable>&lt;xsl:variable name=\"d\" select=\"doc(&amp;#34;http://example.com/d.xml&amp;#34;)\"/>\
         &lt;xsl:variable name=\"sum\" select=\"sum((1 to 100000) ! (. + 1))\"/>\
         &lt;xsl:function name=\"f:g\">&lt;xsl:sequence select=\"$g\"/>&lt;/xsl:function>\
         &lt;xsl:function name=\"f:d\">&lt;xsl:sequence select=\"$d\"/>&lt;/xsl:function>\
         &lt;xsl:function name=\"f:e\">&lt;xsl:sequence select=\"doc(&amp;#34;http://example.com/d.xml&amp;#34;)\"/>&lt;/xsl:function>\
         &lt;xsl:function name=\"f:sum\">&lt;xsl:sequence select=\"$sum\"/>&lt;/xsl:function>\
         &lt;xsl:template name=\"xsl:initial-template\" as=\"function(*)*\">&lt;xsl:sequence select=\"f:g#0, f:d#0, f:e#0, f:sum#0\"/>&lt;/xsl:template>\
         &lt;/xsl:stylesheet>";
    let text = format!(
        "<xsl:variable name='sheet' as='xs:string'><xsl:text expand-text='no'>{inner}</xsl:text></xsl:variable>
         <xsl:template match='/'><xsl:variable name='f' select='transform(map {{ \"stylesheet-text\": $sheet,
           \"delivery-format\": \"raw\" }})?output'/>{{$f[1]() is $f[1](), count(($f[1](), $f[1]())/.), $f[2]() is $f[3](),
           $f[3]() is $f[3](), distinct-values((1 to 100) ! $f[4]())}}</xsl:template>"
    );
    let sheet = compile(&text).unwrap();
    let source = document("in.xml", "<r/>");
    let outcome = Transformation::new(&sheet)
        .resources(common::files(&[("d.xml", "<d> <e/> </d>")]))
        .limits(EvaluationLimits::default().max_steps(2_000_000))
        .source(source.root())
        .run();
    let result = outcome.into_result().unwrap().principal().serialize().unwrap();
    assert_eq!(result, "true 1 true true 5000150000");
}

/// A prefix that an element has from outside belongs to its attributes as soon as one uses it.
#[test]
fn prefixes_from_outside() {
    let attribute = |name: &str, uri: &str, value: usize| {
        format!("<xsl:attribute name='{name}' namespace='{uri}' select='{value}'/>")
    };
    let element = |second: &str| {
        let attributes = attribute("a", "U1", 1) + &attribute(second, "U2", 2);
        format!("<out xmlns:p='U1'><xsl:element name='el'>{attributes}</xsl:element></out>")
    };
    yields(&element("p:a"), "<r/>", "<out xmlns:p=\"U1\"><el xmlns:p_0=\"U2\" p:a=\"1\" p_0:a=\"2\"/></out>");
    yields(&element("p:b"), "<r/>", "<out xmlns:p=\"U1\"><el xmlns:p_0=\"U2\" p:a=\"1\" p_0:b=\"2\"/></out>");
}

/// §14.2.2, §15.6.2: untyped keys are strings.
#[test]
fn keys_of_groups_are_strings() {
    let source = "<r><i k='1'/><i k='2'/></r>";
    for by in ["group-by", "group-adjacent"] {
        let test = "current-grouping-key() instance of xs:string";
        yields(
            &format!("<xsl:for-each-group select='r/i' {by}='@k'>{{{test}}} </xsl:for-each-group>"),
            source,
            "true true ",
        );
    }
    common::refuses(
        "<xsl:for-each-group select='r/i' group-by='@k'>{current-grouping-key() + 1}</xsl:for-each-group>",
        source,
        "XPTY0004",
    );
    let merge = |action: &str| {
        format!(
            "<xsl:merge><xsl:merge-source select='r/i'><xsl:merge-key select='@k'/></xsl:merge-source>\
             <xsl:merge-action>{action}</xsl:merge-action></xsl:merge>"
        )
    };
    yields(&merge("{current-merge-key() instance of xs:string} "), source, "true true ");
    // §15.6: attribute sets are called.
    for (call, code) in [("current-merge-key()", "XTDE3510"), ("count(current-merge-group())", "XTDE3480")] {
        let set = format!("<xsl:attribute-set name='s'><xsl:attribute name='x' select='{call}'/></xsl:attribute-set>");
        let rule = merge("<o xsl:use-attribute-sets='s'/>");
        fails(&format!("{set}<xsl:template match='/'>{rule}</xsl:template>"), source, code);
    }
}

/// §6.6.2: sort keys are in the unnamed mode.
#[test]
fn the_mode_in_sort_keys() {
    let sort = "<xsl:sort><xsl:apply-templates select='.' mode='#current'/></xsl:sort>";
    gives(
        &format!(
            "<xsl:template match='/'><xsl:apply-templates select='r' mode='m'/></xsl:template>\
             <xsl:template match='r' mode='m'><xsl:for-each select='i'>{sort}{{@k}}</xsl:for-each>|\
             <xsl:for-each-group select='i' group-by='@k'>{sort}{{@k}}</xsl:for-each-group></xsl:template>\
             <xsl:template match='i'>{{@k}}</xsl:template><xsl:template match='i' mode='m'>{{-@k}}</xsl:template>"
        ),
        "<r><i k='2'/><i k='3'/><i k='1'/></r>",
        "123|123",
    );
}

/// §9.7: static expressions have a context of their own. Other variables do not slow them down.
#[test]
fn static_expressions() {
    let value = |head: &str, test: &str| {
        let text = common::sheet(&format!(
            "<xsl:template match='/'>x<xsl:text use-when=\"{test}\">y</xsl:text></xsl:template>"
        ));
        let text = text.replacen("version='3.0'", head, 1);
        let builder = nimloth_xslt::Stylesheet::builder();
        let sheet = builder.compile(&document("s.xsl", &text).root());
        sheet.and_then(|sheet| {
            let source = document("in.xml", "<r/>");
            Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
        })
    };
    assert!(value("version='1.0'", "'1' = 1").unwrap_err().is("XPTY0004"));
    let ignoring = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
    assert_eq!(value(&format!("version='3.0' default-collation='{ignoring}'"), "'A' = 'a'").unwrap(), "x");
    let many: String = (0..4_000).map(|i| format!("<xsl:variable name='v{i}' static='yes' select='{i}'/>")).collect();
    let last =
        "<xsl:variable name='w' static='yes' select='$v7 + $ v3999'/><xsl:template match='/'>{$w}</xsl:template>";
    let start = std::time::Instant::now();
    gives(&(many + last), "<r/>", "4006");
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// §6.5: a pattern of one step has the priority of its node test on every axis.
#[test]
fn priorities_of_one_step() {
    let first = |pattern: &str| {
        let text = format!(
            "<xsl:template match='/' priority='9'><xsl:apply-templates select='//foo'/></xsl:template><xsl:template match='{pattern}'>P</xsl:template><xsl:template match='foo' priority='0.2'>F</xsl:template>"
        );
        common::run(&text, "<a><foo/></a>").unwrap()
    };
    for low in [
        "foo",
        "child::foo",
        "descendant::foo",
        "descendant-or-self::foo",
        "self::foo",
        "descendant::*",
        "descendant::node()",
    ] {
        assert_eq!(first(low), "F", "{low}");
    }
    for high in ["//foo", "a/foo", "a//foo", "foo[1]", "descendant::foo[1]", "a/descendant::foo", "//descendant::foo"] {
        assert_eq!(first(high), "P", "{high}");
    }
}

/// §17.1: an empty sequence is the empty string, which an expression can match.
#[test]
fn analysis_of_nothing() {
    let analyze = |regex: &str| {
        format!(
            "<xsl:analyze-string select='()' regex='{regex}'><xsl:matching-substring>[{{.}}]</xsl:matching-substring>\
             <xsl:non-matching-substring>-{{.}}-</xsl:non-matching-substring></xsl:analyze-string>"
        )
    };
    yields(&format!("<o>{}</o>", analyze("a?")), "<r/>", "<o>[]</o>");
    yields(&format!("<o>{}</o>", analyze("a")), "<r/>", "<o/>");
}

/// §20.2.2: in composite keys NaN equals NaN, as in deep-equal, but not in others.
#[test]
fn keys_that_are_not_numbers() {
    gives(
        "<xsl:key name='c' composite='yes' match='b' use='@a, number(@b)'/><xsl:key name='s' match='b' use='number(@b)'/>\
         <xsl:template match='/'>{count(key('c', ('x', number('-'))))} {count(key('s', number('-')))}</xsl:template>",
        "<a><b a='x' b='y'/></a>",
        "1 0",
    );
}

/// §12.3: a token that is not supported stands for 1.
#[test]
fn tokens_of_digits_and_letters() {
    for (format, expected) in [
        ("1a", "1.12"),
        ("a1", "1.12"),
        ("1st", "1.12"),
        ("01", "01.12"),
        ("(1a.b1)", "(1.12)"),
        ("a", "a.l"),
        ("1-a", "1-l"),
    ] {
        yields(&format!("<xsl:number value='1, 12' format='{format}'/>"), "<r/>", expected);
    }
}

/// §13.1.2: numbers of several types are compared as values of one.
#[test]
fn sorting_numbers_of_several_types() {
    yields(
        "<xsl:variable name='s' as='item()*'><xsl:perform-sort select='9007199254740993, 9007199254740992, 5e0'><xsl:sort select='.'/>\
         </xsl:perform-sort></xsl:variable>{$s}",
        "<r/>",
        "5 9007199254740993 9007199254740992",
    );
    yields(
        "<xsl:variable name='s' as='item()*'><xsl:perform-sort select='9007199254740993, 9007199254740992, 5'><xsl:sort select='.'/>\
         </xsl:perform-sort></xsl:variable>{$s}",
        "<r/>",
        "5 9007199254740992 9007199254740993",
    );
    yields(
        "<xsl:for-each select='3e0, xs:float(\"NaN\"), (), 1.5'><xsl:sort select='.' order='descending'/>{.} </xsl:for-each>",
        "<r/>",
        "3 1.5 NaN ",
    );
}

/// §11.9.1: children of an element with `inherit-namespaces="no"` do not get what the outer elements have for its prefixes.
#[test]
fn namespaces_that_are_not_inherited() {
    let content = "<xsl:element name='o'><xsl:namespace name='p'>urn:1</xsl:namespace><xsl:namespace name='q'>urn:q</xsl:namespace>\
         <xsl:element name='r' inherit-namespaces='no'><xsl:namespace name='p'>urn:2</xsl:namespace><j/></xsl:element></xsl:element>";
    yields(
        &format!("<xsl:variable name='t'>{content}</xsl:variable>{{count(in-scope-prefixes($t//j)[. = 'p'])}}"),
        "<r/>",
        "0",
    );
    yields(content, "<r/>", "<o xmlns:p=\"urn:1\" xmlns:q=\"urn:q\"><r xmlns:p=\"urn:2\"><j/></r></o>");
}

/// Patterns with keys and variables looked at everything for each node.
#[test]
fn patterns_with_keys_and_variables() {
    let rows: String = (0..20_000).map(|i| format!("<i n='{}'/>", i % 7)).collect();
    let source = format!("<a>{rows}</a>");
    let start = std::time::Instant::now();
    let matched = (0..20_000).filter(|i| i % 7 == 3).count().to_string();
    let count = "<xsl:template match='/'><xsl:variable name='r'><xsl:apply-templates select='a/i'/></xsl:variable>{string-length($r)}</xsl:template>";
    gives(
        &format!(
            "{count}<xsl:key name='k' match='i' use='@n'/><xsl:template match='i'/><xsl:template match=\"key('k', '3')\">x</xsl:template>"
        ),
        &source,
        &matched,
    );
    gives(
        &format!(
            "{count}<xsl:variable name='g' select=\"//i[@n = '3']\"/><xsl:template match='i'/><xsl:template match='$g'>x</xsl:template>"
        ),
        &source,
        &matched,
    );
    // What is below them, and nodes of other trees.
    gives(
        "<xsl:variable name='g' select='//b'/><xsl:template match='$g/c'>[{.}]</xsl:template><xsl:template match='$g//d'>({.})</xsl:template>\
         <xsl:template match='/'><xsl:variable name='o'><b><c>4</c></b></xsl:variable><xsl:apply-templates select='//c, //d, $o//c'/></xsl:template>",
        "<a><b><c>1</c><e><d>2</d></e></b><c>3</c></a>",
        "[1]3(2)4",
    );
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

/// §25.1: text that a transformation writes cannot be read by it, and the other way round.
#[test]
fn texts_that_are_written_and_read() {
    let files = common::files(&[("t.txt", "old"), ("t.json", "{\"a\": 1}")]);
    let run = |content: &str| {
        let text = format!("<xsl:template match='/'>{content}</xsl:template>");
        let sheet = common::compile_with(nimloth_xslt::Stylesheet::builder().resources(files.clone()), &text).unwrap();
        let source = document("in.xml", "<r/>");
        let run = Transformation::new(&sheet).source(source.root()).resources(files.clone());
        run.output_uri(&format!("{}out.xml", common::BASE)).run().into_result()?.principal().serialize()
    };
    let write = |name: &str| format!("<xsl:result-document href='{name}'><n/></xsl:result-document>");
    for read in [
        "unparsed-text('t.txt')",
        "unparsed-text-lines('t.txt')",
        "string(unparsed-text-available('t.txt')), unparsed-text('t.txt')",
    ] {
        let read = format!("<xsl:value-of select=\"{read}\"/>");
        assert!(run(&format!("{}{read}", write("t.txt"))).unwrap_err().is("XTDE1500"), "{read}");
        assert!(run(&format!("{read}{}", write("t.txt"))).unwrap_err().is("XTDE1500"), "{read}");
        assert_eq!(run(&format!("{read}{}", write("other.txt"))).unwrap().trim_start_matches("true "), "old");
    }
    assert!(run(&format!("{}{{json-doc('t.json')?a}}", write("t.json"))).unwrap_err().is("XTDE1500"));
    assert_eq!(run("{json-doc('t.json')?a}").unwrap(), "1");
}

/// Another result can have the place of one that an error has undone.
#[test]
fn results_after_an_error() {
    let text = "<xsl:template match='/'><xsl:try><xsl:sequence><xsl:result-document href='a.xml'><x>{1 div 0}</x></xsl:result-document></xsl:sequence>\
         <xsl:catch/></xsl:try><xsl:result-document href='a.xml'><y/></xsl:result-document></xsl:template>";
    let sheet = compile(text).unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).source(source.root()).output_uri("http://example.com/out.xml").run();
    assert_eq!(run.into_result().unwrap().secondary().len(), 1);
    fails(
        "<xsl:template match='/'><xsl:for-each select='1 to 2'><xsl:result-document href='a.xml'><y/></xsl:result-document></xsl:for-each></xsl:template>",
        "<r/>",
        "XTDE1490",
    );
}

/// §5.5.4: an error in a pattern means that it does not match. It is told, once for each pattern.
#[test]
fn errors_in_patterns() {
    let text = "<xsl:template match='i[1 div xs:integer(@n) = 1]'>one</xsl:template><xsl:template match='i'>[{@n}]</xsl:template>";
    let sheet = compile(text).unwrap();
    let source = document("in.xml", "<a><i n='0'/><i n='1'/><i n='x'/></a>");
    let run = Transformation::new(&sheet).source(source.root()).run();
    let warnings: Vec<String> = run.warnings().iter().map(ToString::to_string).collect();
    assert!(!warnings.is_empty() && warnings[0].contains("FOAR0001"), "{warnings:?}");
    assert_eq!(run.into_result().unwrap().principal().serialize().unwrap(), "[0]one[x]");
}

/// What the host sets last is what counts.
#[test]
fn choices_of_the_host_that_replace_others() {
    let sheet = compile(
        "<xsl:template match='/'><xsl:param name='p' select='0'/><xsl:param name='t' tunnel='yes' select='0'/>{name(*)}{$p}{$t}</xsl:template>",
    )
    .unwrap();
    let files = common::files(&[("a.xml", "<a/>")]);
    let uri = format!("{}a.xml", common::BASE);
    let other = document("b.xml", "<b/>");
    let new = || Transformation::new(&sheet).resources(files.clone());
    let text = |run: Transformation<'_>| run.run().into_result().unwrap().principal().serialize().unwrap();
    assert_eq!(text(new().source_uri(&uri)), "a00");
    assert_eq!(text(new().source(other.root()).source_uri(&uri)), "a00");
    assert_eq!(text(new().source_uri(&uri).source(other.root())), "b00");
    let selection = nimloth_xdm::Sequence::one(nimloth_xdm::Item::Node(other.root()));
    assert_eq!(text(new().source_uri(&uri).selection(selection)), "b00");
    let value = |n: i32| nimloth_xdm::Sequence::from(nimloth_xdm::AtomicValue::from(n));
    let name = nimloth_xdm::QName::local;
    let run = new().source(other.root());
    let run = run.template_parameter(name("p"), value(1), false).template_parameter(name("p"), value(2), false);
    let run = run.template_parameter(name("t"), value(3), true).template_parameter(name("t"), value(4), true);
    assert_eq!(text(run), "b24");
}

/// It is no error if the stylesheet lacks a parameter (§9.5), but often a mistake.
#[test]
fn parameters_that_the_stylesheet_lacks() {
    let sheet = compile(
        "<xsl:param name='a'/><xsl:param name='s' static='yes' select='1'/><xsl:variable name='v' select='1'/><xsl:template match='/'>{$a}</xsl:template>",
    )
    .unwrap();
    let source = document("in.xml", "<r/>");
    let run = ["a", "s", "v", "x"].into_iter().fold(Transformation::new(&sheet).source(source.root()), |run, name| {
        run.parameter(nimloth_xdm::QName::local(name), nimloth_xdm::Sequence::from(nimloth_xdm::AtomicValue::from(7)))
    });
    let outcome = run.run();
    assert_eq!(outcome.warnings(), ["the stylesheet has no parameter v", "the stylesheet has no parameter x"]);
    assert_eq!(outcome.into_result().unwrap().principal().serialize().unwrap(), "7");
}

/// Numbers next to a position are none (they were rounded in patterns).
#[test]
fn positions_in_patterns() {
    let positions = ["1", "1.0", "1e0", "0.99999999999999999999", "1.00000000000000000001", "1.5", "0", "-1", "2"];
    for (position, expected) in
        positions.iter().zip(["[a]bc", "[a]bc", "[a]bc", "abc", "abc", "abc", "abc", "abc", "a[b]c"])
    {
        gives(
            &format!("<xsl:template match='i[{position}]'>[{{.}}]</xsl:template>"),
            "<r><i>a</i><i>b</i><i>c</i></r>",
            expected,
        );
    }
}

/// What cannot be computed is not tried again for every use.
#[test]
fn values_that_fail_again_and_again() {
    let rows = |last: &str| format!("<a>{}<b>{last}</b></a>", "<b>2020-01-01</b>".repeat(4000));
    let start = std::time::Instant::now();
    let count = "<xsl:template match='/'><xsl:variable name='r'><xsl:apply-templates select='a/b'/></xsl:variable>{string-length($r)}</xsl:template>\
                 <xsl:template match='b'>-</xsl:template>";
    let key = "<xsl:key name='k' match='b' use='xs:date(.)'/><xsl:variable name='day' select='xs:date(\"2020-01-01\")'/><xsl:template match=\"key('k', $day)\">xx</xsl:template>";
    gives(&format!("{count}{key}"), &rows("x"), "4001");
    gives(&format!("{count}{key}"), &rows("2020-01-02"), "8001");
    let global = "<xsl:variable name='g' select='//b ! xs:date(.)'/><xsl:template match='b[$g = xs:date(\"2020-01-01\")]'>xx</xsl:template>";
    gives(&format!("{count}{global}"), &rows("x"), "4001");
    let attempts = "<xsl:variable name='g' select='//b ! xs:date(.)'/><xsl:function name='f:g'><xsl:sequence select='count(key(\"k\", \"1\", $d))'/></xsl:function>\
                    <xsl:variable name='d' select='/'/><xsl:key name='k' match='b' use='xs:date(.)'/>\
                    <xsl:template match='/'><xsl:value-of separator=''><xsl:for-each select='1 to 3000'>\
                    <xsl:try select='f:g()'><xsl:catch select='\"e\"'/></xsl:try></xsl:for-each></xsl:value-of></xsl:template>";
    gives(attempts, &rows("x"), &"e".repeat(3000));
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    // That something depends on itself is an error of the stylesheet, however often it is needed.
    fails(
        "<xsl:function name='f:a'><xsl:try select='$a'><xsl:catch select='0'/></xsl:try></xsl:function><xsl:variable name='a' select='f:a() + 1'/>\
         <xsl:template match='/'>{$a}</xsl:template>",
        "<r/>",
        "XTDE0640",
    );
}

/// §5.5.3: predicates count the nodes of a variable in the order that they have there.
#[test]
fn positions_among_the_nodes_of_variables() {
    let both = |select: &str, pattern: &str, expected: &str| {
        let variable = format!("<xsl:variable name='w' select='{select}'/>");
        let global = format!(
            "{variable}<xsl:template match='{pattern}'>[{{name()}}]</xsl:template><xsl:template match='/'><xsl:apply-templates select='r/*'/></xsl:template>"
        );
        gives(&global, "<r><b/><c/><d/></r>", expected);
        // Every node that matches begins a group. The first one begins one anyway, so another is before it.
        let local = format!(
            "<xsl:template match='/'>{variable}<xsl:variable name='o' as='xs:string*'><xsl:for-each-group select='r, r/*' group-starting-with='{pattern}'>\
             <xsl:sequence select='name()[. ne \"r\"] ! concat(\"[\", ., \"]\")'/></xsl:for-each-group></xsl:variable>{{string-join($o)}}</xsl:template>"
        );
        gives(&local, "<r><b/><c/><d/></r>", expected);
    };
    both("//c, //b", "$w[1]", "[c]");
    both("//c, //b", "$w[2]", "[b]");
    both("//b, //b", "$w[2]", "[b]");
    both("//b, //b", "$w[3]", "");
    both("//d, //c, //b", "$w[last()]", "[b]");
    both("//d, //c, //b", "($w)[position() lt 3]", "[c][d]");
    both("//d, //c, //b", "$w[self::c or self::b][1]", "[c]");
    // The nodes of a union are in document order.
    both("//d, //c", "($w | //b)[1]", "[b]");
    // Paths that lead to other trees.
    let across = |places: &str| {
        format!(
            "<xsl:variable name='v' select='{places}'/><xsl:variable name='t'><b/></xsl:variable><xsl:variable name='w' select='$t/b'/>\
             <xsl:template match='$v/($w)'>yes</xsl:template><xsl:template match='b'>no</xsl:template>\
             <xsl:template match='/'><xsl:apply-templates select='$w'/></xsl:template>"
        )
    };
    gives(&across("//c"), "<r><c/></r>", "yes");
    gives(&across("//e"), "<r><c/></r>", "no");
}

const UNIONS: &str = "<xsl:import-schema><xs:schema><xs:simpleType name='word'><xs:restriction base='xs:string'><xs:pattern value='\\S+'/></xs:restriction></xs:simpleType>\
    <xs:simpleType name='U'><xs:union memberTypes='word xs:integer'/></xs:simpleType><xs:attribute name='g' type='U'/>\
    <xs:simpleType name='N'><xs:union memberTypes='xs:integer xs:QName'/></xs:simpleType><xs:simpleType name='L'><xs:list itemType='xs:QName'/></xs:simpleType>\
    <xs:simpleType name='M'><xs:union memberTypes='xs:date'><xs:simpleType><xs:list itemType='xs:QName'/></xs:simpleType></xs:union></xs:simpleType>\
    </xs:schema></xsl:import-schema>";

/// §25.4: the member of a union that accepts the value is its type, whatever another one says about the normalized text.
#[test]
fn attributes_with_types_that_are_unions() {
    for made in [
        "<xsl:attribute name='a' type='U' select='\" 1 \"'/>",
        "<xsl:attribute name='g' validation='strict' select='\" 1 \"'/>",
        "<xsl:attribute name='g' validation='lax' select='\" 1 \"'/>",
        "<xsl:copy-of select='$s/r/@a' type='U'/>",
        "<xsl:for-each select='$s/r/@a'><xsl:copy type='U'/></xsl:for-each>",
    ] {
        gives(
            &format!(
                "{UNIONS}<xsl:template match='/'><xsl:variable name='s'><r a=' 1 '/></xsl:variable><xsl:variable name='x' as='attribute()'>{made}</xsl:variable>\
                 {{data($x) instance of xs:integer}} {{data($x) + 1}} {{$x instance of attribute(*, U)}}</xsl:template>"
            ),
            "<r/>",
            "true 2 true",
        );
    }
    let word = "<xsl:attribute name='a' type='U' select='\"1\"'/>";
    gives(
        &format!(
            "{UNIONS}<xsl:template match='/'><xsl:variable name='x' as='attribute()'>{word}</xsl:variable>{{data($x) instance of xs:string}}</xsl:template>"
        ),
        "<r/>",
        "true",
    );
    for ty in ["N", "L", "M", "xs:QName"] {
        for value in ["1", "a", "2020-01-01"] {
            let text = format!(
                "{UNIONS}<xsl:template match='/'><a><xsl:attribute name='a' type='{ty}' select='\"{value}\"'/></a></xsl:template>"
            );
            fails(&text, "<r/>", "XTTE1545");
        }
    }
}

/// The message says what the values are, not how they are stored.
#[test]
fn messages_about_sort_keys() {
    let sheet = compile(
        "<xsl:template match='/'><xsl:for-each select='1, \"a\"'><xsl:sort select='.'/>{.}</xsl:for-each></xsl:template>",
    );
    let source = document("in.xml", "<r/>");
    let error = Transformation::new(&sheet.unwrap()).source(source.root()).run().into_result().map(|_| ()).unwrap_err();
    assert!(error.is("XTDE1030"), "{error}");
    let message = error.message();
    assert!(message.contains("a string") && message.contains("a value of type xs:integer"), "{message}");
}

/// Values of types that are derived from xs:boolean are booleans for the comparisons of XPath 1.0 as well.
#[test]
fn comparisons_with_derived_booleans() {
    let flag = "<xsl:import-schema><xs:schema><xs:simpleType name='flag'><xs:restriction base='xs:boolean'>\
        <xs:pattern value='true|false'/></xs:restriction></xs:simpleType></xs:schema></xsl:import-schema>";
    let with = |version: &str| {
        format!(
            "{flag}<xsl:template match='/'><xsl:sequence version='{version}' select=\"Q{{}}flag('true') = 'x', Q{{}}flag('false') = '', \
             Q{{}}flag('false') = 1, Q{{}}flag('true') = //b, Q{{}}flag('true') &gt; //c, Q{{}}flag('true') + 1\"/></xsl:template>"
        )
    };
    gives(&with("1.0"), "<a><b/></a>", "true true false true true 2");
    fails(&with("3.0"), "<a><b/></a>", "XPTY0004");
}

/// A document node that built-in rules copy is one: its text does not touch atomic values, and it has no attributes.
#[test]
fn documents_that_built_in_rules_copy() {
    let with = |head: &str, body: &str| {
        format!(
            "<xsl:mode name='c' on-no-match='shallow-copy'/>{head}<xsl:variable name='d'><xsl:text>2</xsl:text></xsl:variable>\
             <xsl:variable name='e'><xsl:document/></xsl:variable><xsl:template match='/'>{body}</xsl:template>"
        )
    };
    let apply = "<xsl:apply-templates select='$d' mode='c'/>";
    let around = format!("<o><xsl:sequence select='1'/>{apply}<xsl:sequence select='3'/></o>");
    gives(&with("", &around), "<r/>", "<o>123</o>");
    // Its content is a sequence of its own, with a space between values.
    let values = "<xsl:template match='text()' mode='c'><xsl:sequence select='8, 9'/></xsl:template>";
    gives(&with(values, &around), "<r/>", "<o>18 93</o>");
    let attribute = "<xsl:template match='text()' mode='c'><xsl:attribute name='x' select='1'/></xsl:template>";
    fails(&with(attribute, &format!("<o>{apply}</o>")), "<r/>", "XTDE0420");
    fails(&with(attribute, apply), "<r/>", "XTDE0420");
    let namespace = "<xsl:template match='text()' mode='c'><xsl:namespace name='x' select='1'/></xsl:template>";
    fails(&with(namespace, &format!("<o>{apply}</o>")), "<r/>", "XTDE0420");
    let element = "<xsl:template match='text()' mode='c'><p><xsl:attribute name='x' select='1'/></p></xsl:template>";
    gives(&with(element, &format!("<o>{apply}</o>")), "<r/>", "<o><p x=\"1\"/></o>");
    // Nothing of an empty one is left, so attributes can follow. They cannot follow its text.
    let after = |variable: &str| {
        with(
            "",
            &format!("<o><xsl:apply-templates select='{variable}' mode='c'/><xsl:attribute name='x' select='1'/></o>"),
        )
    };
    gives(&after("$e"), "<r/>", "<o x=\"1\"/>");
    fails(&after("$d"), "<r/>", "XTDE0410");
    // Errors do not leave traces.
    let caught =
        format!("<o><xsl:try>{apply}<xsl:catch>c</xsl:catch></xsl:try><xsl:attribute name='x' select='1'/></o>");
    fails(&with(attribute, &caught), "<r/>", "XTDE0410");
    let caught = format!("<o><xsl:try>{apply}<xsl:catch/></xsl:try><xsl:attribute name='x' select='1'/></o>");
    gives(&with(attribute, &caught), "<r/>", "<o x=\"1\"/>");
}

/// The entities of a document are there in its copy as well.
#[test]
fn entities_of_documents_that_built_in_rules_copy() {
    let sheet = "<xsl:mode name='c' on-no-match='shallow-copy'/><xsl:template match='/'>\
        <xsl:variable name='c' as='document-node()'><xsl:apply-templates select='.' mode='c'/></xsl:variable>\
        <xsl:variable name='t'><xsl:apply-templates select='.' mode='c'/></xsl:variable>\
        <o>{unparsed-entity-uri('e', $c)} {unparsed-entity-uri('e', $t)}</o></xsl:template>";
    let source = "<!DOCTYPE r [<!NOTATION n SYSTEM 'n'><!ENTITY e SYSTEM 'http://e/x' NDATA n>]><r/>";
    gives(sheet, source, "<o>http://e/x http://e/x</o>");
}

/// §11.9: a copy has the base URI of the original, but xml:base is relative to that of the instruction.
#[test]
fn base_uris_of_copies() {
    let source = "<r xml:base='http://src/'><a xml:base='k/'><b/></a><c/></r>";
    let base = |select: &str, value: &str| {
        format!(
            "<xsl:mode name='s' on-no-match='shallow-copy'/><xsl:mode name='d' on-no-match='deep-copy'/>\
             <xsl:template match='/'><xsl:variable name='v' as='node()'><xsl:for-each select='//{select}'>{value}</xsl:for-each>\
             </xsl:variable>{{base-uri($v)}} {{base-uri($v/*[1])}}</xsl:template>"
        )
    };
    let copy = "<xsl:copy xml:base='http://ins/'><xsl:copy-of select='@*, *'/></xsl:copy>";
    gives(&base("a", copy), source, "http://ins/k/ http://ins/k/");
    gives(&base("c", copy), source, "http://src/ ");
    // Without its attribute, the element keeps the base URI, and with another one, that counts.
    gives(
        &base("a", "<xsl:copy xml:base='http://ins/'><xsl:copy-of select='*'/></xsl:copy>"),
        source,
        "http://src/k/ http://src/k/",
    );
    let other = "<xsl:copy xml:base='http://ins/'><xsl:attribute name='xml:base' select='\"o/\"'/></xsl:copy>";
    gives(&base("c", other), source, "http://ins/o/ ");
    // An attribute of what is inside is not one of the element.
    let inside = "<xsl:copy xml:base='http://ins/'><d xml:base='i/'/></xsl:copy>";
    gives(&base("c", inside), source, "http://src/ http://src/i/");
    gives(&base("a", "<xsl:copy-of select='.' xml:base='http://ins/'/>"), source, "http://ins/k/ http://ins/k/");
    for same in [
        "<xsl:apply-templates select='.' mode='s'/>",
        "<xsl:apply-templates select='.' mode='d'/>",
        "<xsl:sequence select='copy-of(.)'/>",
        "<xsl:sequence select='snapshot(.)'/>",
    ] {
        gives(&base("a", same), source, "http://src/k/ http://src/k/");
    }
    // The elements around keep theirs as well.
    let around = "<xsl:sequence select='snapshot(.)/root()/*'/>";
    gives(&base("b", around), source, "http://src/ http://src/k/");
}

/// A processing instruction without a parent has the base URI of its instruction.
#[test]
fn base_uris_of_processing_instructions() {
    let sheet = "<xsl:template match='/'><xsl:variable name='p' as='item()'><xsl:processing-instruction name='p' xml:base='http://ins/'/>\
        </xsl:variable>{base-uri($p)}</xsl:template>";
    gives(sheet, "<r/>", "http://ins/");
}

/// §5.6.1: a value template with a value that is not permitted is an error of the run, whatever the value is for.
#[test]
fn values_for_result_documents_that_are_not_permitted() {
    let with = |name: &str, value: &str| {
        format!(
            "<xsl:template match='/'><xsl:variable name='v' select=\"'{value}'\"/>\
             <xsl:result-document {name}='{{$v}}'><o/></xsl:result-document></xsl:template>"
        )
    };
    for name in
        ["indent", "standalone", "byte-order-mark", "build-tree", "omit-xml-declaration", "html-version", "method"]
    {
        fails(&with(name, "zz"), "<r/>", "XTDE0030");
    }
    fails(&with("doctype-public", "{{"), "<r/>", "XTDE0030");
    gives(&with("omit-xml-declaration", "yes"), "<r/>", "<o/>");
    // One that is there as it is was wrong before.
    fails(
        "<xsl:template match='/'><xsl:result-document indent='zz'><o/></xsl:result-document></xsl:template>",
        "<r/>",
        "XTSE0020",
    );
}

/// The accumulators that an instruction asks for are those of its own document, not of one that the host has.
#[test]
fn accumulators_for_documents_of_the_host() {
    let accumulator = |name: &str, by: u8| {
        format!(
            "<xsl:accumulator name='{name}' as='xs:integer' initial-value='0'>\
             <xsl:accumulator-rule match='*' select='$value + {by}'/></xsl:accumulator>"
        )
    };
    let read = |which: &str, select: &str| {
        format!(
            "<xsl:source-document href='urn:d' use-accumulators='{which}'><xsl:value-of select='{select}'/></xsl:source-document>"
        )
    };
    let run = |body: &str| {
        let mut resources = Resources::new();
        resources.add_document("urn:d", document("urn:d", "<r><a/><b/></r>"));
        let sheet = compile(&format!(
            "{}{}<xsl:template match='/'><o>{body}</o></xsl:template>",
            accumulator("n", 1),
            accumulator("m", 2)
        ));
        let source = document("in.xml", "<r/>");
        let sheet = sheet.unwrap();
        let run = Transformation::new(&sheet).source(source.root()).resources(Arc::new(resources)).run();
        run.into_result().and_then(|r| r.principal().serialize()).map(|s| s[s.find("<o").unwrap()..].to_owned())
    };
    let later = "<xsl:value-of select='doc(\"urn:d\")/r/b/accumulator-before(\"n\")'/>";
    assert_eq!(run(&format!("{} {later}", read("m", "r/b/accumulator-before(\"m\")"))).unwrap(), "<o>63</o>");
    assert_eq!(run(&format!("{later}{}", read("#all", "r/b/accumulator-before(\"m\")"))).unwrap(), "<o>36</o>");
    let error = run(&read("m", "r/b/accumulator-before(\"n\")")).unwrap_err();
    assert!(error.is("XTDE3362"), "{error}");
    let error = run(&format!("{}{}", read("n", "1"), read("m", "r/b/accumulator-before(\"n\")"))).unwrap_err();
    assert!(error.is("XTDE3362"), "{error}");
}

/// What was computed for temporary trees is forgotten, and computed again for trees that are still there.
#[test]
fn values_for_many_temporary_trees() {
    let sheet = "<xsl:mode use-accumulators='#all'/><xsl:key name='k' match='i' use='.'/>\
        <xsl:accumulator name='n' as='element()*' initial-value='()'><xsl:accumulator-rule match='i' select='$value, .'/></xsl:accumulator>\
        <xsl:function name='f:t'><xsl:param name='n'/><xsl:document><i>{$n}</i><i>{$n + 1}</i></xsl:document></xsl:function>\
        <xsl:function name='f:number' as='xs:integer'><xsl:param name='i'/><xsl:variable name='v' as='xs:string'>\
          <xsl:number select='$i'/></xsl:variable><xsl:sequence select='xs:integer($v)'/></xsl:function>\
        <xsl:function name='f:all'><xsl:param name='t'/><xsl:param name='n'/><xsl:sequence select=\"\
          count(key('k', string($n), $t)), count($t/i[2]/accumulator-after('n')), f:number($t/i[2])\"/></xsl:function>\
        <xsl:template match='/'><xsl:variable name='kept' select='f:t(7)'/><xsl:variable name='first' select='f:all($kept, 7)'/>\
          <xsl:variable name='found' select=\"key('k', '7', $kept)\"/>\
          <xsl:value-of select='$first, sum(for $n in 1 to 500 return f:all(f:t($n), $n)), f:all($kept, 7), \
          key(\"k\", \"7\", $kept) is $found, $found, f:all(/r, 1)'/></xsl:template>";
    gives(sheet, "<r><i>1</i><i>2</i><i>1</i></r>", "1 2 2 2500 1 2 2 true 7 2 2 2");
}

/// The warning about a pattern that fails says where it is, for those of instructions and keys as well.
#[test]
fn places_of_patterns_that_fail() {
    let sheet = compile(
        "<xsl:key name='k' match='b[1 div 0]' use='1'/>\n<xsl:accumulator name='n' initial-value='0'>\n\
         <xsl:accumulator-rule match='b[1 div 0]' select='1'/></xsl:accumulator>\n<xsl:mode use-accumulators='n'/>\n\
         <xsl:template match='/'>\n<xsl:for-each-group select='*/*' group-ending-with='b[1 div 0]'/>\n\
         <xsl:for-each-group select='*/*' group-starting-with='b[1 div 0]'/>\n<xsl:number select='*/b' count='b[1 div 0]'/>\n\
         <xsl:number select='*/b' level='any' from='b[1 div 0]'/>{key('k', 1), */b/accumulator-before('n')}</xsl:template>",
    );
    let source = document("in.xml", "<r><b/></r>");
    let sheet = sheet.unwrap();
    let outcome = Transformation::new(&sheet).source(source.root()).run();
    let mut lines: Vec<&str> = outcome
        .warnings()
        .iter()
        .map(|w| {
            w.split("line ").nth(1).and_then(|rest| rest.split_once(" of http")).map_or(w.as_str(), |(line, _)| line)
        })
        .collect();
    lines.sort_unstable();
    // The place in the expression is not that in the line.
    assert_eq!(lines, ["1", "3", "6", "7", "8", "9"], "{:?}", outcome.warnings());
}

/// Text that is not there is not read, so that it can be written.
#[test]
fn texts_that_are_not_there_can_be_written() {
    let run = |content: &str, resources: nimloth_functions::Resources| {
        let resources = std::sync::Arc::new(resources);
        let text = format!("<xsl:template match='/'>{content}</xsl:template>");
        let sheet =
            common::compile_with(nimloth_xslt::Stylesheet::builder().resources(resources.clone()), &text).unwrap();
        let source = document("in.xml", "<r/>");
        let run = Transformation::new(&sheet).source(source.root()).resources(resources);
        run.output_uri(&format!("{}out.xml", common::BASE)).run().into_result()?.principal().serialize()
    };
    let write = "<xsl:result-document href='n.xml'><n/></xsl:result-document>";
    let missing = || {
        let mut resources = nimloth_functions::Resources::new();
        let broken = || Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        resources.add_reader(&format!("{}n.xml", common::BASE), broken);
        resources
    };
    let caught = |content: &str| format!("<xsl:try>{content}<xsl:catch>none</xsl:catch></xsl:try>");
    let document = |streamable: &str| {
        format!(
            "<xsl:source-document href='n.xml' streamable='{streamable}'><xsl:value-of select='count(*)'/></xsl:source-document>"
        )
    };
    for (read, expected) in [
        ("{unparsed-text-available('n.xml')}".to_owned(), "false"),
        ("{doc-available('n.xml')}".to_owned(), "false"),
        (caught("{unparsed-text('n.xml')}"), "none"),
        (caught("{json-doc('n.xml')}"), "none"),
        (caught(&document("no")), "none"),
        (caught(&document("yes")), "none"),
    ] {
        assert_eq!(run(&format!("{read}{write}"), missing()).unwrap(), expected, "{read}");
        assert_eq!(run(&format!("{read}{write}"), nimloth_functions::Resources::new()).unwrap(), expected, "{read}");
    }
    let present = || {
        let mut resources = nimloth_functions::Resources::new();
        let text = || Ok(Box::new(std::io::Cursor::new(b"<r/>".to_vec())) as Box<dyn std::io::Read + Send>);
        resources.add_reader(&format!("{}n.xml", common::BASE), text);
        resources
    };
    for streamable in ["no", "yes"] {
        let read = document(streamable);
        assert_eq!(run(&read, present()).unwrap(), "1");
        assert!(run(&format!("{read}{write}"), present()).unwrap_err().is("XTDE1500"), "{streamable}");
        assert!(run(&format!("{write}{read}"), present()).unwrap_err().is("XTDE1500"), "{streamable}");
    }
}

/// §25.4.3: an attribute xml:id has the type xs:ID, also without a declaration.
#[test]
fn identifiers_without_a_declaration() {
    let made = |validation: &str, id: &str| {
        format!(
            "<xsl:template match='/'><xsl:variable name='v' as='element()'><a xsl:validation='{validation}' xml:id='{id}'/></xsl:variable>\
             {{data($v/@xml:id) instance of xs:ID}} {{$v/@xml:id}}</xsl:template>"
        )
    };
    gives(&made("lax", " k "), "<r/>", "true k");
    gives(&made("strip", "k"), "<r/>", "false k");
    fails(&made("lax", "1 2"), "<r/>", "XTTE1515");
    fails(&made("strict", "k"), "<r/>", "XTTE1512");
    // The same for an attribute alone.
    let alone = |instruction: &str| {
        format!(
            "<xsl:template match='/r'><xsl:variable name='v' as='attribute()'>{instruction}</xsl:variable>\
             {{data($v) instance of xs:ID}} {{$v}}</xsl:template>"
        )
    };
    for validation in ["strict", "lax"] {
        let made =
            |id: &str| alone(&format!("<xsl:attribute name='xml:id' select='\"{id}\"' validation='{validation}'/>"));
        gives(&made(" k "), "<r/>", "true k");
        fails(&made("1 2"), "<r/>", if validation == "lax" { "XTTE1515" } else { "XTTE1510" });
        let copied = alone(&format!("<xsl:copy-of select='@xml:id' validation='{validation}'/>"));
        gives(&copied, "<r xml:id='k'/>", "true k");
    }
    fails(&alone("<xsl:attribute name='id' select='1' validation='strict'/>"), "<r/>", "XTTE1512");
}

/// §3.10: attributes that this version does not know are ignored in stylesheets for later ones, also those of XSLT.
#[test]
fn unknown_attributes_for_later_versions() {
    let with = |version: &str| {
        format!(
            "<xsl:stylesheet xmlns:xsl='http://www.w3.org/1999/XSL/Transform' version='{version}'><xsl:output omit-xml-declaration='yes'/>\
             <xsl:template match='/'><xsl:sequence select='1' xsl:nope='2' other='3'/></xsl:template></xsl:stylesheet>"
        )
    };
    let compile = |text: &str| nimloth_xslt::Stylesheet::builder().compile(&document("a.xsl", text).root());
    let source = document("in.xml", "<r/>");
    let sheet = compile(&with("9.0")).unwrap();
    let results = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
    assert_eq!(results.principal().serialize().unwrap(), "1");
    assert!(compile(&with("3.0")).unwrap_err().is("XTSE0090"));
    assert!(compile(&with("3.0").replace("other='3'", "")).unwrap_err().is("XTSE0090"));
}

/// §5.7.1: a copied element has the namespaces of its new parent unless one between them has the prefix for another one.
#[test]
fn outer_namespaces_of_copies_without_their_own() {
    let source =
        "<p:e xmlns:p='urn:other' xmlns:r='urn:r'><in><r:x><q:y xmlns:q='urn:z'><y/></q:y></r:x></in><p:in/></p:e>";
    let show = |namespaces: &str| {
        format!(
            "<xsl:template match='/'><xsl:variable name='u'>{source}</xsl:variable><xsl:variable name='c'><o {namespaces}>\
             <xsl:copy-of select='$u/*' copy-namespaces='no'/></o></xsl:variable>{{string-join($c//* ! (name() || ':' || \
             string-join(let $e := . return sort(in-scope-prefixes($e)[. ne \"xml\"]) ! (. || '=' || namespace-uri-for-prefix(., $e)), ',')), ' ')}}</xsl:template>"
        )
    };
    gives(
        &show("xmlns:p='urn:p' xmlns:q='urn:q'"),
        "<r/>",
        "o:p=urn:p,q=urn:q p:e:p=urn:other,q=urn:q in:q=urn:q r:x:q=urn:q,r=urn:r q:y:q=urn:z y: p:in:p=urn:other,q=urn:q",
    );
    // An element without a namespace hides the default one.
    gives(
        &show("xmlns='urn:d'"),
        "<r/>",
        "o:=urn:d p:e:=urn:d,p=urn:other in: r:x:r=urn:r q:y:q=urn:z y: p:in:=urn:d,p=urn:other",
    );
}

/// §3.9.1: the rules of XPath 1.0 do not apply to text value templates, but to attributes.
#[test]
fn text_value_templates_in_version_1() {
    let old = |content: &str| {
        format!("<xsl:template match='/'><o xsl:version='1.0' xsl:expand-text='yes'>{content}</o></xsl:template>")
    };
    gives(&old("{{1,2}}|{{1 to 3}}").replace("{{", "{").replace("}}", "}"), "<r/>", "<o>1 2|1 2 3</o>");
    gives(&old("<e a='{1,2}'>{1,2}</e>"), "<r/>", "<o><e a=\"1\">1 2</e></o>");
    gives(&old("<xsl:text>{1,2}</xsl:text>"), "<r/>", "<o>1 2</o>");
    fails(&old("{'1' + 1}"), "<r/>", "XPTY0004");
    gives(&old("<e a='{\"1\" + 1}'/>"), "<r/>", "<o><e a=\"2\"/></o>");
    gives(
        &old("<xsl:variable name='v' select='1, 2'/>{$v}{static-base-uri()}"),
        "<r/>",
        "<o>1 2http://example.com/main.xsl</o>",
    );
}

/// §3.9.1: calls of functions that are not known are errors when they are evaluated, but not for standard functions.
#[test]
fn unknown_functions_in_version_1() {
    let old = |call: &str| {
        format!(
            "<xsl:template match='/'><xsl:choose version='1.0'><xsl:when test='1'>x</xsl:when><xsl:otherwise><xsl:value-of select='{call}'/></xsl:otherwise></xsl:choose></xsl:template>"
        )
    };
    for call in ["f:nope(1)", "1 + f:nope(1)", "Q{urn:f}nope()"] {
        gives(&old(call), "<r/>", "x");
    }
    for call in ["nope(1)", "1 + nope(1)", "fn:nope()", "Q{http://www.w3.org/2005/xpath-functions}nope()", "concat(1)"]
    {
        fails(&old(call), "<r/>", "XPST0017");
    }
}

/// §5.1.1: names of elements and attributes have a prefix or none; `namespace` has the URI.
#[test]
fn computed_names_with_uris() {
    let made = |kind: &str, attributes: &str| {
        format!("<xsl:template match='/'><o><xsl:{kind} {attributes}/></o></xsl:template>")
    };
    for attributes in ["name='Q{{{{urn:x}}}}a'", "name='Q{{{{urn:x}}}}a' namespace='urn:y'", "name='Q{{{{}}}}a'"] {
        let attributes = attributes.replace("{{{{", "{{").replace("}}}}", "}}");
        fails(&made("element", &attributes), "<r/>", "XTDE0820");
        fails(&made("attribute", &attributes), "<r/>", "XTDE0850");
    }
    gives(&made("element", "name='a' namespace='urn:y'"), "<r/>", "<o><a xmlns=\"urn:y\"/></o>");
}

/// §5.3.2: names of keys are not known in dynamic calls of `fn:key`.
#[test]
fn dynamic_calls_of_key() {
    let with = |content: &str| {
        format!("<xsl:key name='k' match='a' use='@i'/><xsl:template match='/'>{content}</xsl:template>")
    };
    let source = "<r><a i='1'/><a i='1'/></r>";
    for call in [
        "let $k := key#3 return $k(\"k\", \"1\", .)",
        "let $k := key#2 return $k(\"k\", \"1\")",
        "function-lookup(xs:QName(\"fn:key\"), 3)(\"k\", \"1\", .)",
        "for-each-pair(\"k\", \"1\", key#2)",
    ] {
        fails(&with(&format!("{{count({call})}}")), source, "XTDE1260");
    }
    for call in [
        "key(\"k\", \"1\")",
        "for-each(\"1\", function($i) { key(\"k\", $i, $r) })",
        "for-each(\"1\", key(\"k\", ?, $r))",
    ] {
        gives(&with(&format!("<xsl:variable name='r' select='/'/>{{count({call})}}")), source, "2");
    }
}

/// §3.10: elements that this version permits elsewhere, but not here.
#[test]
fn known_elements_at_other_places_in_later_versions() {
    let with = |version: &str, child: &str| {
        format!(
            "<xsl:template match='/'><xsl:if test='1' version='{version}'><xsl:when test='1'>no{child}</xsl:when>!</xsl:if></xsl:template>"
        )
    };
    gives(&with("4.0", "<xsl:fallback>yes</xsl:fallback>"), "<r/>", "yes!");
    fails(&with("4.0", ""), "<r/>", "XTSE0010");
    fails(&with("3.0", "<xsl:fallback>yes</xsl:fallback>"), "<r/>", "XTSE0010");
}

/// §9.6: identical values have the same type.
#[test]
fn static_variables_that_are_declared_again() {
    let run = |imported: &str, own: &str| {
        let variable = |select: &str| format!("<xsl:variable name='v' static='yes' select='{select}'/>");
        let resources = files(&[("i.xsl", &sheet(&variable(imported)))]);
        let main = format!("<xsl:import href='i.xsl'/>{}<xsl:template match='/'>{{$v}}</xsl:template>", variable(own));
        compile_with(nimloth_xslt::Stylesheet::builder().resources(resources), &main).map(|_| ())
    };
    run("1, \"a\"", "1, \"a\"").unwrap();
    run("number(\"x\")", "number(\"y\")").unwrap();
    for (imported, own) in [("1", "1.0"), ("1", "2"), ("\"a\"", "xs:token(\"a\")"), ("1", "()")] {
        assert!(run(imported, own).unwrap_err().is("XTSE3450"), "{imported} {own}");
    }
}

/// §26: values of attributes conflict if they are not equal, however they are written.
#[test]
fn equal_values_of_output_declarations() {
    let with = |a: &str, b: &str| {
        format!(
            "<xsl:output indent='{a}'/><xsl:output indent='{b}'/><xsl:template match='/'><o><p/></o></xsl:template>"
        )
    };
    for (a, b) in [("no", "false"), ("0", " no ")] {
        gives(&with(a, b), "<r/>", "<o><p/></o>");
    }
    fails(&with("no", "1"), "<r/>", "XTSE1560");
}

/// §18.1, §20.1: what reads a document has the errors of `fn:doc`.
#[test]
fn documents_that_cannot_be_parsed() {
    use nimloth_functions::Resources;
    let mut resources = Resources::new();
    let bytes = b"<a>\n<b></a>".to_vec();
    resources.add_text("http://example.com/bad.xml", bytes.clone());
    resources.add_reader("http://example.com/read.xml", move || Ok(Box::new(std::io::Cursor::new(bytes.clone()))));
    resources.add_text("http://example.com/bad.xsd", b"<xs:schema".to_vec());
    let resources = Arc::new(resources);
    let run = |declarations: &str, content: &str| {
        let main = format!("{declarations}<xsl:template match='/'>{content}</xsl:template>");
        let builder = nimloth_xslt::Stylesheet::builder().resources(Arc::clone(&resources));
        let sheet = common::compile_with(builder, &main)?;
        let source = document("in.xml", "<r/>");
        let run = Transformation::new(&sheet).source(source.root()).resources(Arc::clone(&resources)).run();
        run.into_result()?.principal().serialize()
    };
    let merge = |uri: &str, streamable: &str| {
        format!(
            "<xsl:merge><xsl:merge-source for-each-source=\"'{uri}'\" select='a/b' streamable='{streamable}'><xsl:merge-key select='1'/>\
             </xsl:merge-source><xsl:merge-action>{{.}}</xsl:merge-action></xsl:merge>"
        )
    };
    let source = |uri: &str, streamable: &str| {
        format!("<xsl:source-document href='{uri}' streamable='{streamable}'>{{count(a/b)}}</xsl:source-document>")
    };
    for content in [
        "{doc('bad.xml')}".to_owned(),
        "{document('bad.xml')}".to_owned(),
        "{document('bad.xml#x')}".to_owned(),
        source("bad.xml", "no"),
        source("bad.xml", "yes"),
        source("read.xml", "yes"),
        merge("bad.xml", "no"),
        merge("read.xml", "yes"),
    ] {
        let error = run("", &content).unwrap_err();
        assert!(error.is("FODC0002") && error.message().contains(".xml': "), "{content}: {error}");
        let cause = error.cause().unwrap();
        assert!(
            cause.code().local_name() == "NMLT0003" && cause.location().is_some_and(|l| l.line == 2),
            "{content}: {error}"
        );
        let caught = format!("<xsl:try>{content}<xsl:catch errors='err:FODC0002'>caught</xsl:catch></xsl:try>");
        assert_eq!(run("", &caught).unwrap(), "caught", "{content}");
    }
    let available = "{doc-available('bad.xml')}";
    assert_eq!(run("", available).unwrap(), "false");
    // §3.15: a schema that is there has to be one.
    let error = run("<xsl:import-schema schema-location='bad.xsd'/>", "").unwrap_err();
    assert!(error.is("XTSE0220") && error.message().contains("bad.xsd: "), "{error}");
    run("<xsl:import-schema schema-location='none.xsd'/>", "").unwrap();
    // §26: a document with parameters likewise.
    let content = |uri: &str| format!("<xsl:result-document parameter-document='{uri}'><a/></xsl:result-document>");
    assert!(run("", &content("bad.xml")).unwrap_err().is("SEPM0017"));
    assert_eq!(run("", &content("none.xml")).unwrap(), "<a/>");
}

const PARTS: &str = "<xsl:import-schema><xs:schema>
    <xs:element name='any'><xs:complexType><xs:sequence><xs:any processContents='skip' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>
    <xs:element name='lax'><xs:complexType><xs:sequence><xs:any processContents='lax' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>
    <xs:element name='p'><xs:complexType mixed='true'><xs:sequence><xs:element name='b' type='xs:string' maxOccurs='9'/>
    <xs:element name='l' minOccurs='0'><xs:complexType><xs:sequence><xs:element name='i' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>
    </xs:sequence></xs:complexType></xs:element></xs:schema></xsl:import-schema>";

/// §25.4.1.1: an element that is not validated has the type `xs:anyType`.
#[test]
fn types_of_elements_that_are_not_validated() {
    let content = |name: &str| {
        format!(
            "{PARTS}<xsl:template match='/'><xsl:variable name='v'><{name} xsl:validation='strict'><i a='1'><j/></i></{name}></xsl:variable>\
             {{$v/*/i instance of element(*, xs:anyType), $v/*/i instance of element(*, xs:untyped), $v//j instance of element(*, xs:untyped),
             $v//@a instance of attribute(*, xs:untypedAtomic), data($v//@a) instance of xs:untypedAtomic}}</xsl:template>"
        )
    };
    for name in ["any", "lax"] {
        gives(&content(name), "<r/>", "true false false true true");
    }
}

/// Serialization 3.1 §5.1.4: white space matters where the type allows text beside elements.
#[test]
fn indentation_of_validated_text() {
    let with = |validation: &str, content: &str| {
        format!(
            "{PARTS}<xsl:output name='o' indent='yes' omit-xml-declaration='yes'/><xsl:template match='/'>\
             <xsl:result-document format='o' validation='{validation}'>{content}</xsl:result-document></xsl:template>"
        )
    };
    let text = "<p><b>1</b><b>2</b></p>";
    gives(&with("strict", text), "<r/>", text);
    gives(&with("strip", text), "<r/>", "<p>\n  <b>1</b>\n  <b>2</b>\n</p>");
    // Only what is directly in such an element.
    gives(&with("strict", "<p><b>1</b><l><i/><i/></l></p>"), "<r/>", "<p><b>1</b><l>\n    <i/>\n    <i/>\n  </l></p>");
    gives(&with("strict", "<lax><i><j/></i></lax>"), "<r/>", "<lax>\n  <i>\n    <j/>\n  </i>\n</lax>");
    // A copy that keeps its types.
    let copy = format!(
        "{PARTS}<xsl:output name='o' indent='yes' omit-xml-declaration='yes'/><xsl:template match='/'>\
         <xsl:variable name='v'><p xsl:validation='strict'><b>1</b><b>2</b></p></xsl:variable>\
         <xsl:result-document format='o' validation='preserve'><xsl:copy-of select='$v' validation='preserve'/></xsl:result-document></xsl:template>"
    );
    gives(&copy, "<r/>", text);
}

/// §8.3: errors are at the place of their expression, also in what is computed when something else needs it.
#[test]
fn places_of_errors_in_declarations() {
    let library = "\n<xsl:param name='p' as='xs:int' select='string(/)'/>
<xsl:variable name='v' select='1 div 0'/>
<xsl:key name='k' match='a'
  use='xs:int(.)'/>
<xsl:accumulator name='c' initial-value='0'><xsl:accumulator-rule match='a'
  select='$value div 0'/></xsl:accumulator>
<xsl:function name='f:call'><xsl:param name='f'/><xsl:sequence select='$f(1)'/></xsl:function>";
    let files = files(&[("lib.xsl", &sheet(library))]);
    for (select, code, line) in [
        ("$v", "FOAR0001", 3),
        ("$p", "XTTE0590", 2),
        ("key('k', 1)", "FORG0001", 4),
        ("//a/accumulator-after('c')", "FOAR0001", 6),
    ] {
        let main = format!(
            "<xsl:include href='lib.xsl'/>\n\n\n<xsl:mode use-accumulators='c'/>
            <xsl:template match='/'>\n\n\n{{{select}}}</xsl:template>"
        );
        let sheet = compile_with(nimloth_xslt::Stylesheet::builder().resources(files.clone()), &main).unwrap();
        let source = document("in.xml", "<r><a>x</a></r>");
        let error = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap_err();
        assert!(error.is(code), "{select}: {error}");
        let origin = error.origin().unwrap();
        assert_eq!(
            (origin.line, origin.module.as_deref()),
            (Some(line), Some("http://example.com/lib.xsl")),
            "{select}"
        );
    }
    // A function item has its own place, wherever it is called.
    let main = "<xsl:include href='lib.xsl'/>\n<xsl:template match='/'>\n<xsl:try>\n<xsl:sequence select=\"
        f:call(function($x) { $x div 0 })\"/><xsl:catch>{$err:line-number} {$err:module}</xsl:catch></xsl:try></xsl:template>";
    let sheet = compile_with(nimloth_xslt::Stylesheet::builder().resources(files), main).unwrap();
    let source = document("in.xml", "<r/>");
    let found = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
    assert_eq!(found.principal().serialize().unwrap(), "4 http://example.com/main.xsl");
}

/// §5.8: characters that need to be escaped in a URI are.
#[test]
fn spaces_in_references() {
    let files = files(&[("a%20b.xml", "<n>1</n>")]);
    let text = "<xsl:template match='/'><xsl:source-document href=' a b.xml '><xsl:value-of select='n'/></xsl:source-document>\
        <xsl:result-document href='c d.xml'><n/></xsl:result-document></xsl:template>";
    let sheet = compile_with(nimloth_xslt::Stylesheet::builder().resources(files.clone()), text).unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).source(source.root()).resources(files);
    let found = run.output_uri("http://example.com/out/r.xml").run().into_result().unwrap();
    assert_eq!(found.principal().serialize().unwrap(), "1");
    let uris: Vec<_> = found.secondary().iter().filter_map(|tree| tree.uri()).collect();
    assert!(uris.contains(&"http://example.com/out/c%20d.xml"), "{uris:?}");
    for content in ["<xsl:result-document href='a%zz'/>", "<xsl:source-document href='c:\\d'/>"] {
        fails(&format!("<xsl:template match='/'>{content}</xsl:template>"), "<r/>", "FODC0005");
    }
}

/// §11.1.4: a namespace with an alias is not copied. It was, with the prefix of the other, and sometimes in the place of
/// what the element declares for that prefix.
#[test]
fn aliases_of_namespaces_that_an_element_has_too() {
    for (alias, attributes, content, expected) in [
        (
            "stylesheet-prefix='p' result-prefix='q'",
            "xmlns:q='urn:other'",
            "<q:b/>",
            "<a xmlns:q=\"urn:other\"><q:b/></a>",
        ),
        (
            "stylesheet-prefix='p' result-prefix='#default'",
            "xmlns='urn:local' xmlns:p='urn:p'",
            "<p:b t='x'/>",
            "<a xmlns=\"urn:local\"><b xmlns=\"\" t=\"x\"/></a>",
        ),
        ("stylesheet-prefix='p' result-prefix='q'", "", "<p:b p:c='1'/>", "<a xmlns:q=\"urn:q\"><q:b q:c=\"1\"/></a>"),
        // What an alias leads to is copied, also if it is what has the alias.
        (
            "stylesheet-prefix='s' result-prefix='t' xmlns:s='urn:s' xmlns:t='urn:s'",
            "xmlns:s='urn:s' xmlns:t='urn:s' t='t:x'",
            "",
            "<a xmlns:s=\"urn:s\" xmlns:t=\"urn:s\" t=\"t:x\"/>",
        ),
        (
            "stylesheet-prefix='q' result-prefix='r' xmlns:r='urn:r'/><xsl:namespace-alias stylesheet-prefix='p' result-prefix='q' \
             xmlns:p='urn:p' xmlns:q='urn:q'",
            "xmlns:r='urn:r'",
            "<p:b/><q:b/>",
            "<a xmlns:q=\"urn:q\" xmlns:r=\"urn:r\"><q:b/><r:b/></a>",
        ),
    ] {
        let text = format!(
            "<xsl:namespace-alias xmlns:p='urn:p' xmlns:q='urn:q' {alias}/>\
             <xsl:template match='/' xmlns:p='urn:p' xmlns:q='urn:q' exclude-result-prefixes='#all'>\
             <a {attributes}>{content}</a></xsl:template>"
        );
        // The order of the declarations is another one every time.
        for _ in 0..20 {
            gives(&text, "<r/>", expected);
        }
    }
}

/// §3.9.1: with backwards compatible behaviour, only the standard functions must exist, also behind arrows.
#[test]
fn unknown_functions_behind_arrows() {
    let test = |call: &str| {
        format!(
            "<xsl:template match='/' xmlns:f='urn:f'><xsl:variable name='x' select='1'/><o xsl:version='1.0' xsl:exclude-result-prefixes='f'><xsl:if test=\"function-available('f:no')\">\
             <xsl:value-of select='{call}'/></xsl:if>ok</o></xsl:template>"
        )
    };
    for call in ["f:no(2)", "price => f:no(2)", "(1, 2) => sum() => f:no()", "string() => f:no()", "1 + f:no()"] {
        gives(&test(call), "<r/>", "<o>ok</o>");
        fails(&test(call).replace("function-available('f:no')", "true()"), "<r/>", "XTDE1425");
    }
    for call in ["no(2)", "$x => no()", "f:no() => no()", "price => fn:no(2)"] {
        let call = call.replace("fn:", "Q{http://www.w3.org/2005/xpath-functions}");
        assert!(compile(&test(&call)).unwrap_err().is("XPST0017"), "{call}");
    }
}

/// What is left out of a schema is a warning here too.
#[test]
fn warnings_of_imported_schemas() {
    let with = |facet: &str, select: &str| {
        compile(&format!(
            "<xsl:import-schema><xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:simpleType name='t'>\
             <xs:restriction base='xs:int'>{facet}</xs:restriction></xs:simpleType></xs:schema></xsl:import-schema>\
             <xsl:template match='/'><xsl:sequence select='{select}'/></xsl:template>"
        ))
    };
    let odd = "<m:odd xmlns:m='urn:m'/>";
    let warnings = with(odd, "1").unwrap().warnings().to_vec();
    assert!(warnings.len() == 1 && warnings[0].contains("the type t is not in the schema"), "{warnings:?}");
    assert!(with("", "1 instance of t").unwrap().warnings().is_empty());
    assert!(with(odd, "1 instance of t").unwrap_err().is("XPST0051"));
}

/// Messages with long numbers take steps.
#[test]
fn long_numbers_as_keys_that_occur_twice() {
    let sheet = compile(
        "<xsl:template match='/'><xsl:variable name='m' select='map { xs:integer(string-join((1 to 5000) ! \"7\")): 1 }'/>\
         <xsl:for-each select='1 to 400'><xsl:try><xsl:map><xsl:sequence select='$m, $m'/></xsl:map><xsl:catch select='1'/>\
         </xsl:try></xsl:for-each></xsl:template>",
    )
    .unwrap();
    let source = document("in.xml", "<r/>");
    let run = |steps| {
        let limits = EvaluationLimits::default().max_steps(steps);
        Transformation::new(&sheet).source(source.root()).limits(limits).run().into_result().map(|_| ())
    };
    assert!(run(300_000).unwrap_err().is("XPDY0130"));
    run(5_000_000).unwrap();
}

/// A module that is imported several times is read every time, but not without end.
#[test]
fn modules_in_many_ways() {
    for kind in ["include", "import"] {
        let run = |count: usize| {
            let content = |i: usize| match i + 1 == count {
                true => "<xsl:template match='/'>end</xsl:template>".to_owned(),
                false => format!("<xsl:{kind} href='m{}.xsl'/>", i + 1).repeat(2),
            };
            let modules: Vec<_> = (1..count).map(|i| (format!("m{i}.xsl"), sheet(&content(i)))).collect();
            let modules: Vec<_> = modules.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
            let sheet = compile_with(nimloth_xslt::Stylesheet::builder().resources(files(&modules)), &content(0))?;
            let source = document("in.xml", "<r/>");
            Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
        };
        assert_eq!(run(6).unwrap(), "end");
        let error = run(40).unwrap_err();
        assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{error}");
    }
}

/// The place of an error in the static phase was that in the expression, without the stylesheet.
#[test]
fn places_of_errors_in_static_expressions() {
    for (code, declaration, expression) in [
        ("XPST0008", "<xsl:variable name='v'\nuse-when='$q' select='1'/>", Some("$q")),
        ("XPST0003", "<xsl:variable name='v' use-when='1 +'\n/>", Some("")),
        ("FOAR0001", "<xsl:variable name='v'\nstatic='yes' select='1 idiv 0'/>", None),
        ("FORG0006", "<xsl:variable name='v'\nuse-when='1, 2'/>", None),
        ("XPST0017", "<xsl:variable name='v'\n_select='{nope()}'/>", Some("nope()")),
        ("XTSE0020", "<xsl:template name='t'\nexpand-text='perhaps'/>", None),
        ("XPST0008", "<xsl:template name='t'>\n<o xsl:use-when='$q'/></xsl:template>", Some("$q")),
        ("XPST0051", "<xsl:variable name='v'\nstatic='yes' select='1' as='xs:nope'/>", None),
    ] {
        let module = sheet(&format!("\n\n{declaration}"));
        let builder = nimloth_xslt::Stylesheet::builder().resources(files(&[("m.xsl", &module)]));
        let error = compile_with(builder, "<xsl:include href='m.xsl'/>").unwrap_err();
        assert_eq!(error.code().local_name(), code, "{error}");
        let message = error.to_string();
        // It is that of the element.
        let line = 3 + usize::from(declaration.contains(">\n"));
        assert!(message.ends_with(&format!("(line {line} of http://example.com/m.xsl)")), "{message}");
        let found = error.origin().unwrap().expression.clone();
        if let Some(expression) = expression {
            let (text, span) = found.unwrap();
            assert_eq!(span.map(|span| &text[span.start..span.end]), Some(expression), "{message}");
        }
    }
}

/// A template that is called last starts when the instruction is over, and its errors had no place.
#[test]
fn places_of_errors_in_parameters() {
    let template =
        "<xsl:template name='t'>\n<xsl:param name='p' as='xs:integer'/><xsl:sequence select='$p'/></xsl:template>";
    let param = "<xsl:with-param name='p' select='\"x\"'/>";
    for (body, line, what) in [
        (format!("\n<xsl:call-template name='t'>{param}</xsl:call-template>"), 3, "the parameter $p: "),
        (format!("\n<xsl:call-template name='t'>{param}</xsl:call-template><a/>"), 3, "the parameter $p: "),
        (
            format!("<xsl:if test='true()'>\n\n<xsl:call-template name='t'>{param}</xsl:call-template></xsl:if>"),
            4,
            "the parameter $p: ",
        ),
        (
            format!(
                "\n<xsl:iterate select='1, 2'><xsl:param name='p' as='xs:integer' select='1'/>\n<xsl:next-iteration>{param}</xsl:next-iteration></xsl:iterate>"
            ),
            3,
            "the parameter $p: ",
        ),
    ] {
        let error =
            common::run(&format!("{template}<xsl:template match='/'>{body}</xsl:template>"), "<r/>").unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with(&format!("[XTTE0590] {what}")), "{message}");
        assert!(message.ends_with(&format!("(line {line} of http://example.com/main.xsl)")), "{message}");
    }
}

/// Errors in default values and in the results of functions are those of the declaration, not of the call.
#[test]
fn places_of_errors_in_default_values() {
    let call = "<xsl:template match='/'>\n\n<xsl:call-template name='t'/>\n<o/></xsl:template>";
    for (declaration, line, what) in [
        (
            "\n<xsl:template name='t'><xsl:param name='p' as='xs:integer' select='\"x\"'/></xsl:template>".to_owned() + call,
            2,
            "[XTTE0590] the parameter $p: ",
        ),
        (
            "<xsl:template name='t'>\n\n<xsl:param name='p' as='xs:date'>x</xsl:param></xsl:template>".to_owned() + call,
            3,
            "[XTTE0590] the parameter $p: ",
        ),
        (
            "<xsl:template name='t'>\n<xsl:param name='p' select='1 idiv count(/none)'/></xsl:template>".to_owned() + call,
            2,
            "[FOAR0001] ",
        ),
        (
            "<xsl:template match='/'>\n<xsl:iterate select='1'>\n<xsl:param name='p' as='xs:integer' select='\"x\"'/>\n<a/></xsl:iterate></xsl:template>"
                .to_owned(),
            3,
            "[XTTE0590] the parameter $p: ",
        ),
        (
            "\n<xsl:function name='f:z' as='xs:integer' xmlns:f='urn:f'>x</xsl:function>\n<xsl:template match='/' xmlns:f='urn:f'>\n<xsl:sequence select='f:z()'/></xsl:template>"
                .to_owned(),
            2,
            "[XTTE0780] the result of f:z: ",
        ),
        // The call in a default value has a place of its own.
        (
            "\n<xsl:template name='u'><xsl:param name='q' as='xs:integer' select='\"x\"'/></xsl:template>\n<xsl:template name='t'>\n<xsl:param name='p'><xsl:call-template name='u'/></xsl:param></xsl:template>".to_owned() + call,
            2,
            "[XTTE0590] the parameter $q: ",
        ),
    ] {
        let message = common::run(&declaration, "<r/>").unwrap_err().to_string();
        assert!(message.starts_with(what), "{message}");
        assert!(message.contains(&format!("(line {line} of http://example.com/main.xsl)")), "{message}");
    }
    // A parameter of a call whose own type does not fit is named, too.
    let body = "<xsl:template name='t'><xsl:param name='p'/></xsl:template><xsl:template match='/'>\n<xsl:call-template name='t'><xsl:with-param name='p' as='xs:integer' select='\"x\"'/></xsl:call-template><o/></xsl:template>";
    let message = common::run(body, "<r/>").unwrap_err().to_string();
    assert!(message.starts_with("[XTTE0590] the parameter $p: "), "{message}");
}

/// Groups are there already: looking at them again and again takes no steps for all of their items.
#[test]
fn steps_for_current_groups() {
    let sheet = "<xsl:template match='/'><xsl:for-each-group select='1 to 4000' group-by='1'><xsl:sequence \
                 select='sum(for $i in 1 to 4000 return current-group()[$i])'/></xsl:for-each-group></xsl:template>";
    let sheet = common::compile(sheet).unwrap();
    let limits = EvaluationLimits::default().max_steps(400_000);
    let source = common::document("in.xml", "<r/>");
    let result = Transformation::new(&sheet).limits(limits).source(source.root()).run().into_result().unwrap();
    assert_eq!(result.principal().serialize().unwrap(), "8002000");
}

/// A module that is not well-formed is named together with the mistake in it.
#[test]
fn modules_that_are_not_well_formed() {
    let mut resources = nimloth_functions::Resources::new();
    resources.add_text("http://example.com/m.xsl", b"<a>\n<b></a>".to_vec());
    resources.add_text("http://example.com/e.xsl", b"<!DOCTYPE a SYSTEM 'a.dtd'>\n<a>&nbsp;</a>".to_vec());
    let resources = std::sync::Arc::new(resources);
    for (module, reason, cause) in [
        ("m.xsl", "'m.xsl': it is not well-formed", "[NMLT0003]"),
        // It may be, but its DTD is not there.
        ("e.xsl", "'e.xsl': something in it is not supported", "[NMLT0002]"),
    ] {
        let builder = nimloth_xslt::Stylesheet::builder().resources(std::sync::Arc::clone(&resources));
        let error = compile_with(builder, &format!("<xsl:include href='{module}'/>")).unwrap_err();
        assert!(error.is("XTSE0165") && error.message().contains(reason), "{error}");
        let found = std::error::Error::source(&error).unwrap().to_string();
        assert!(found.starts_with(cause) && found.contains("(line 2, column "), "{found}");
        assert!(found.ends_with(&format!(" of http://example.com/{module})")), "{found}");
    }
    let error = compile_with(nimloth_xslt::Stylesheet::builder(), "<xsl:include href='m.xsl'/>").unwrap_err();
    assert!(error.is("XTSE0165") && std::error::Error::source(&error).is_none(), "{error}");
}

/// Functions of evaluated expressions have the place of the instruction.
#[test]
fn places_of_errors_in_functions_of_evaluated_expressions() {
    let error = common::run(
        "<xsl:template match='/'>\n<xsl:variable name='f' as='function(*)'>\n\
         <xsl:evaluate xpath='\"function($x) { 1 idiv $x }\"'/></xsl:variable>\n\n<o>{$f(0)}</o></xsl:template>",
        "<r/>",
    );
    let message = error.unwrap_err().to_string();
    assert!(
        message.starts_with("[FOAR0001]") && message.ends_with("(line 3 of http://example.com/main.xsl)"),
        "{message}"
    );
    // Those of static variables have that of the variable.
    let error = common::run(
        "\n<xsl:variable name='f' static='yes' select='function($x) { 1 idiv $x }'/>\n\
         <xsl:template match='/'><o>{$f(0)}</o></xsl:template>",
        "<r/>",
    );
    let message = error.unwrap_err().to_string();
    assert!(
        message.starts_with("[FOAR0001]") && message.ends_with("(line 2 of http://example.com/main.xsl)"),
        "{message}"
    );
}

/// Elements in each other share the namespaces that they have from the same place. What each one has is the same.
#[test]
fn namespaces_of_elements_in_each_other() {
    let scopes = "<xsl:template name='scopes'><xsl:param name='in'/><xsl:for-each select='$in/descendant-or-self::*'>\
        {name()}:{sort(in-scope-prefixes(.)[. != 'xml']) ! (. || '=' || namespace-uri-for-prefix(., current()))};</xsl:for-each></xsl:template>";
    let check = |rules: &str, body: &str, source: &str, expected: &str| {
        let main = format!(
            "{scopes}<xsl:mode name='c' on-no-match='shallow-copy'/>{rules}<xsl:template match='/'><xsl:variable name='v'>{body}</xsl:variable>\
             <xsl:call-template name='scopes'><xsl:with-param name='in' select='$v'/></xsl:call-template></xsl:template>"
        );
        gives(&main, source, expected);
    };
    let source = "<r xmlns:p='u1' xmlns:q='u2'><a><b xmlns:p='u3'><c/></b></a><d xmlns='u4'><e/></d></r>";
    let copy = "<xsl:apply-templates mode='c'/>";
    let whole = "r:p=u1 q=u2;a:p=u1 q=u2;b:p=u3 q=u2;c:p=u3 q=u2;d:=u4 p=u1 q=u2;e:=u4 p=u1 q=u2;";
    check("", copy, source, whole);
    check("", "<xsl:copy-of select='.'/>", source, whole);
    // More namespaces, for the element and what is in it.
    let more = "<xsl:template match='a' mode='c'><xsl:copy><xsl:namespace name='n'>u5</xsl:namespace><xsl:apply-templates mode='c'/></xsl:copy></xsl:template>";
    check(more, copy, "<r xmlns:p='u1'><a><b/></a><b/></r>", "r:p=u1;a:n=u5 p=u1;b:n=u5 p=u1;b:p=u1;");
    // The same prefix with the same namespace, and with another one.
    let again = |uri: &str| more.replace("'n'", "'p'").replace("u5", uri);
    check(&again("u1"), copy, "<r xmlns:p='u1'><a><b/></a></r>", "r:p=u1;a:p=u1;b:p=u1;");
    let main = format!(
        "{}<xsl:mode name='c' on-no-match='shallow-copy'/><xsl:template match='/'>{copy}</xsl:template>",
        again("u9")
    );
    fails(&main, "<r xmlns:p='u1'><a/></r>", "XTDE0430");
    // Without inheritance, and with an element in between.
    let apart = "<xsl:template match='a' mode='c'><xsl:copy inherit-namespaces='no'><xsl:apply-templates mode='c'/></xsl:copy></xsl:template>";
    check(apart, copy, "<r xmlns:p='u1'><a><b/></a></r>", "r:p=u1;a:p=u1;b:p=u1;");
    let new = "<xsl:template match='a' mode='c'><xsl:element name='x' inherit-namespaces='no'><xsl:namespace name='n'>u5</xsl:namespace><y/><xsl:apply-templates mode='c'/></xsl:element></xsl:template>";
    check(new, copy, "<r xmlns:p='u1'><a><b/></a></r>", "r:p=u1;x:n=u5 p=u1;y:p=u1;b:p=u1;");
    let without = "<xsl:template match='b' mode='c'><xsl:copy copy-namespaces='no'><xsl:apply-templates mode='c'/></xsl:copy></xsl:template>";
    check(without, copy, "<r xmlns:p='u1'><a><b xmlns:n='u2'><c/></b></a></r>", "r:p=u1;a:p=u1;b:p=u1;c:n=u2 p=u1;");
    // An attribute that needs the prefix for something else.
    let attribute = "<xsl:template match='b' mode='c'><xsl:copy><xsl:attribute name='p:k' namespace='u8'/><xsl:apply-templates mode='c'/></xsl:copy></xsl:template>";
    let main = format!(
        "{attribute}<xsl:mode name='c' on-no-match='shallow-copy'/><xsl:template match='/'><xsl:variable name='v'>{copy}</xsl:variable>\
         {{$v//@*/namespace-uri(), in-scope-prefixes($v//b)[. = 'p'] ! namespace-uri-for-prefix(., $v//b), count(in-scope-prefixes($v//c))}}</xsl:template>"
    );
    gives(&main, "<r xmlns:p='u1'><a><b><c/></b></a></r>", "u8 u1 3");
    // Literal result elements.
    let literal = "<x xmlns:p='u1' xmlns:q='u2' xsl:exclude-result-prefixes='q'><y><p:z/></y><w xmlns='u4'><v/></w><q:u><t/></q:u></x>";
    let expected = "x:p=u1;y:p=u1;p:z:p=u1;w:=u4 p=u1;v:=u4 p=u1;q:u:p=u1 q=u2;t:p=u1 q=u2;";
    check("", literal, "<r/>", expected);
    let conflict = "<x xmlns:p='u1'><y><xsl:namespace name='p'>u2</xsl:namespace></y></x>";
    fails(&format!("<xsl:template match='/'>{conflict}</xsl:template>"), "<r/>", "XTDE0430");
}

/// `xmlns=""` where there is no default namespace is no difference between two trees, and none between their copies.
#[test]
fn empty_declarations_that_say_nothing() {
    for copy in ["<xsl:copy-of select='*'/>", "<xsl:apply-templates mode='c'/>"] {
        let main = format!(
            "<xsl:mode name='c' on-no-match='shallow-copy'/><xsl:template match='/'><xsl:variable name='v'>\
             <a xmlns='u'>{copy}</a></xsl:variable><xsl:for-each select='$v//*'>\
             {{name()}}:{{sort(in-scope-prefixes(.)[. != 'xml']) ! (. || '=' || namespace-uri-for-prefix(., current()))}};\
             </xsl:for-each></xsl:template>"
        );
        for (source, expected) in [
            ("<p:b xmlns:p='u1'><p:c%/></p:b>", "a:=u;p:b:=u p=u1;p:c:=u p=u1;"),
            ("<p:b xmlns:p='u1'%><p:c%><p:d%/></p:c></p:b>", "a:=u;p:b:=u p=u1;p:c:=u p=u1;p:d:=u p=u1;"),
            ("<b><c%/></b>", "a:=u;b:;c:;"),
        ] {
            gives(&main, &source.replace('%', ""), expected);
            gives(&main, &source.replace('%', " xmlns=''"), expected);
        }
        // Here it says something, unless each element is a new one that inherits from the one around it.
        let source = "<p:b xmlns:p='u1' xmlns='u2'><p:c xmlns=''><p:d xmlns=''/></p:c><p:c/></p:b>";
        let inner = if copy.contains("copy-of") { "p:c:p=u1;p:d:p=u1;" } else { "p:c:=u2 p=u1;p:d:=u2 p=u1;" };
        gives(&main, source, &format!("a:=u;p:b:=u2 p=u1;{inner}p:c:=u2 p=u1;"));
    }
}

/// Copies of elements with very many namespaces took time that no steps counted.
#[test]
fn steps_for_many_namespaces() {
    let namespaces: String = (0..1000).map(|i| format!(" xmlns:p{i}='u{i}'")).collect();
    let run = |body: &str, source: &str, steps: u64| {
        let sheet = compile(&format!(
            "<xsl:mode name='c' on-no-match='shallow-copy'/><xsl:template match='/'>{body}</xsl:template>"
        ))
        .unwrap();
        let source = document("in.xml", source);
        let limits = EvaluationLimits::default().max_steps(steps);
        Transformation::new(&sheet).source(source.root()).limits(limits).run().into_result().map(|_| ())
    };
    // Each of the copies has the namespaces for itself, or shares them with the element around it.
    let source = format!("<r{namespaces}>{}</r>", "<e/>".repeat(500));
    let apart = "<o><xsl:copy-of select='r/e'/></o>";
    assert_eq!(run(apart, &source, 100_000).unwrap_err().category(), nimloth_xdm::ErrorCategory::Limit);
    run(apart, &source, 200_000).unwrap();
    run("<xsl:apply-templates mode='c'/>", &source, 60_000).unwrap();
}

/// What is wrong, and what helps, is in the message.
#[test]
fn messages_that_help() {
    let message = |result: nimloth_xdm::Result<String>| result.unwrap_err().to_string();
    let error = message(run("<xsl:mode on-no-match='fail'/>", "<r/>"));
    assert!(error.contains("[XTDE0555]") && error.contains("matches a document node"), "{error}");
    let rule = "<xsl:mode on-no-match='fail'/><xsl:template match='/'><xsl:apply-templates/></xsl:template>";
    assert!(message(run(rule, "<r/>")).contains("matches the element 'r'"));
    let accumulator = "<xsl:accumulator name='n' initial-value='0'><xsl:accumulator-rule match='*' select='1'/></xsl:accumulator>\
        <xsl:mode use-accumulators=''/><xsl:template match='/'><xsl:value-of select=\"accumulator-after('n')\"/></xsl:template>";
    let error = message(run(accumulator, "<r/>"));
    assert!(
        error.contains("[XTDE3362] the accumulator 'n' does not") && error.contains("'use-accumulators'"),
        "{error}"
    );
    for (element, reason) in [
        ("<xsl:stylesheet xmlns:xsl='http://www.w3.org/TR/WD-xsl'/>", "its namespace is 'http://www.w3.org/TR/WD-xsl'"),
        ("<stylesheet/>", "it has no namespace"),
        ("<html/>", "it has no attribute xsl:version"),
    ] {
        let error = nimloth_xslt::Stylesheet::builder().compile(&document("s.xsl", element).root()).unwrap_err();
        assert!(error.is("XTSE0150") && error.message().contains(reason), "{error}");
    }
    let package = |names: &str| {
        let text = format!(
            "<xsl:package name='p' version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:f='f'>\
             <xsl:expose component='function' names='{names}' visibility='public'/>\
             <xsl:function name='f:a'><xsl:param name='x'/></xsl:function></xsl:package>"
        );
        nimloth_xslt::Stylesheet::builder().compile(&document("p.xsl", &text).root()).map(|_| ())
    };
    package("f:a#1").unwrap();
    let error = package("f:a").unwrap_err();
    assert!(error.is("XTSE3020") && error.message().contains("needs its arity: 'f:a#1'"), "{error}");
    let error = package("f:b").unwrap_err();
    assert!(error.is("XTSE3020") && error.message().contains("there is no component 'f:b'"), "{error}");
}

/// Errors in names have the place of their element, also in modules.
#[test]
fn places_of_names_that_are_not_valid() {
    for (content, code) in [
        ("<xsl:template name='t'><xsl:call-template name='x:footer'/></xsl:template>", "XTSE0280"),
        ("<xsl:template name='t'><xsl:apply-templates mode='a:b'/></xsl:template>", "XTSE0280"),
        ("<xsl:template name='t'><xsl:call-template name=''/></xsl:template>", "XTSE0020"),
        ("<xsl:variable name='1a' select='1'/>", "XTSE0020"),
        ("<xsl:template name='t'><xsl:result-document format='x:y'/></xsl:template>", "XTDE1460"),
        ("<xsl:decimal-format decimal-separator=',,'/>", "XTSE0020"),
        ("<xsl:decimal-format zero-digit='a'/>", "XTSE1295"),
        ("<xsl:decimal-format name='f' decimal-separator=','/>", "XTSE1300"),
        ("<xsl:template name='t'><a xsl:use-attribute-sets='x:y'/></xsl:template>", "XTSE0280"),
        ("<xsl:character-map name='a' use-character-maps='b'/>", "XTSE1590"),
        ("<xsl:character-map name='a' use-character-maps='a'/>", "XTSE1600"),
        ("<xsl:mode typed='strict'/><xsl:template match='a'/>", "XTSE3105"),
        (
            "<xsl:import-schema><xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='a'/>\
             <xs:element name='a'/></xs:schema></xsl:import-schema>",
            "XTSE0220",
        ),
    ] {
        let text = format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\n\n{content}</xsl:stylesheet>"
        );
        let module = document("s.xsl", &text);
        let error = nimloth_xslt::Stylesheet::builder().compile(&module.root()).unwrap_err();
        let line = error.origin().and_then(|o| o.line);
        assert!(error.is(code) && line == Some(3), "{content}: {error}");
    }
    for element in ["<a/>", "<xsl:template xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/>"] {
        let error = nimloth_xslt::Stylesheet::builder().compile(&document("s.xsl", element).root()).unwrap_err();
        assert!(error.origin().is_some_and(|o| o.module.is_some()), "{error}");
    }
}
