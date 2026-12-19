//! Functions of the host in stylesheets, queries and Schematron (ADR 0035).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use nimloth::schematron::{Schema, Validation};
use nimloth::xquery::{Execution, ModuleFunction, Query, QueryBuilder};
use nimloth::xslt::{Outcome, Stylesheet, StylesheetBuilder, Transformation};
use nimloth::{
    AtomicValue, Document, Error, EvaluationLimits, FunctionCall, Item, QName, Resources, Result, Sequence,
    SharedFunctionHost,
};

fn my(local: &str) -> QName {
    QName::new(Some("urn:my"), local)
}

fn text(value: &Sequence) -> String {
    value.iter().map(|item| item.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

/// `my:get` gives its argument with a prefix, and `my:fail` an error.
fn host(prefix: &str) -> SharedFunctionHost {
    let prefix = prefix.to_owned();
    Arc::new(move |call: &FunctionCall<'_>| match call.name().local_name() {
        "get" => Ok(AtomicValue::from(format!("{prefix}{}", text(&call.arguments()[0]))).into()),
        "kind" => Ok(AtomicValue::from(call.arguments()[0].len() as i64).into()),
        _ => Err(Error::custom(QName::new(Some("urn:host"), "offline"), "no data").with_source(Offline(3))),
    })
}

#[derive(Debug, PartialEq)]
struct Offline(u32);

impl std::fmt::Display for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "table {} is offline", self.0)
    }
}

impl std::error::Error for Offline {}

fn assert_offline(error: &Error) {
    assert_eq!(error.code(), &QName::new(Some("urn:host"), "offline"), "{error}");
    assert_eq!(error.message(), "no data");
    assert_eq!(error.source_as::<Offline>(), Some(&Offline(3)));
}

fn sheets() -> StylesheetBuilder {
    Stylesheet::builder()
        .declare_function(my("get"), &["xs:string"], "xs:string")
        .and_then(|b| b.declare_function(my("fail"), &[], "item()*"))
        .and_then(|b| b.function(my("twice"), &["xs:integer"], "xs:integer", twice))
        .unwrap()
}

fn twice(arguments: &[Sequence]) -> Result<Sequence> {
    let number: i64 = text(&arguments[0]).parse().unwrap();
    Ok(AtomicValue::from(2 * number).into())
}

fn module(content: &str) -> Document {
    Document::parse(&format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' expand-text='yes'
             xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:my='urn:my' xmlns:host='urn:host'
             xmlns:err='http://www.w3.org/2005/xqt-errors' xmlns:map='http://www.w3.org/2005/xpath-functions/map'
             exclude-result-prefixes='#all'>
           <xsl:output method='text'/>{content}</xsl:stylesheet>"
    ))
    .unwrap()
}

fn main_template(content: &str) -> String {
    format!("<xsl:template name='xsl:initial-template'>{content}</xsl:template>")
}

fn run_with(builder: StylesheetBuilder, content: &str) -> Outcome {
    let sheet = builder.compile(&module(content).root()).unwrap();
    Transformation::new(&sheet).functions(host("=")).run()
}

fn transformed(content: &str) -> String {
    written(run_with(sheets(), content))
}

fn written(outcome: Outcome) -> String {
    outcome.into_result().unwrap().principal().serialize().unwrap()
}

#[test]
fn every_transformation_has_its_own_host() {
    let sheet = sheets().compile(&module(&main_template("{my:get('a')} {my:twice(4)}")).root()).unwrap();
    for prefix in ["x", "y"] {
        let outcome = Transformation::new(&sheet).functions(host(prefix)).run();
        assert_eq!(written(outcome), format!("{prefix}a 8"));
    }
    // Closures do without a host, declared functions do not.
    let error = Transformation::new(&sheet).run().into_result().unwrap_err();
    assert!(error.is("XPDY0002"), "{error}");
}

