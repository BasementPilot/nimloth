//! Resource-limit and stack-safety regression tests. They run on the
//! default test thread (2 MiB stack), so they also catch stack overflows.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth::{
    CancellationToken, Document, ErrorCategory, EvaluationLimits, LimitKind, ParseOptions, XPath, serialize_node,
};

fn error_of(source: &str) -> nimloth::Error {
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
    // Others do not nest: see chains.rs.
    for op in ["!", "/", " intersect ", " except ", "=>count()"] {
        let chain = if op.starts_with("=>") { format!("1{}", op.repeat(100_000)) } else { vec!["1"; 100_000].join(op) };
        let e = error_of(&chain);
        assert!(e.category() == ErrorCategory::Limit, "{op}: {e}");
    }
}

#[test]
fn moderate_chains_still_work() {
    let chain = vec!["1"; 60].join("+");
    let r = XPath::compile(&chain).unwrap().evaluate_without_context().unwrap();
    assert_eq!(r.iter().next().unwrap().string_value().unwrap(), "60");
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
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

/// The message says which of the limits was reached.
#[test]
fn messages_about_nesting() {
    let nested = |levels: usize| format!("{}1{}", "abs(".repeat(levels), ")".repeat(levels));
    let error = XPath::builder().stack_budget(64 << 10).compile(&nested(150)).unwrap_err();
    assert!(error.category() == ErrorCategory::Limit && error.message().contains("the stack budget"), "{error}");
    let budget = if cfg!(target_family = "wasm") { 512 << 10 } else { 1 << 20 };
    let error = XPath::builder().stack_budget(budget).compile(&"(".repeat(100_000)).unwrap_err();
    assert!(error.category() == ErrorCategory::Limit, "{error}");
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
    Document::parse_with(&xml, &ParseOptions::default().max_depth(depth + 1)).unwrap()
}

#[test]
fn deep_documents_serialize_and_compare() {
    let doc = deep_document(4000);
    let xml = serialize_node(&doc.root());
    assert!(xml.starts_with("<a><a>"));
    let r = XPath::compile("deep-equal(/, /)").unwrap().evaluate(&doc).unwrap();
    assert_eq!(r.iter().next().unwrap().string_value().unwrap(), "true");
    let r = XPath::compile("count(//a[not(*)]/ancestor::*)").unwrap().evaluate(&doc).unwrap();
    assert_eq!(r.iter().next().unwrap().string_value().unwrap(), "3999");
}

#[test]
fn huge_ranges_do_not_materialize() {
    let eval = |s: &str| {
        XPath::compile(s)
            .unwrap()
            .evaluate_without_context()
            .unwrap()
            .iter()
            .map(|i| i.string_value().unwrap())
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
    assert_eq!(eval("(1 to 3000000000)[2999999999]"), "2999999999");
    assert_eq!(eval("count((1 to 3000000000)[3000000001]), (1 to 3000000000)[1.5], (3 to 1)[1]"), "0");
    let e = error_of("count(reverse(1 to 3000000000))");
    assert!(e.is("XPDY0130"), "{e}");
}

/// What needs only the first items does not compute the others.
#[test]
fn first_items_are_enough() {
    let many = "(1 to 3000000000)";
    for (source, expected) in [
        (format!("some $i in {many} satisfies $i = 5"), "true"),
        (format!("every $i in {many} satisfies $i < 5"), "false"),
        (format!("every $i in {many}[. mod 2 = 0] ! (. idiv 2) satisfies $i < 5"), "false"),
        (format!("head({many})"), "1"),
        (format!("head({many}[. gt 7])"), "8"),
        (format!("exists({many}[. mod 7 = 0])"), "true"),
        (format!("empty({many} ! (if (. lt 3) then () else .))"), "false"),
        (format!("({many} ! (. + 1))[3]"), "4"),
        (format!("string-join((for $i in {many}, $j in 1 to 2 return $i * 10 + $j)[position() lt 4], ' ')"), "11 12 21"),
        (format!("head(let $n := 2 return for $i in {many} return $i * $n)"), "2"),
        (format!("head((if (true()) then () else 1, {many}))"), "1"),
        // Positions and sizes are those of the whole sequence.
        (format!("head({many}[position() = 4])"), "4"),
        ("head((1 to 9)[last()])".to_owned(), "9"),
        ("head((1 to 9) ! (last() - position()))".to_owned(), "8"),
        ("head((for $i in 1 to 9 return $i * 2)[last() - 1])".to_owned(), "16"),
        ("head((for $i in 1 to 9 return $i * 2)[position() = last()])".to_owned(), "18"),
        ("string-join(((5, 6, 7) ! (position() * 10 + last()))[position() le 2], ' ')".to_owned(), "13 23"),
        ("string-join((1 to 10)[. mod 5 = 0], ' ')".to_owned(), "5 10"),
        ("string-join((1 to 10)[if (. = 3) then 3 else false()], ' ')".to_owned(), "3"),
        ("let $p := 3 return (11 to 20)[$p]".to_owned(), "13"),
        // Variables keep their values while items are visited.
        (
            "some $x in (for $y in (1, 2), $z in ($y, $y * 10) return $y + $z) satisfies (let $y := 100 return $x = 22)"
                .to_owned(),
            "true",
        ),
        ("every $x in () satisfies false()".to_owned(), "true"),
        // Errors behind the first item do not matter, those before it do.
        ("head((1, error()))".to_owned(), "1"),
        ("exists(for $i in (1, 0) return 1 idiv $i)".to_owned(), "true"),
    ] {
        assert_eq!(eval_string(&source), expected, "{source}");
    }
    assert!(error_of("exists(for $i in (0, 1) return 1 idiv $i)").is("FOAR0001"));
    assert!(error_of("head((1 to 9)[(1, 2)])").is("FORG0006"));
    // Without a first item the work is limited, and so is the nesting.
    let options = nimloth::EvaluationLimits::default().max_steps(100_000);
    let endless = XPath::compile("exists((1 to 3000000000)[. lt 0])").unwrap();
    assert!(endless.context().limits(options).evaluate().unwrap_err().is("XPDY0130"));
    let deep = format!("exists({}1{})", "(1, 2)[exists(".repeat(12), ")]".repeat(12));
    assert_eq!(eval_string(&deep), "true");
    let chain = format!("head((1, 2){})", " ! (. + 1)".repeat(40));
    assert_eq!(eval_string(&chain), "41");
}

#[test]
fn deeply_nested_arrays_and_maps_are_stack_safe() {
    // Built iteratively (no evaluator recursion), so depth is only bounded
    // by memory: dropping, comparing, atomizing and serializing them must
    // not recurse per level.
    let nested_array = "fold-left(1 to 100000, [1], function($a, $x) { [$a] })";
    let nested_map = "fold-left(1 to 100000, map{}, function($a, $x) { map{'k': $a} })";
    for source in [
        format!("count({nested_array})"),
        format!("count({nested_map})"),
        format!("count(data({nested_array}))"),
        format!("deep-equal({nested_array}, {nested_array})"),
        format!("deep-equal({nested_map}, {nested_map})"),
        format!("count(array:flatten({nested_array}))"),
        format!("count(map:find({nested_map}, 'k'))"),
        "count(fold-left(1 to 100000, function() { 0 }, function($f, $x) { function() { $f } }))".to_owned(),
        "count(fold-left(1 to 100000, upper-case#1, function($f, $x) { $f(?) }))".to_owned(),
        "count(fold-left(1 to 100000, [], function($a, $x) { map { 'f': function() { $a } } }))".to_owned(),
    ] {
        let r = XPath::compile(&source).unwrap().evaluate_without_context();
        assert!(r.is_ok(), "{source}: {:?}", r.err());
    }
    // Calling a 100000-deep chain of partial applications hits the
    // evaluation depth limit cleanly.
    let deep_call = "fold-left(1 to 100000, upper-case#1, function($f, $x) { $f(?) })('a')";
    let e = XPath::compile(deep_call).unwrap().evaluate_without_context().unwrap_err();
    assert!(e.is("XPDY0130"), "{e}");
    let value = XPath::compile(nested_array).unwrap().evaluate_without_context().unwrap();
    let text = nimloth::serialize_adaptive(value.iter().next().unwrap());
    assert!(text.starts_with("[[[["));
    drop(value);
}

fn eval_string(source: &str) -> String {
    let r = XPath::compile(source).unwrap().evaluate_without_context().unwrap();
    r.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

#[test]
fn regex_nesting_is_bounded() {
    // Within the nesting limit the expression works.
    let ok = format!("{}a{}", "(".repeat(150), ")".repeat(150));
    assert_eq!(eval_string(&format!("matches('a', '{ok}')")), "true");
    let ok = format!("[{}a{}]", "a-[".repeat(150), "]".repeat(150));
    assert_eq!(eval_string(&format!("matches('b', '{ok}')")), "false");
    // Beyond it, a limit error instead of a stack overflow.
    let deep = format!("{}a{}", "(".repeat(50_000), ")".repeat(50_000));
    assert!(error_of(&format!("matches('a', '{deep}')")).is("XPDY0130"));
    let deep = format!("[{}a{}]", "a-[".repeat(50_000), "]".repeat(50_000));
    assert!(error_of(&format!("matches('a', '{deep}')")).is("XPDY0130"));
    // Huge counted repetitions are not expanded.
    assert_eq!(eval_string("matches('aaa', '^(a{1,1000000}){1,1000000}$')"), "true");
}

#[test]
fn deep_json_and_serialization_are_stack_safe() {
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert_eq!(eval_string(&format!("parse-json('{deep}') instance of array(*)")), "true");
    assert_eq!(
        eval_string(&format!("serialize(parse-json('{deep}'), map{{'method': 'json'}}) => string-length()")),
        "200000"
    );
    assert_eq!(eval_string(&format!("xml-to-json(json-to-xml('{deep}')) => string-length()")), "200000");
    // Indenting 100,000 levels would produce gigabytes: the serializer
    // stops at the string length limit instead.
    assert!(error_of(&format!("serialize(json-to-xml('{deep}'), map{{'indent': true()}})")).is("XPDY0130"));
    assert_eq!(eval_string(&format!("serialize(json-to-xml('{deep}')) => string-length() > 0")), "true");
    assert_eq!(
        eval_string(&format!("serialize(parse-json('{deep}'), map{{'method': 'adaptive'}}) => string-length()")),
        "200000"
    );
    let xml = format!("{}{}", "<a>".repeat(4000), "</a>".repeat(4000));
    assert_eq!(eval_string(&format!("count(parse-xml-fragment('{xml}')//a)")), "4000");
    // Deeper documents hit the parser's nesting limit (not a parse error).
    let deeper = format!("{}{}", "<a>".repeat(50_000), "</a>".repeat(50_000));
    assert_eq!(error_of(&format!("parse-xml('{deeper}')")).category(), ErrorCategory::Limit);
    assert_eq!(eval_string(&format!("path((parse-xml('{xml}')//a)[last()]) => string-length() > 0")), "true");
}

/// Inputs that once took quadratic time or ignored a limit; each must
/// finish quickly, here with sizes that made the old code take minutes.
#[test]
fn hostile_inputs_stay_cheap() {
    let zeros = "string-join((1 to 300000) ! '0')";
    assert_eq!(eval_string(&format!("string-length(format-integer(1, {zeros}))")), "300000");
    assert_eq!(eval_string(&format!("string-length(format-number(1, {zeros}))")), "300000");
    assert_eq!(eval_string(&format!("format-number(xs:decimal('0.' || {zeros} || '1'), '0.0')")), "0.0");
    assert!(error_of("format-date(xs:date('2020-01-01'), '[Y,3000000000-*]')").is("XPDY0130"));
    let uca = "http://www.w3.org/2013/collation/UCA";
    let find = "contains(string-join((1 to 40000) ! 'a'), string-join((1 to 20000) ! 'a') || 'b'";
    assert_eq!(eval_string(&format!("{find}, '{uca}')")), "false");
    let attributes = "'<a ' || string-join((1 to 40000) ! ('a' || . || '=\"1\"'), ' ') || '/>'";
    assert_eq!(eval_string(&format!("count(parse-xml({attributes})/a/@*)")), "40000");
    let declared =
        "'<!DOCTYPE a [<!ATTLIST a ' || string-join((1 to 20000) ! ('a' || . || ' CDATA \"1\"'), ' ') || '>]><a/>'";
    assert_eq!(eval_string(&format!("count(parse-xml({declared})/a/@*)")), "20000");
}

#[test]
fn diagnostics_name_and_locate() {
    let message = |source: &str| error_of(source).to_string();
    assert!(message("$b").contains("variable $b is not declared"));
    assert!(message("nope(1)").contains("unknown function fn:nope"));
    assert!(message("parse-json('[1 2]')").contains("JSON character 4"));
    assert!(message("parse-xml('<a><b></a>')").contains("XML line 1, column"));
}

#[test]
fn errors_say_which_limit_it_was() {
    let kind = |source: &str, limits: EvaluationLimits| {
        let error = XPath::compile(source).and_then(|e| e.context().limits(limits).evaluate()).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
        (error.code().local_name().to_owned(), error.limit_kind().unwrap())
    };
    let default = EvaluationLimits::default;
    let endless = "let $f := function($f, $n) { 1 + $f($f, $n + 1) } return $f($f, 1)";
    assert_eq!(kind(endless, default()), ("XPDY0130".into(), LimitKind::Depth));
    assert_eq!(kind(endless, default().max_steps(50)), ("XPDY0130".into(), LimitKind::Steps));
    assert_eq!(kind("sum((1 to 1000000) ! 1)", default().max_steps(500)), ("XPDY0130".into(), LimitKind::Steps));
    assert_eq!(kind("(1 to 100) ! 1", default().max_sequence_length(10)), ("XPDY0130".into(), LimitKind::Other));
    let deep = format!("{}1{}", "(".repeat(1000), ")".repeat(1000));
    assert_eq!(kind(&deep, default()), ("NMLT0001".into(), LimitKind::Depth));

    let token = CancellationToken::new();
    token.cancel();
    let error = XPath::compile("1 to 10").unwrap().context().cancellation(token).evaluate().unwrap_err();
    assert_eq!(error.limit_kind(), Some(LimitKind::Cancelled));
    let error = Document::parse_with(&"<a>".repeat(100_000), &ParseOptions::default()).unwrap_err();
    assert_eq!(error.limit_kind(), Some(LimitKind::Depth));
    assert_eq!(error_of("1 div 0").limit_kind(), None);
}

/// Functions that have left their program keep its variables, which can be functions of the same kind.
#[test]
fn chains_of_programs_are_dropped_in_turn() {
    use nimloth::xquery::{Execution, Query};
    use nimloth::xslt::{Stylesheet, Transformation};
    let name = nimloth::QName::local("f");
    let links = if cfg!(target_family = "wasm") { 500 } else { 5000 };
    let query = Query::builder().compile("declare variable $f external; function() { (count($f), 1)[1] }").unwrap();
    let mut last = nimloth::Sequence::empty();
    for _ in 0..links {
        last = Execution::new(&query).variable(name.clone(), last).run().unwrap().into_value();
    }
    drop(last);
    let sheet = Stylesheet::parse(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:g='urn:g'>
         <xsl:param name='f'/><xsl:function name='g:f'><xsl:sequence select='count($f)'/></xsl:function>
         <xsl:template name='xsl:initial-template' as='function(*)'><xsl:sequence select='g:f#0'/></xsl:template>
         </xsl:stylesheet>",
    )
    .unwrap();
    let mut last = nimloth::Sequence::empty();
    for _ in 0..links {
        let outcome = Transformation::new(&sheet).build_tree(false).parameter(name.clone(), last).run();
        last = outcome.into_result().unwrap().principal().value().clone();
    }
    drop(last);
}

/// The types of functions: neither the number of parameters nor the depth of partial applications matters.
#[test]
fn types_of_functions() {
    let value = |source: &str| {
        let r = XPath::compile(source).and_then(|e| e.evaluate_without_context());
        r.unwrap_or_else(|e| panic!("{source}: {e}"))
            .iter()
            .map(|i| i.string_value().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    for (function, shown) in [
        ("concat#2000000000", "false true"),
        ("function-lookup(xs:QName('fn:concat'), 4000000000)", "false true"),
        ("concat#2", "false true"),
        ("upper-case#1", "true true"),
        ("concat('a', ?)", "true true"),
        ("concat(?, 'a', ?)", "false true"),
    ] {
        let test = format!(
            "let $f := {function} return ($f instance of function(xs:string) as xs:string, $f instance of function(*))"
        );
        assert_eq!(value(&test), shown, "{function}");
    }
    let nested = "let $f := fold-left(1 to 60000, abs#1, function($m, $i) { let $g := $m return $g(?) }) return";
    assert_eq!(value(&format!("{nested} $f instance of function(xs:integer) as item()?")), "true");
    assert_eq!(value(&format!("{nested} $f instance of function(xs:string) as item()?")), "false");
    assert_eq!(value(&format!("{nested} function-arity($f)")), "1");
    let called = format!("{nested} for-each(1, $f)");
    assert_eq!(error_of(&called).category(), ErrorCategory::Limit);
}
