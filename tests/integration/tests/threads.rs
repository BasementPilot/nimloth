//! Threads that use the same document must not write to the same memory for every node (ADR 0038). Time
//! would be a bad test for it, but handles can be counted: while a result with nodes exists, the
//! document that the host has must have no more of them than before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::xquery::{Execution, Query};
use nimloth::xslt::{Stylesheet, TransformFunction, Transformation};
use nimloth::{Document, Item, Node, QName, Resources, Sequence, XPath};

const XML: &str = "<r><n a='1'>1</n><n a='2'>2</n><n a='3'>3</n></r>";

/// The value has three nodes of the tree of `root`, which does not count them.
fn detached(root: &Node, evaluate: impl FnOnce() -> Sequence) {
    let before = root.holders();
    let value = evaluate();
    assert_eq!(value.len(), 3);
    for (item, expected) in value.iter().zip(root.children().next().unwrap().children()) {
        let Item::Node(node) = item else { panic!("not a node") };
        assert_eq!(*node, expected);
        assert_eq!(node.root(), *root);
        assert!(node.document().ptr_eq(root.document()));
    }
    assert_eq!(root.holders(), before);
}

#[test]
fn expressions() {
    let document = Document::parse(XML).unwrap();
    let root = document.root();
    let all = XPath::compile("//n").unwrap();
    detached(&root, || all.evaluate(&document).unwrap());
    let variable = XPath::builder().variable("d").unwrap().compile("$d//n").unwrap();
    detached(&root, || variable.context().variable("d", Item::Node(root.clone())).unwrap().evaluate().unwrap());
}

#[test]
fn queries_and_stylesheets() {
    let document = Document::parse(XML).unwrap();
    let root = document.root();
    let d = || (QName::local("d"), Sequence::one(Item::Node(root.clone())));

    let query = Query::parse("//n").unwrap();
    let run = Execution::new(&query).source(root.clone());
    detached(&root, || run.run().unwrap().value().clone());
    let query = Query::parse("declare variable $d external; $d//n").unwrap();
    let run = Execution::new(&query).variable(d().0, d().1);
    detached(&root, || run.run().unwrap().value().clone());

    let sheet = |parameter: &str, select: &str| {
        Stylesheet::parse(&format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
             <xsl:output build-tree='no' method='adaptive'/>{parameter}
             <xsl:template match='/' name='xsl:initial-template'><xsl:sequence select='{select}'/></xsl:template>
             </xsl:stylesheet>"
        ))
        .unwrap()
    };
    let nodes = sheet("", "//n");
    let run = Transformation::new(&nodes).source(root.clone());
    detached(&root, || run.run().into_result().unwrap().principal().value().clone());
    let nodes = sheet("<xsl:param name='d'/>", "$d//n");
    let run = Transformation::new(&nodes).parameter(d().0, d().1);
    detached(&root, || run.run().into_result().unwrap().principal().value().clone());
}

#[test]
fn documents_of_resources() {
    let document = Document::parse(XML).unwrap();
    let root = document.root();
    let mut resources = Resources::new();
    resources.add_document("urn:d", document.as_xdm().clone());
    resources.add_collection(Some("urn:c"), vec![Item::Node(root.clone())]);
    let resources = Arc::new(resources);
    for source in ["doc('urn:d')//n", "collection('urn:c')//n"] {
        let expression = XPath::compile(source).unwrap();
        detached(&root, || expression.context().resources(Arc::clone(&resources)).evaluate().unwrap());
    }
}

/// It is still the same node, wherever it comes from.
#[test]
fn identity() {
    let document = Document::parse(XML).unwrap();
    let root = document.root();
    let mut resources = Resources::new();
    resources.add_document("urn:d", document.as_xdm().clone());
    let expression = XPath::builder().variable("d").unwrap().compile(
        "$d is . and doc('urn:d') is . and count($d//n | //n | doc('urn:d')//n) = 3 and empty($d//n except //n)
         and generate-id($d) = generate-id(.) and not($d << . or $d >> .)",
    );
    let value = expression
        .unwrap()
        .context()
        .item(root.clone())
        .variable("d", Item::Node(root))
        .unwrap()
        .resources(Arc::new(resources))
        .evaluate()
        .unwrap();
    assert!(value.effective_boolean_value().unwrap());
}

#[test]
fn results_keep_the_document() {
    let document = Document::parse(XML).unwrap();
    let weak = document.as_xdm().downgrade();
    let value = XPath::compile("//n[2]").unwrap().evaluate(&document).unwrap();
    drop(document);
    assert!(weak.is_alive());
    assert_eq!(value.first().unwrap().string_value().unwrap(), "2");
    drop(value);
    assert!(!weak.is_alive());
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn many_threads_with_one_document() {
    let document = Document::parse(XML).unwrap();
    let expression = XPath::compile("sum(//n) + count(//@a)").unwrap();
    let nine = || expression.evaluate(&document).unwrap().first().unwrap().string_value().unwrap() == "9";
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| (0..200).all(|_| nine()))).collect();
        assert!(threads.into_iter().all(|thread| thread.join().unwrap()));
    });
}

