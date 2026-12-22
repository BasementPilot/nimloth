//! Mistakes that a search for them found. Each case failed before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, document, fails, gives, yields};
use nimloth_functions::EvaluationLimits;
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
