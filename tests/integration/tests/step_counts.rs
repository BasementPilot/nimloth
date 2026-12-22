//! How many steps expressions take. The numbers are a promise of `docs/guide.md`: within a minor version
//! they do not change. **Do not adapt them for a patch release**, unless the correction of a
//! security problem needs it; then the changelog has to say so.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use nimloth::{Document, WorkBudget, XPath};

/// Expression, steps for compiling it, steps for evaluating it.
const STEPS: &[(&str, u64, u64)] = &[
    ("1", 5, 1),
    ("1 + 1", 13, 1),
    (".", 5, 1),
    ("/", 5, 1),
    ("//item", 14, 17),
    ("/order/item/@price", 25, 27),
    ("//item[@price > 20]", 28, 44),
    ("//item[2]/name", 27, 50),
    ("//item[last()]/preceding-sibling::item[1]", 37, 58),
    ("count(//item)", 20, 16),
    ("sum(//item/(@price * @count))", 39, 59),
    ("string-join(//name, ', ')", 25, 32),
    ("for $i in 1 to 100 return $i * $i", 33, 403),
    ("for $i in //item return concat($i/name, ': ', $i/@price)", 59, 87),
    ("some $i in //item satisfies $i/@price > 100", 42, 49),
    ("every $i in //item satisfies $i/@price > 1", 42, 49),
    ("//item[@id = ('a', 'c')]", 41, 49),
    ("//item[name = //wanted]", 36, 73),
    ("if (//item) then 'yes' else 'no'", 30, 7),
    ("let $a := //item return count($a) + count($a)", 47, 23),
    ("matches(/order/note, '^(\\w+\\s?)+$')", 28, 58),
    ("replace(/order/note, '[aeiou]', '-')", 33, 63),
    ("tokenize(/order/note, ' ')", 28, 49),
    ("translate(/order/note, 'abc', 'xyz')", 33, 24),
    ("normalize-space(/order)", 16, 13),
    ("sort(//item, (), function($i) { xs:decimal($i/@price) })", 57, 70),
    ("distinct-values(//@price)", 21, 59),
    ("fold-left(1 to 20, 0, function($a, $b) { $a + $b })", 50, 130),
    ("map:merge(//item ! map { string(@id): name })", 45, 68),
    ("[1, 2, 3]?* ! (. + 1)", 42, 24),
    ("parse-json('{\"a\": [1, 2]}')?a", 22, 3),
    ("//item/@price castable as xs:integer", 27, 40),
    ("xs:date('2000-01-01') + xs:dayTimeDuration('P1D') * count(//item)", 48, 20),
    ("deep-equal(//item[1], //item[2])", 46, 104),
    ("//item union //wanted", 30, 39),
    ("format-number(sum(//@price), '#,##0.00')", 32, 69),
    // These have ways of their own that are faster and take the same steps.
    ("let $a := (1 to 100) return $a[last()]", 39, 406),
    ("//item[last()]", 22, 55),
    ("(//item)[last()]", 28, 27),
    ("(//item, 1 to 70)[last()]", 42, 384),
    ("let $a := (1 to 200) return $a[last()] + $a[1] + $a[200] + head($a)", 87, 815),
    ("function($a as xs:numeric*) {1}(1 to 100)", 34, 307),
    ("function($a as xs:numeric*) {1}((//item/@price/xs:decimal(.), 1e0, xs:float(3)))", 79, 65),
    ("function($a as element()*) {1}(//item)", 38, 24),
    ("function($a as xs:double*) {1}((1,2,3))", 46, 11),
    ("count(fold-left(1 to 300, (), function($a, $x) { if ($a[last()] = $x) then $a else ($a, $x) }))", 98, 184205),
    ("count(fold-left(1 to 300, (), function($a as xs:numeric*, $x) as xs:numeric* { $a, $x }))", 64, 227559),
    ("let $s := (1 to 100, 'a') return tail($s)[last()]", 52, 510),
    ("subsequence((1 to 100, 2), 5, 10)", 38, 225),
    ("(1 to 100)[last()]", 26, 303),
    ("(1 to 5000000)[4999999]", 24, 3),
    ("for $x in (1 to 100)[position() > 50] return $x", 46, 205),
    ("sum(remove((1 to 100), 1))", 32, 606),
    ("insert-before((1 to 100), 5, 3)", 31, 311),
    ("distinct-values((1 to 50, 1.5, 2e0, 'a'))", 38, 270),
    ("array:remove([1,2,3,4], 1 to 2)", 43, 24),
    ("(//item)[2]", 26, 9),
    ("(//item)[position() < 3]", 35, 23),
    ("sort((3,1,2))", 46, 1),
    ("max((1 to 50))", 21, 205),
    ("//item[name]", 20, 20),
    ("//item[following-sibling::item]", 22, 20),
    ("//item[preceding::item]/@id", 30, 36),
    ("//item[../wanted]", 27, 35),
    ("//item[ancestor::order/note]", 29, 23),
    ("(//item)[following-sibling::wanted]", 28, 27),
];

const ORDER: &str = "<order><note>please handle with care</note><item id='a' price='10' count='2'><name>pen</name></item>\
    <item id='b' price='25.5' count='1'><name>ink</name></item><item id='c' price='99' count='3'><name>lamp</name></item>\
    <wanted>ink</wanted></order>";

#[test]
fn steps_are_those_of_this_minor_version() {
    let document = Document::parse(ORDER).unwrap();
    let mut actual = Vec::new();
    for (source, ..) in STEPS {
        let (compiling, evaluating) = (WorkBudget::unlimited(), WorkBudget::unlimited());
        let expression = XPath::builder().compile_within(source, &compiling).expect(source);
        expression.context().document(&document).evaluate_within(&evaluating).expect(source);
        // The limit is exact.
        let enough = WorkBudget::new(evaluating.spent());
        assert!(expression.context().document(&document).evaluate_within(&enough).is_ok(), "{source}");
        actual.push((*source, compiling.spent(), evaluating.spent()));
    }
    if actual != STEPS {
        let table: String = actual.iter().map(|(e, c, r)| format!("    ({e:?}, {c}, {r}),\n")).collect();
        assert_eq!(actual, STEPS, "the steps have changed; all of them:\n{table}");
    }
}