/// The results of two threads that call a function at the same moment.
#[cfg(not(target_family = "wasm"))]
fn at_once(function: &Sequence, resources: &Arc<Resources>) -> (Node, Node) {
    let barrier = std::sync::Barrier::new(2);
    let call = || {
        let call = XPath::builder().variable("f").unwrap().compile("$f()").unwrap();
        barrier.wait();
        let context = call.context().variable("f", function.clone()).unwrap().resources(Arc::clone(resources));
        context.evaluate().unwrap().first().and_then(Item::as_node).cloned().unwrap()
    };
    std::thread::scope(|scope| {
        let (a, b) = (scope.spawn(call), scope.spawn(call));
        (a.join().unwrap(), b.join().unwrap())
    })
}

/// A function that has left its program sees one value of a global variable and one document for a URI,
/// however often it is called, and by whom.
#[test]
fn functions_that_left_agree() {
    let mut resources = Resources::new();
    resources.add_text("urn:x", b"<x> <y/> </x>".to_vec());
    let resources = Arc::new(resources);
    let query = |text: &str| {
        let query = Query::parse(text).unwrap();
        Execution::new(&query).resources(Arc::clone(&resources)).run().unwrap().into_value()
    };
    let sheet = |body: &str| {
        let sheet = Stylesheet::parse(&format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:g='urn:g'>
             <xsl:strip-space elements='*'/>{body}
             <xsl:template name='xsl:initial-template' as='function(*)'><xsl:sequence select='g:f#0'/></xsl:template>
             </xsl:stylesheet>"
        ));
        let sheet = sheet.unwrap();
        let run = Transformation::new(&sheet).build_tree(false).resources(Arc::clone(&resources)).run();
        run.into_result().unwrap().principal().value().clone()
    };
    let slow = "sum(for $i in 1 to 3000 return $i mod 7)";
    let functions = [
        query("function() { doc('urn:x') }"),
        query(&format!("declare variable $g := <g>{{{slow}}}</g>; declare function local:f() {{ $g }}; local:f#0")),
        sheet("<xsl:function name='g:f'><xsl:sequence select='doc(&quot;urn:x&quot;)'/></xsl:function>"),
        sheet(&format!(
            "<xsl:variable name='g'><g><xsl:value-of select='{slow}'/></g></xsl:variable>
             <xsl:function name='g:f'><xsl:sequence select='$g'/></xsl:function>"
        )),
        sheet("<xsl:function name='g:f' new-each-time='no'><n/></xsl:function>"),
    ];
    let same = XPath::builder().variable("f").unwrap().compile("$f() is $f() and count($f() | $f()) = 1").unwrap();
    for (index, function) in functions.iter().enumerate() {
        #[cfg(not(target_family = "wasm"))]
        {
            let (a, b) = at_once(function, &resources);
            assert_eq!(a, b, "{index}");
        }
        let context = same.context().variable("f", function.clone()).unwrap();
        assert!(context.evaluate().unwrap().effective_boolean_value().unwrap(), "{index}");
    }
}

/// Stripped documents are still right after those that are gone were removed from the list.
#[test]
fn documents_that_are_stripped_many_times() {
    let sheet = Stylesheet::parse(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
         <xsl:strip-space elements='*'/><xsl:template name='xsl:initial-template'>
         <xsl:for-each select='1 to 200'><xsl:source-document href='urn:x'>
         <xsl:if test='//text()'>!</xsl:if></xsl:source-document></xsl:for-each></xsl:template></xsl:stylesheet>",
    )
    .unwrap();
    let mut resources = Resources::new();
    resources.add_text("urn:x", b"<x> <y/> </x>".to_vec());
    let result = Transformation::new(&sheet).resources(Arc::new(resources)).run().into_result().unwrap();
    assert!(!result.principal().serialize().unwrap().contains('!'));
}