#[test]
fn arguments_and_results_have_the_types() {
    let f = "<xsl:variable name='d'><n>4</n></xsl:variable>{my:twice($d/n)} {$d/n ! my:twice#1(.)} {my:get($d/n)}";
    assert_eq!(transformed(&main_template(f)), "8 8 =4");
    let wrong: SharedFunctionHost = Arc::new(|_: &FunctionCall<'_>| Ok(AtomicValue::from(1).into()));
    let sheet = sheets().compile(&module(&main_template("{my:get('a')}")).root()).unwrap();
    let error = Transformation::new(&sheet).functions(wrong).run().into_result().unwrap_err();
    assert!(error.is("XPTY0004"), "{error}");
    let error = sheets().compile(&module(&main_template("{my:get(1)}")).root());
    let error = error.map(|s| Transformation::new(&s).functions(host("")).run().into_result());
    assert!(error.map_or_else(|e| e, |r| r.unwrap_err()).is("XPTY0004"));
    let error = sheets().compile(&module(&main_template("{my:get()}")).root()).unwrap_err();
    assert!(error.is("XPST0017"), "{error}");
}

#[test]
fn names_and_types_are_checked() {
    let declare = |name, ty: &str| Stylesheet::builder().declare_function(name, &[ty], "item()*").unwrap_err();
    for name in [
        QName::new(None, "f"),
        QName::new(Some("http://www.w3.org/1999/XSL/Transform"), "original"),
        QName::new(Some("http://www.w3.org/2005/xpath-functions"), "mine"),
    ] {
        assert_eq!(declare(name, "item()*").code().local_name(), "NMLT0005");
    }
    assert!(declare(my("f"), "xs:strin").is("XPST0051"));
    assert!(declare(my("f"), "item(").is("XPST0003"));
    let twice = sheets().declare_function(my("get"), &["item()"], "item()").unwrap_err();
    assert_eq!(twice.code().local_name(), "NMLT0005");
    // The number of arguments tells functions apart.
    assert!(sheets().declare_function(my("get"), &["item()", "item()"], "item()").is_ok());
}

#[test]
fn functions_of_the_stylesheet_take_precedence() {
    let own = |attributes: &str| {
        let function = "<xsl:param name='s'/><xsl:sequence select='\"own \" || $s'/>";
        format!("<xsl:function name='my:get' as='xs:string' {attributes}>{function}</xsl:function>")
            + &main_template("{my:get('a')} {function-lookup(xs:QName('my:get'), 1)('b')}")
    };
    assert_eq!(transformed(&own("")), "own a own b");
    assert_eq!(transformed(&own("override-extension-function='yes'")), "own a own b");
    assert_eq!(transformed(&own("override-extension-function='no'")), "=a =b");
    assert_eq!(transformed(&own("override='no'")), "=a =b");
    // Without the function of the host, there is only one.
    let sheet = Stylesheet::builder().compile(&module(&own("override-extension-function='no'")).root()).unwrap();
    assert_eq!(written(Transformation::new(&sheet).run()), "own a own b");
}

#[test]
fn static_expressions_know_the_functions() {
    let available = "<xsl:text use-when=\"function-available('my:get')\">yes</xsl:text>
        <xsl:text use-when=\"function-available('my:get', 2)\">no</xsl:text>
        <xsl:text use-when='my:twice(2) = 4'> 4</xsl:text>{function-available('my:get')}";
    assert_eq!(transformed(&main_template(available)), "yes 4true");
    let error = sheets().compile(&module(&main_template("<a xsl:use-when='my:fail()'/>")).root()).unwrap_err();
    assert!(error.is("XPDY0002"), "{error}");
}

#[test]
fn packages_and_xsl_evaluate_have_the_functions() {
    let package = Document::parse(
        "<xsl:package name='urn:p' version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:my='urn:my'>
           <xsl:function name='my:used' visibility='public'><xsl:sequence select='my:get(\"p\")'/></xsl:function>
         </xsl:package>",
    )
    .unwrap();
    let content = "<xsl:use-package name='urn:p'/>".to_owned() + &main_template("{my:used()} {my:get('m')}");
    assert_eq!(written(run_with(sheets().package(package.root()), &content)), "=p =m");

    let evaluate = "<xsl:evaluate xpath='\"my:get(string(my:twice(2)))\"'/>";
    assert_eq!(transformed(&main_template(evaluate)), "=4");
    // One that the stylesheet hides is not replaced by that of the host.
    let private = "<xsl:function name='my:get'><xsl:param name='s'/>own</xsl:function>".to_owned();
    let error = run_with(sheets(), &(private + &main_template(evaluate))).into_result().unwrap_err();
    assert!(error.is("XTDE3160"), "{error}");
}

#[test]
fn errors_come_out_unchanged_and_can_be_caught() {
    for content in [
        "{my:fail()}",
        "<xsl:variable name='v' select='my:fail()'/>{$v}",
        "<xsl:for-each select='1 to 3'>{my:fail()}</xsl:for-each>",
        "<xsl:perform-sort select='2, 1'><xsl:sort select='my:fail()'/></xsl:perform-sort>",
        "<xsl:evaluate xpath='\"my:fail()\"'/>",
    ] {
        let error = run_with(sheets(), &main_template(content)).into_result().unwrap_err();
        assert_offline(&error);
    }
    let caught =
        "<xsl:try select='my:fail()'><xsl:catch errors='host:offline'>{$err:description}</xsl:catch></xsl:try>";
    assert_eq!(transformed(&main_template(caught)), "no data");
}

#[test]
fn functions_that_leave_keep_the_host() {
    let sheet = "<xsl:function name='my:items' visibility='public'>
        <xsl:sequence select='my:get#1, function($x) { my:get($x) }, my:get(?)'/></xsl:function>";
    let compiled = sheets().compile(&module(sheet).root()).unwrap();
    let run = Transformation::new(&compiled).functions(host("#")).build_tree(false);
    let results = run.initial_function(my("items"), Vec::new()).run().into_result().unwrap();
    let functions = results.principal().value().clone();
    drop(results);
    let expression = nimloth::XPath::builder().variable("f").unwrap().compile("$f ! .('z')").unwrap();
    let value = expression.context().variable("f", functions).unwrap().evaluate().unwrap();
    assert_eq!(text(&value), "#z #z #z");
}

#[test]
fn fn_transform_passes_the_functions_on() {
    let inner = "\"&lt;a xsl:version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:my='urn:my' \
        v='{my:get(\"\"i\"\")}'/>\"";
    let call = format!("map {{ 'stylesheet-text': {inner}, 'source-node': parse-xml('&lt;r/>') }}");
    let content = main_template(&format!("<xsl:value-of select=\"{}\"/>", "x"))
        .replace("select=\"x\"", &format!("select='transform({})?output/*/@v'", call.replace('\'', "&apos;")));
    assert_eq!(transformed(&content), "=i");
}

#[test]
fn work_is_limited() {
    let sheet = sheets().compile(&module(&main_template("{(1 to 100000) ! my:twice(.)}")).root()).unwrap();
    let limits = EvaluationLimits::default().max_steps(10_000);
    let error = Transformation::new(&sheet).limits(limits.clone()).run().into_result().unwrap_err();
    assert!(error.is("XPDY0130"), "{error}");
    let greedy: SharedFunctionHost = Arc::new(|call: &FunctionCall<'_>| {
        call.budget().spend(1_000_000)?;
        Ok(AtomicValue::from("").into())
    });
    let sheet = sheets().compile(&module(&main_template("{my:get('')}")).root()).unwrap();
    let run = Transformation::new(&sheet).functions(greedy).limits(limits);
    assert!(run.run().into_result().unwrap_err().is("XPDY0130"));
}

