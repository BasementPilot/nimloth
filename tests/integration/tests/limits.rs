//! Resource-limit and stack-safety regression tests. They run on the
//! default test thread (2 MiB stack), so they also catch stack overflows.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use pegnix::{Document, ErrorCategory, ParseOptions, XPath, serialize_node};

fn error_of(source: &str) -> pegnix::Error {
    match XPath::compile(source).and_then(|e| e.evaluate_without_context()) {
        Ok(v) => panic!("expected an error, got {v:?}"),
        Err(e) => e,
    }
}

#[test]
fn deep_parentheses_are_rejected_cleanly() {
    let ok = format!("{}1{}", "(".repeat(20), ")".repeat(20));
    assert!(XPath::compile(&ok).is_ok());
    let deep = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
    assert_eq!(error_of(&deep).category(), ErrorCategory::Limit);
}

#[test]
fn long_operator_chains_are_rejected_cleanly() {
    for op in ["+", "*", "|", "!", "/", "||", " and ", " or ", "=>count()"] {
        let chain = if op.starts_with("=>") { format!("1{}", op.repeat(100_000)) } else { vec!["1"; 100_000].join(op) };
        let e = error_of(&chain);
        assert!(e.category() == ErrorCategory::Limit, "{op}: {e}");
    }
}

#[test]
fn moderate_chains_still_work() {
    let chain = vec!["1"; 60].join("+");
    let r = XPath::compile(&chain).unwrap().evaluate_without_context().unwrap();
    assert_eq!(r.iter().next().unwrap().string_value(), "60");
}

#[test]
fn stack_budget_can_be_raised() {
    let deep = format!("{}1{}", "(".repeat(150), ")".repeat(150));
    let result = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || XPath::builder().stack_budget(32 << 20).compile(&deep).is_ok())
        .unwrap()
        .join()
        .unwrap();
    assert!(result);
}

#[test]
fn deep_unary_and_predicates() {
    let e = error_of(&format!("{}1", "-".repeat(100_000)));
    assert_eq!(e.category(), ErrorCategory::Limit);
    let e = error_of(&format!("1{}", "[1]".repeat(100_000)));
    assert_eq!(e.category(), ErrorCategory::Limit);
}

fn deep_document(depth: usize) -> Document {
    let xml = format!("{}x{}", "<a>".repeat(depth), "</a>".repeat(depth));
    Document::parse_with(&xml, &ParseOptions { max_depth: depth + 1, ..ParseOptions::default() }).unwrap()
}

#[test]
fn deep_documents_serialize_and_compare() {
    let doc = deep_document(4000);
    let xml = serialize_node(&doc.root());
    assert!(xml.starts_with("<a><a>"));
    let r = XPath::compile("deep-equal(/, /)").unwrap().evaluate(&doc).unwrap();
    assert_eq!(r.iter().next().unwrap().string_value(), "true");
    let r = XPath::compile("count(//a[not(*)]/ancestor::*)").unwrap().evaluate(&doc).unwrap();
    assert_eq!(r.iter().next().unwrap().string_value(), "3999");
}

#[test]
fn huge_ranges_do_not_materialize() {
    let eval = |s: &str| {
        XPath::compile(s)
            .unwrap()
            .evaluate_without_context()
            .unwrap()
            .iter()
            .map(|i| i.string_value())
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(eval("count(1 to 3000000000)"), "3000000000");
    assert_eq!(eval("exists(1 to 3000000000)"), "true");
    assert_eq!(eval("empty(10 to 1)"), "true");
    assert_eq!(eval("subsequence(1 to 3000000000, 2999999999)"), "2999999999 3000000000");
    assert_eq!(eval("subsequence(1 to 3000000000, -5, 8)"), "1 2");
    assert_eq!(eval("1000000000000000020001 = 1000000000000000000000 to 1000000000000500000003"), "true");
    assert_eq!(eval("2.5 = (1 to 5)"), "false");
    assert_eq!(eval("(1 to 5) = 3e0"), "true");
    assert_eq!(eval("0 > (1 to 1000000000000)"), "false");
    assert_eq!(eval("(1 to 1000000000000) > 999999999999"), "true");
    assert_eq!(eval("0e0 div 0e0 != (1 to 3)"), "true");
    assert_eq!(eval("'2' = (xs:untypedAtomic('2') cast as xs:untypedAtomic)"), "true");
    let e = error_of("'a' = (1 to 3)");
    assert!(e.is("XPTY0004"));
    let e = error_of("(1 to 3000000000)[2]");
    assert!(e.is("XPDY0130"), "{e}");
}
