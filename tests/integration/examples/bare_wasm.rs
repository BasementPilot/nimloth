//! What has to work on `wasm32-unknown-unknown`, where the standard library has no clock, threads,
//! files or output: `node tools/wasm/bare.mjs` runs this program there. Its exit code is the number of the first
//! check that fails.

#![allow(clippy::unwrap_used)]

use std::process::ExitCode;

use nimloth::{AtomicValue, Document, FunctionCall, Schema, Sequence, XPath, schematron, xquery, xslt};

fn text(value: &Sequence) -> String {
    value.iter().map(|item| item.string_value().unwrap_or_default()).collect::<Vec<_>>().join(" ")
}

fn evaluate(source: &str) -> nimloth::Result<String> {
    XPath::compile(source)?.evaluate_without_context().map(|value| text(&value))
}

/// The time is only missing where it is needed.
fn clock() -> bool {
    let is_bare = cfg!(all(target_family = "wasm", target_os = "unknown"));
    let time = evaluate("current-dateTime() instance of xs:dateTimeStamp");
    evaluate("1 + 1").is_ok_and(|value| value == "2")
        && evaluate("string-length(string(random-number-generator()?number)) > 0").is_ok_and(|value| value == "true")
        && if is_bare { time.is_err_and(|error| error.is("XPDY0002")) } else { time.is_ok_and(|value| value == "true") }
}

fn paths() -> bool {
    let document = Document::parse("<a><b n='1'/><b n='2'/></a>").unwrap();
    let sum = XPath::compile("sum(//b/@n) || upper-case('é')").unwrap();
    text(&sum.evaluate(&document).unwrap()) == "3É"
}

fn host() -> bool {
    let builder = XPath::builder().namespace("my", "urn:my").unwrap();
    let expression = builder.declare_function("my:f", &["xs:integer"], "xs:integer").unwrap().compile("my:f(2)");
    let host = |call: &FunctionCall<'_>| Ok(AtomicValue::from(40 + call.arguments().len() as i64).into());
    text(&expression.unwrap().context().functions(&host).evaluate().unwrap()) == "41"
}

/// Deep recursion is an error and not the end of the program.
fn recursion() -> bool {
    let deep = "let $f := function($f, $n) { 1 + $f($f, $n + 1) } return $f($f, 1)";
    evaluate(deep).is_err_and(|error| error.is("XPDY0130"))
        && evaluate(&format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000))).is_err()
        && Document::parse(&"<a>".repeat(100_000)).is_err()
}

fn schema() -> bool {
    let schema = Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='a' type='xs:date'/></xs:schema>",
    );
    let schema = schema.unwrap();
    schema.validate(&Document::parse("<a>2000-01-01</a>").unwrap()).is_ok()
        && schema.validate(&Document::parse("<a>x</a>").unwrap()).is_err()
}

fn stylesheet() -> bool {
    let sheet = xslt::Stylesheet::parse(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
           <xsl:template match='/'><xsl:for-each select='//b'><xsl:sort select='@n' order='descending'/>
             <n><xsl:value-of select='@n'/></n></xsl:for-each></xsl:template>
         </xsl:stylesheet>",
    );
    let document = Document::parse("<a><b n='1'/><b n='2'/></a>").unwrap();
    let outcome = xslt::Transformation::new(&sheet.unwrap()).source(document.root()).run();
    outcome.into_result().is_ok_and(|results| text(results.principal().value()) == "21")
}

fn query() -> bool {
    let query = xquery::Query::parse("declare function local:f($n) { <a>{$n + 1}</a> }; string(local:f(1))").unwrap();
    xquery::Execution::new(&query).run().is_ok_and(|outcome| text(outcome.value()) == "2")
}

fn rules() -> bool {
    let schema = schematron::Schema::parse(
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron'><pattern><rule context='b'><assert test='@n > 1'>few</assert>
         </rule></pattern></schema>",
    );
    let document = Document::parse("<a><b n='1'/><b n='2'/></a>").unwrap();
    schema.unwrap().validate(&document.root()).is_ok_and(|report| report.findings().len() == 1)
}

fn main() -> ExitCode {
    let checks = [clock, paths, host, recursion, schema, stylesheet, query, rules];
    match checks.iter().position(|check| !check()) {
        Some(failed) => ExitCode::from(failed as u8 + 1),
        None => ExitCode::SUCCESS,
    }
}