#[test]
fn streamed_documents() {
    let sheets = || sheets().declare_function(my("kind"), &["node()*"], "xs:integer").unwrap();
    let content = |select: &str| {
        let template = format!("<xsl:template match='/'><xsl:for-each select='a/b'>{{{select}}} </xsl:for-each>");
        module(&format!("<xsl:mode streamable='yes'/>{template}</xsl:template>"))
    };
    let run = |builder: StylesheetBuilder, select: &str| -> Result<(String, usize)> {
        let sheet = builder.compile(&content(select).root())?;
        let mut resources = Resources::new();
        resources.add_reader("urn:in", || Ok(Box::new(&b"<a><b n='1'>x<c/></b><b n='2'>y<c/></b></a>"[..])));
        let run = Transformation::new(&sheet).functions(host("=")).resources(Arc::new(resources));
        let outcome = run.source_uri("urn:in").run();
        let streamed = outcome.streamed_documents();
        Ok((outcome.into_result()?.principal().serialize()?, streamed))
    };
    // Atomic values are read on the way, by the rules of §19.8.8.14 for functions without streamability.
    let checked = || sheets().check_streamability(true);
    assert_eq!(run(checked(), "my:get(.)").unwrap(), ("=x =y ".into(), 1));
    assert_eq!(run(checked(), "my:get(@n)").unwrap(), ("=1 =2 ".into(), 1));
    // Nodes may go anywhere in a function.
    assert!(run(checked(), "my:kind(c)").unwrap_err().is("XTSE3430"));
    assert_eq!(run(sheets(), "my:kind(c)").unwrap().0, "1 1 ");
    assert_eq!(run(checked(), "my:kind(copy-of(c))").unwrap(), ("1 1 ".into(), 1));
}

