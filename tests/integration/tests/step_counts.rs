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
