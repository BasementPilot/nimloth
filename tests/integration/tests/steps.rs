//! The step limit and cancellation of evaluations and validations.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use pegnix::{
    CancellationToken, Document, ErrorCategory, EvaluationLimits, Schema, Sequence, ValidationOptions, WorkBudget,
    XPath,
};

/// Far more than any of the limited evaluations needs.
const SOON: Duration = Duration::from_secs(20);

fn steps(max_steps: u64) -> EvaluationLimits {
    EvaluationLimits { max_steps, ..EvaluationLimits::default() }
}

fn run(source: &str, max_steps: u64) -> Result<Sequence, pegnix::Error> {
    XPath::compile(source).unwrap().context().limits(steps(max_steps)).evaluate()
}

fn text(result: &Sequence) -> String {
    result.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

/// Evaluating `source` must stop at the limit, and quickly.
#[track_caller]
fn stopped(source: &str) {
    let start = Instant::now();
    let e = run(source, 500_000).expect_err(source);
    assert!(e.is("XPDY0130") && e.category() == ErrorCategory::Limit, "{source}: {e}");
    assert!(start.elapsed() < SOON, "{source} took {:?}", start.elapsed());
}

/// `source` gives `expected` with few steps.
#[track_caller]
fn gives(source: &str, expected: &str) {
    assert_eq!(text(&run(source, 100_000).expect(source)), expected, "{source}");
}

/// An array that stands for 2^60 values without taking much memory.
const SHARED: &str = "let $d := fold-left(1 to 60, [1], function($x, $y) { [$x, $x] }) return ";

#[test]
fn loops_stop() {
    for source in [
        "count(for $a in 1 to 100000, $b in 1 to 100000 return $a)",
        "some $a in 1 to 100000, $b in 1 to 100000 satisfies $a + $b = 0",
        "every $a in 1 to 100000, $b in 1 to 100000 satisfies $a + $b > 0",
        "count((1 to 1000000000)[. = 0])",
        "count((1 to 1000000) ! (1 to 1000000) ! ())",
        "let $f := function($f, $n) { $f($f, $n - 1) + $f($f, $n - 2) } return
            let $g := function($g, $n) { if ($n < 2) then $n else $g($g, $n - 1) + $g($g, $n - 2) } return $g($g, 60)",
        "fold-left(1 to 1000000000, 0, function($a, $b) { $a })",
        "fold-right(1 to 100000, (), function($a, $b) { ($b, $a) })",
        "count(for-each(1 to 1000000000, function($x) { () }))",
        "count(filter(1 to 1000000000, function($x) { false() }))",
    ] {
        stopped(source);
    }
}

#[test]
fn work_inside_of_functions_counts() {
    for source in [
        "matches(string-join((1 to 1000000) ! 'a'), '(a|aa)*b')",
        "count((1 to 100000000) ! matches('aaaaaaaaaaaaaaaaaaaaaaaa', '(a*)*b'))",
        "count(for $i in 1 to 100000 return sort(1 to 100000))",
        "count(for $i in 1 to 100000 return string-join((1 to 10000) ! 'abc'))",
        "fold-left(1 to 100, 3, function($a, $b) { $a * $a })",
        "let $s := string-join((1 to 10000) ! 'abc') return count((1 to 1000000) ! contains($s, 'x'))",
        "let $s := string-join((1 to 10000) ! 'abc') return
            count((1 to 1000000) ! compare($s, $s, 'http://www.w3.org/2013/collation/UCA'))",
        "let $k := string-join((1 to 10000) ! 'abc') return
            index-of((1 to 10000) ! 'x', $k, 'http://www.w3.org/2013/collation/UCA')",
        "count((1 to 1000000) ! serialize((1 to 1000), map { 'method': 'adaptive' }))",
    ] {
        stopped(source);
    }
}

#[test]
fn shared_arrays_cannot_explode() {
    for rest in [
        "data($d)",
        "count($d ! data(.))",
        "sum($d)",
        "$d = 2",
        "array:flatten($d)",
        "deep-equal($d, $d)",
        "map:find($d, 1)",
        "serialize($d, map { 'method': 'json' })",
        "serialize($d, map { 'method': 'adaptive' })",
        "serialize($d)",
        "string-join($d)",
    ] {
        stopped(&format!("{SHARED}{rest}"));
    }
    // Other limits stop them when steps are not limited.
    for source in [
        format!("{SHARED}count(data($d))"),
        format!("{SHARED}array:flatten($d)"),
        format!("{SHARED}serialize($d, map {{ 'method': 'adaptive' }})"),
        "fold-left(1 to 60, [1], function($x, $y) { array:join(($x, $x)) })".to_owned(),
    ] {
        let limits = EvaluationLimits {
            max_sequence_length: 100_000,
            max_string_length: 100_000,
            ..EvaluationLimits::default()
        };
        let e = XPath::compile(&source).unwrap().context().limits(limits).evaluate().unwrap_err();
        assert!(e.is("XPDY0130"), "{source}: {e}");
    }
}

#[test]
fn small_evaluations_fit() {
    gives("sum(1 to 100)", "5050");
    gives("1 + 1", "2");
    gives("count(tokenize('a b c', ' '))", "3");
    gives(&format!("{SHARED}array:size($d)"), "2");
    // Constants are computed when compiling and cost nothing later.
    assert!(run("'a'", 1).is_ok());
    // Long computations are not done when compiling.
    let start = Instant::now();
    let expression = XPath::compile("count((1 to 100000000)[. = 0])").unwrap();
    assert!(start.elapsed() < SOON);
    assert!(expression.context().limits(steps(1000)).evaluate().unwrap_err().is("XPDY0130"));
}

#[test]
fn the_limit_is_exact() {
    let expression = XPath::compile("count(for $i in 1 to 500 return $i + 1)").unwrap();
    let budget = WorkBudget::unlimited();
    assert_eq!(text(&expression.context().evaluate_within(&budget).unwrap()), "500");
    let needed = budget.spent();
    assert!(needed >= 500, "{needed}");
    assert!(expression.context().limits(steps(needed)).evaluate().is_ok());
    assert!(expression.context().limits(steps(needed - 1)).evaluate().unwrap_err().is("XPDY0130"));
}

#[test]
fn a_budget_can_be_shared() {
    let expression = XPath::compile("count(for $i in 1 to 500 return $i + 1)").unwrap();
    let budget = WorkBudget::new(5_000);
    let finished = (0..100).take_while(|_| expression.context().evaluate_within(&budget).is_ok()).count();
    assert!((1..20).contains(&finished), "{finished}");
    // It replaces the limit of the context.
    assert!(expression.context().limits(steps(1)).evaluate_within(&WorkBudget::unlimited()).is_ok());
}

#[test]
fn limits_are_not_swallowed() {
    // `castable`, general comparisons and `or` must not hide them.
    let long = "string-join((1 to 100000) ! 'a')";
    for source in [
        format!("(1 to 10000) ! ({long} castable as xs:integer)"),
        format!("true() or count((1 to 100000000)[{long} = 'b']) = 0 and false()"),
        "count((1 to 100000000)[. castable as xs:NCName])".to_owned(),
    ] {
        match run(&source, 10_000) {
            Ok(v) => assert!(source.starts_with("true()"), "{source}: {v:?}"),
            Err(e) => assert!(e.is("XPDY0130"), "{source}: {e}"),
        }
    }
}

#[test]
fn cancellation() {
    let endless = "count(for $a in 1 to 1000000000, $b in 1 to 1000000000 return ())";
    let expression = XPath::compile(endless).unwrap();
    let token = CancellationToken::new();
    let other = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        other.cancel();
    });
    let start = Instant::now();
    let e = expression.context().cancellation(token.clone()).evaluate().unwrap_err();
    assert!(start.elapsed() < SOON);
    canceller.join().unwrap();
    assert_eq!(e.code().local_name(), "PGNX0008");
    assert_eq!(e.category(), ErrorCategory::Limit);
    // A token stays cancelled, so that nothing starts any more.
    let sum = XPath::compile("for $i in 1 to 10 return $i").unwrap();
    assert_eq!(sum.context().cancellation(token).evaluate().unwrap_err().code().local_name(), "PGNX0008");
    assert!(sum.context().cancellation(CancellationToken::new()).evaluate().is_ok());
}