/// What a host gets of a streamed document is still there when it looks.
#[test]
fn streamed_nodes_in_the_host() {
    let builder = Stylesheet::builder().declare_function(my("look"), &["node()*"], "xs:string").unwrap();
    let content = "<xsl:mode streamable='yes'/><xsl:template match='/'>
        <xsl:for-each select='a/b'>{my:look(.)}|</xsl:for-each></xsl:template>";
    let sheet = builder.compile(&module(content).root()).unwrap();
    let look: SharedFunctionHost = Arc::new(|call: &FunctionCall<'_>| {
        let Some(Item::Node(node)) = call.arguments()[0].first() else { return Ok(Sequence::empty()) };
        let names: Vec<_> = node.children().filter_map(|n| n.name().map(|n| n.local_name().to_owned())).collect();
        Ok(AtomicValue::from(format!("{} {} {}", node.string_value(), names.join(","), node.string_value())).into())
    });
    let mut resources = Resources::new();
    resources.add_reader("urn:in", || Ok(Box::new(&b"<a><b>x<c/><d>1</d></b><b>y<e/></b></a>"[..])));
    let run = Transformation::new(&sheet).functions(look).resources(Arc::new(resources));
    assert_eq!(written(run.source_uri("urn:in").run()), "x1 c,d x1|y e y|");
}

fn queries() -> QueryBuilder {
    Query::builder()
        .namespace("my", "urn:my")
        .and_then(|b| b.declare_function(my("get"), &["xs:string"], "xs:string"))
        .and_then(|b| b.declare_function(my("fail"), &[], "item()*"))
        .and_then(|b| b.function(my("twice"), &["xs:integer"], "xs:integer", twice))
        .unwrap()
}

fn queried(builder: QueryBuilder, query: &str) -> Result<String> {
    let query = builder.compile(query)?;
    Ok(text(Execution::new(&query).functions(host("=")).run()?.value()))
}