/// What was registered last under a URI counts, and documents of collections are found by theirs.
#[test]
fn resources_with_the_same_uri() {
    let document = |text: &str| {
        Document::parse_with(text, &nimloth::ParseOptions::default().document_uri("urn:c".to_owned()))
            .unwrap()
            .as_xdm()
            .clone()
    };
    let text = |resources: &Resources, uri: &str| {
        let value = XPath::compile(&format!("string(doc('{uri}'))")).unwrap();
        let value = value.context().resources(Arc::new(resources.clone())).evaluate().map_err(|e| e.code().to_string());
        value.map(|v| v.first().unwrap().string_value().unwrap())
    };
    let reader = |text: &'static str| move || Ok(Box::new(text.as_bytes()) as Box<dyn std::io::Read + Send>);
    let mut resources = Resources::new();
    resources.add_document("urn:a", document("<a>document</a>"));
    resources.add_text("urn:a", b"<a>text</a>".to_vec());
    assert_eq!(text(&resources, "urn:a").unwrap(), "document");
    resources.add_reader("urn:a", reader("<a>reader</a>"));
    assert_eq!(text(&resources, "urn:a").unwrap(), "reader");
    resources.add_string("urn:a", "<a>string</a>");
    assert_eq!(text(&resources, "urn:a").unwrap(), "string");
    resources.remove("urn:a");
    assert!(text(&resources, "urn:a").unwrap_err().contains("FODC0002"));
    let items = |text: &str| vec![Item::Node(document(text).root())];
    resources.add_collection(None, items("<c>1</c>"));
    assert_eq!(text(&resources, "urn:c").unwrap(), "1");
    resources.add_collection(None, items("<c>2</c>"));
    assert_eq!(text(&resources, "urn:c").unwrap(), "2");
    resources.add_collection(None, Vec::new());
    assert!(text(&resources, "urn:c").is_err());
    // What is removed or replaced stays so when another collection changes.
    resources.add_collection(None, items("<c>3</c>"));
    resources.add_collection(Some("urn:other"), Vec::new());
    resources.remove("urn:c");
    resources.add_collection(Some("urn:other"), Vec::new());
    assert!(text(&resources, "urn:c").is_err());
    // Of two collections with a document, the other one has it still.
    resources.add_collection(Some("urn:a"), items("<c>4</c>"));
    resources.add_collection(Some("urn:b"), items("<c>5</c>"));
    assert_eq!(text(&resources, "urn:c").unwrap(), "4");
    resources.add_collection(Some("urn:a"), Vec::new());
    assert_eq!(text(&resources, "urn:c").unwrap(), "5");
}

/// Input of a host need not have an end.
#[test]
fn readers_without_an_end() {
    let resources = || {
        let mut resources = Resources::new();
        resources.add_reader("urn:x", || Ok(Box::new(std::io::repeat(b'x'))));
        resources
    };
    for expression in ["unparsed-text('urn:x')", "doc('urn:x')"] {
        let xpath = XPath::compile(expression).unwrap();
        let limits = nimloth::EvaluationLimits::default().max_steps(10_000);
        let error = xpath.context().resources(Arc::new(resources())).limits(limits).evaluate().unwrap_err();
        assert!(error.is("XPDY0130"), "{expression}: {error}");
        let token = nimloth::CancellationToken::new();
        token.cancel();
        let limits = nimloth::EvaluationLimits::default().max_steps(u64::MAX);
        let run = xpath.context().resources(Arc::new(resources())).limits(limits).cancellation(token).evaluate();
        assert_eq!(run.unwrap_err().code().local_name(), "NMLT0008", "{expression}");
    }
}

/// A program that other programs have functions of must not hold these functions itself.
#[test]
fn functions_do_not_keep_their_program() {
    let inner = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:g='urn:g'>
        <xsl:function name='g:id' visibility='public'><xsl:param name='x'/><xsl:sequence select='$x'/></xsl:function>
        </xsl:stylesheet>";
    let call = "transform(map{'stylesheet-node': $s, 'initial-function': QName('urn:g', 'id'),
        'function-params': [g:own#1], 'delivery-format': 'raw'})?output";
    let mut resources = Resources::new();
    resources.set_transformer(Some(Arc::new(TransformFunction::new())));
    let resources = Arc::new(resources);
    let wrapped = "let $f := CALL return function() { $f(1) }";
    for (ty, select) in [
        ("item()*", "CALL"),
        ("function(xs:integer) as item()*", "CALL"),
        ("item()*", wrapped),
        ("item()*", "[map{1: CALL(?)}]"),
    ] {
        let select = select.replace("CALL", call);
        let sheet = Stylesheet::parse(&format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:g='urn:g'
                 xmlns:xs='http://www.w3.org/2001/XMLSchema'>
             <xsl:output build-tree='no' method='adaptive'/><xsl:param name='s'/>
             <xsl:variable name='h' as='{ty}' select=\"{select}\"/>
             <xsl:function name='g:own'><xsl:param name='x'/><xsl:sequence select='$x, count($h)'/></xsl:function>
             <xsl:template name='xsl:initial-template'><xsl:sequence select='$h, g:own#1'/></xsl:template>
             </xsl:stylesheet>"
        ))
        .unwrap();
        let query = Query::parse(&format!(
            "declare namespace g = 'urn:g'; declare variable $s external;
             declare function g:own($x) {{ $x, count($h) }};
             declare variable $h as {ty} := {select}; $h, g:own#1"
        ))
        .unwrap();
        for is_query in [false, true] {
            let document = Document::parse(inner).unwrap();
            let weak = document.as_xdm().downgrade();
            let (name, value) = (QName::local("s"), Sequence::one(Item::Node(document.root())));
            drop(document);
            let result = if is_query {
                Execution::new(&query)
                    .resources(Arc::clone(&resources))
                    .variable(name, value)
                    .run()
                    .unwrap()
                    .value()
                    .clone()
            } else {
                let run = Transformation::new(&sheet).resources(Arc::clone(&resources)).parameter(name, value).run();
                run.into_result().unwrap().principal().value().clone()
            };
            assert_eq!(result.len(), 2);
            assert!(weak.is_alive());
            drop(result);
            assert!(!weak.is_alive(), "{is_query} {ty} {select}");
        }
    }
}