#[test]
fn results_are_unchanged() {
    // These were rewritten for the limit.
    gives("translate('abcabc', 'aba', 'xyz')", "xycxyc");
    gives("translate('abc', 'ab', 'x')", "xc");
    gives("array:remove([1, 2, 3, 4], (2, 4, 2))?*", "1 3");
    assert!(run("array:remove([1], 2)", 1000).unwrap_err().is("FOAY0001"));
    gives("map:keys(map:remove(map { 1: 'a', 2: 'b' }, (2, 7, 2)))", "1");
    gives("index-of(('a', 'B', 'b'), 'b', 'http://www.w3.org/2013/collation/UCA?strength=primary')", "2 3");
    gives("distinct-values((1, 1.0, 'a', 'a', 2))", "1 a 2");
    gives("count(distinct-values((xs:double('NaN'), xs:float('NaN'))))", "1");
    gives("serialize((1, 'a'), map { 'method': 'adaptive' })", "1\n\"a\"");
    gives("data([1, [2, (3, 4)], []])", "1 2 3 4");
}

#[test]
fn namespaces_in_scope() {
    let d = Document::parse("<r xmlns='u' xmlns:p='v'><a xmlns='' xmlns:p='w'/><b xmlns:q='x'><c/></b></r>").unwrap();
    let eval = |s: &str| text(&XPath::compile(s).unwrap().evaluate(&d).unwrap());
    assert_eq!(eval("namespace-uri-for-prefix('p', /*/*[1])"), "w");
    assert_eq!(eval("count(namespace-uri-for-prefix('', /*/*[1]))"), "0");
    assert_eq!(eval("namespace-uri-for-prefix('', /*/*[2]/*)"), "u");
    assert_eq!(eval("namespace-uri-for-prefix('xml', /*)"), "http://www.w3.org/XML/1998/namespace");
    assert_eq!(eval("count(namespace-uri-for-prefix('zz', /*))"), "0");
    assert_eq!(eval("sort(in-scope-prefixes(/*/*[1]))"), "p xml");
    assert_eq!(eval("sort(in-scope-prefixes(/*/*[2]/*))"), " p q xml");
}