#[test]
fn queries_have_the_functions() {
    for (query, expected) in [
        ("my:get('a'), my:twice(3)", "=a 6"),
        ("declare function my:get($s as xs:string) as xs:string external; my:get('a')", "=a"),
        ("declare function local:f($s) { my:get($s) }; for $i in ('a', 'b') return local:f($i)", "=a =b"),
        ("declare variable $v := my:get('v'); <a b='{$v}'>{my:get('c')}</a>/(@b, text())", "=v =c"),
        ("my:get#1('a'), ('x' => my:get()), function-lookup(xs:QName('my:get'), 1)('b')", "=a =x =b"),
        ("try { my:fail() } catch Q{urn:host}offline { $err:description }", "no data"),
    ] {
        assert_eq!(queried(queries(), query).unwrap(), expected, "{query}");
    }
    let query = queries().compile("my:get('a')").unwrap();
    assert_eq!(text(Execution::new(&query).functions(host("1")).run().unwrap().value()), "1a");
    assert_eq!(text(Execution::new(&query).functions(host("2")).run().unwrap().value()), "2a");
    assert!(Execution::new(&query).run().unwrap_err().is("XPDY0002"));
}

#[test]
fn errors_of_queries() {
    for query in [
        "my:fail()",
        "declare variable $v := my:fail(); 1, $v",
        "declare function local:f() { my:fail() }; <a>{local:f()}</a>",
        "for $i in 1 to 3 order by my:fail() return $i",
    ] {
        assert_offline(&queried(queries(), query).unwrap_err());
    }
    let own = "declare function my:get($s as xs:string) as xs:string { $s }; my:get('a')";
    assert!(queried(queries(), own).unwrap_err().is("XQST0034"));
    assert!(queried(queries(), "my:get()").unwrap_err().is("XPST0017"));
    assert_eq!(
        queries().declare_function(QName::new(None, "f"), &[], "item()*").unwrap_err().code().local_name(),
        "NMLT0005"
    );
}

#[test]
fn modules_have_the_functions() {
    let library = "module namespace m = 'urn:m'; declare namespace my = 'urn:my';
        declare function m:f() { my:get('m') };";
    let builder = || queries().module("urn:m", None, library);
    assert_eq!(queried(builder(), "import module namespace m = 'urn:m'; m:f()").unwrap(), "=m");
    let load = "load-xquery-module('urn:m')?functions(QName('urn:m', 'f'))?0()";
    assert_eq!(queried(builder(), load).unwrap(), "=m");
    // A stylesheet passes its host on to the modules that it loads.
    let mut resources = Resources::new();
    resources.set_module_loader(Some(Arc::new(ModuleFunction::of(builder()))));
    let select = load.replace('\'', "\"");
    let sheet = sheets().compile(&module(&main_template(&format!("{{{select}}}"))).root()).unwrap();
    let run = Transformation::new(&sheet).functions(host("+")).resources(Arc::new(resources));
    assert_eq!(written(run.run()), "+m");
}

#[test]
fn schematron_has_the_functions() {
    let schema = Document::parse(
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt3'>
           <ns prefix='my' uri='urn:my'/>
           <pattern><rule context='item'>
             <assert test='my:known(@code)'>There is no code <value-of select='@code'/>.</assert>
           </rule></pattern>
         </schema>",
    )
    .unwrap();
    let builder = Schema::builder().declare_function(my("known"), &["xs:string"], "xs:boolean").unwrap();
    let schema = builder.compile(&schema.root()).unwrap();
    let document = Document::parse("<r><item code='A'/><item code='B'/></r>").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    for (known, message) in [("A", "There is no code B."), ("B", "There is no code A.")] {
        let count = Arc::clone(&calls);
        let host: SharedFunctionHost = Arc::new(move |call: &FunctionCall<'_>| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(AtomicValue::from(text(&call.arguments()[0]) == known).into())
        });
        let report = Validation::new(&schema).functions(host).run(&document.root()).unwrap();
        let messages: Vec<_> = report.findings().iter().map(|f| f.message().to_owned()).collect();
        assert_eq!(messages, [message]);
    }
    assert!(calls.load(Ordering::Relaxed) >= 4);
    assert!(schema.validate(&document.root()).unwrap_err().is("XPDY0002"));
}
