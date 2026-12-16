//! One example for each error code that no other test of this crate needs.
//! `tests/integration/tests/error_codes_listed.rs` checks that none is missing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{assert_error, assert_eval};

#[test]
fn numbers_out_of_range() {
    let digits = "string-join((1 to 400000) ! '1')";
    assert_error(&format!("xs:decimal({digits})"), "FOCA0006");
    assert_error(&format!("xs:integer({digits})"), "FOCA0003");
    assert_error("fold-left(1 to 21, 2, function($a, $b) { $a * $a })", "FOAR0002");
}

#[test]
fn escapes_in_json() {
    assert_error("json-to-xml('\"a\"', map { 'escape': 'x' })", "XPTY0004");
    let escaped =
        "parse-xml('<j:string xmlns:j=\"http://www.w3.org/2005/xpath-functions\" escaped=\"true\">TEXT</j:string>')";
    assert_eval(&format!("xml-to-json({})", escaped.replace("TEXT", "\\n")), "\"\\n\"");
    for wrong in ["\\x", "\\u12", "\\"] {
        assert_error(&format!("xml-to-json({})", escaped.replace("TEXT", wrong)), "FOJS0007");
    }
}

#[test]
fn parameters_of_serialization() {
    let with = |parameters: &str| {
        format!(
            "serialize(1, parse-xml('<o:serialization-parameters xmlns:o=\"http://www.w3.org/2010/xslt-xquery-serialization\">{parameters}</o:serialization-parameters>')/*)"
        )
    };
    let map = |maps: &str| with(&format!("<o:use-character-maps>{maps}</o:use-character-maps>"));
    let entry = "<o:character-map character=\"1\" map-string=\"one\"/>";
    assert_eval(&map(entry), "one");
    assert_error(&map(&format!("{entry}{entry}")), "SEPM0018");
    assert_error(&with("<o:indent value=\"no\"/><o:indent value=\"no\"/>"), "SEPM0019");
    assert_error(&with("<o:indent/>"), "SEPM0017");
    assert_error(&with("<o:none value=\"1\"/>"), "SEPM0017");
}

#[test]
fn nodes_and_names() {
    assert_error("id('a', parse-xml('<a/>')/a/copy-of(.))", "XPST0017");
    assert_error("xs:string(1) ! (fn:node-name#1)(.)", "XPTY0004");
    // An untyped value where a function needs a QName.
    assert_error("local-name-from-QName(parse-xml('<a>b</a>')/a)", "XPTY0117");
}