fn schema(body: &str) -> Schema {
    Schema::parse(&format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{body}</xs:schema>")).unwrap()
}

#[test]
fn validation_stops() {
    let options = ValidationOptions { max_steps: 100_000, ..ValidationOptions::default() };
    let elements = |n: usize| format!("<r>{}</r>", "<e a='1'>1</e>".repeat(n));
    let list = "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='e' minOccurs='0' maxOccurs='unbounded'><xs:complexType><xs:simpleContent><xs:extension base='xs:int'><xs:attribute name='a' type='xs:int'/></xs:extension></xs:simpleContent></xs:complexType></xs:element></xs:sequence>";
    let cases = [
        // The size of the document.
        (format!("{list}</xs:complexType></xs:element>"), elements(50_000)),
        // Assertions.
        (
            format!(
                "{list}<xs:assert test='every $x in e, $y in e satisfies $x + $y ge 2'/></xs:complexType></xs:element>"
            ),
            elements(2_000),
        ),
        (
            "<xs:element name='r'><xs:simpleType><xs:restriction base='xs:string'><xs:assertion test='count((1 to 1000000000)[. = 0]) = 0'/></xs:restriction></xs:simpleType></xs:element>".to_owned(),
            "<r/>".to_owned(),
        ),
        // Patterns.
        (
            "<xs:element name='r'><xs:simpleType><xs:restriction base='xs:string'><xs:pattern value='(a*b?)*c'/></xs:restriction></xs:simpleType></xs:element>".to_owned(),
            format!("<r>{}</r>", "a".repeat(200_000)),
        ),
        // Identity constraints.
        (
            "<xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='r' minOccurs='0'/></xs:sequence><xs:attribute name='a'/></xs:complexType>
             <xs:unique name='k'><xs:selector xpath='.//r'/><xs:field xpath='@a'/></xs:unique></xs:element>"
                .to_owned(),
            format!("{}{}", (0..900).map(|i| format!("<r a='{i}'>")).collect::<String>(), "</r>".repeat(900)),
        ),
        // Conditional types.
        (
            "<xs:element name='r'><xs:alternative test='count((1 to 1000000000)[. = 0]) = 1' type='xs:int'/></xs:element>"
                .to_owned(),
            "<r/>".to_owned(),
        ),
    ];
    for (body, document) in cases {
        let s = schema(&body);
        let d = Document::parse(&document).unwrap();
        let start = Instant::now();
        let e = s.assess(&d, &options).expect_err(&body);
        assert!(e.is("XPDY0130") && e.category() == ErrorCategory::Limit, "{body}: {e}");
        assert!(start.elapsed() < SOON, "{body} took {:?}", start.elapsed());
        let token = CancellationToken::new();
        token.cancel();
        let cancelled = ValidationOptions { cancellation: Some(token), ..ValidationOptions::default() };
        assert_eq!(s.assess(&d, &cancelled).unwrap_err().code().local_name(), "PGNX0008", "{body}");
    }
    let s = schema(&format!("{list}</xs:complexType></xs:element>"));
    assert!(s.assess(&Document::parse(&elements(100)).unwrap(), &options).unwrap().is_valid());
    assert!(!s.assess(&Document::parse("<r><e>x</e></r>").unwrap(), &options).unwrap().is_valid());
}

#[test]
fn many_namespaces_in_validated_documents() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='e' type='xs:QName' maxOccurs='unbounded'/></xs:sequence></xs:complexType></xs:element>",
    );
    let declarations: String = (0..2000).map(|i| format!(" xmlns:n{i}='u{i}'")).collect();
    let d = Document::parse(&format!("<r{declarations}>{}</r>", "<e>n7:x</e>".repeat(20_000))).unwrap();
    let start = Instant::now();
    assert!(s.assess(&d, &ValidationOptions::default()).unwrap().is_valid());
    assert!(start.elapsed() < SOON, "took {:?}", start.elapsed());
}

#[test]
fn schemas_with_expensive_values_are_refused() {
    let start = Instant::now();
    let e = Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r' default='a'><xs:simpleType><xs:restriction base='xs:string'><xs:assertion test='count((1 to 1000000000)[. = 0]) = 0'/></xs:restriction></xs:simpleType></xs:element></xs:schema>",
    )
    .unwrap_err();
    assert!(e.category() == ErrorCategory::Limit, "{e}");
    assert!(start.elapsed() < Duration::from_secs(60), "took {:?}", start.elapsed());
}

#[test]
fn steps_do_not_depend_on_earlier_evaluations() {
    // Compiled regular expressions are kept for later evaluations.
    let expression = XPath::compile("matches('abc', 'steps-(a|b|c){2,9}[x-z]+')").unwrap();
    let spent = || {
        let budget = WorkBudget::unlimited();
        expression.context().evaluate_within(&budget).unwrap();
        budget.spent()
    };
    assert_eq!(spent(), spent());
}
