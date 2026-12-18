//! Public API guarantees.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::{Document, Expression, XPath};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn compiled_expressions_and_documents_are_thread_safe() {
    assert_send_sync::<Expression>();
    assert_send_sync::<Document>();
    assert_send_sync::<nimloth::Sequence>();
    assert_send_sync::<nimloth::Error>();
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn one_expression_many_threads() {
    let expression = Arc::new(XPath::compile("sum(//n)").unwrap());
    let handles: Vec<_> = (1..=8)
        .map(|i| {
            let expression = Arc::clone(&expression);
            std::thread::spawn(move || {
                let xml = format!("<r>{}</r>", (1..=i).map(|n| format!("<n>{n}</n>")).collect::<String>());
                let doc = Document::parse(&xml).unwrap();
                expression.evaluate(&doc).unwrap().iter().next().unwrap().string_value().unwrap()
            })
        })
        .collect();
    let sums: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(sums, ["1", "3", "6", "10", "15", "21", "28", "36"]);
}

#[test]
fn variables_must_be_declared_and_supplied() {
    let e = XPath::builder().variable("x").unwrap().compile("$x + 1").unwrap();
    assert!(e.evaluate_without_context().unwrap_err().is("XPDY0002"));
    assert_eq!(
        e.context().variable("x", 41).unwrap().evaluate().unwrap().iter().next().unwrap().string_value().unwrap(),
        "42"
    );
    assert!(e.context().variable("y", 1).is_err());
    assert!(XPath::compile("$x").unwrap_err().is("XPST0008"));
    assert!(XPath::builder().variable("1bad").is_err());
    let q = XPath::builder().namespace("p", "urn:p").unwrap().variable("p:v").unwrap().compile("$Q{urn:p}v").unwrap();
    assert_eq!(
        q.context()
            .variable("Q{urn:p}v", "ok")
            .unwrap()
            .evaluate()
            .unwrap()
            .iter()
            .next()
            .unwrap()
            .string_value()
            .unwrap(),
        "ok"
    );
    assert!(XPath::builder().namespace("xml", "urn:x").is_err());
}

#[test]
fn errors_carry_locations_and_categories() {
    let e = XPath::compile("1 +\n  )").unwrap_err();
    assert!(e.is("XPST0003"));
    assert_eq!(e.location().unwrap().line, 2);
    assert_eq!(e.category(), nimloth::ErrorCategory::Static);
    let e = XPath::compile("1 div 0").unwrap().evaluate_without_context().unwrap_err();
    assert_eq!(e.category(), nimloth::ErrorCategory::Dynamic);
    assert!(e.location().is_some());
}

#[test]
fn grammar_precedence() {
    let eval = |s: &str| {
        XPath::compile(s)
            .and_then(|e| e.evaluate_without_context())
            .map(|r| r.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" "))
    };
    assert_eq!(eval("1 to 3 ! (. * 2)").unwrap(), "1 2 3 4 5 6");
    assert_eq!(eval("-1 ! (. + 1)").unwrap(), "-2");
    // `to` binds tighter than `||`, which needs single operands.
    assert!(eval("'a' || 1 to 2").unwrap_err().is("XPTY0004"));
    assert_eq!(eval("2 * 3 = 6 and 1 < 2").unwrap(), "true");
    assert_eq!(eval("-2 => abs()").unwrap(), "2");
    assert_eq!(eval("1 cast as xs:string instance of xs:string").unwrap(), "true");
    assert!(eval("1 cast as xs:integer cast as xs:string").unwrap_err().is("XPST0003"));
    assert!(eval("1 to 2 to 3").unwrap_err().is("XPST0003"));
    assert!(eval("1 eq 1 eq 1").unwrap_err().is("XPST0003"));
    assert_eq!(eval("(1, 2) treat as item()+ instance of xs:integer+").unwrap(), "true");
}
