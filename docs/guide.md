# User guide

How to use the crate `nimloth` in a program. The complete reference is the documentation of the crate
(`cargo doc -p nimloth --open`); programs to start from are in
[crates/nimloth/examples](../crates/nimloth/examples).

## Installation

```toml
[dependencies]
nimloth = "0.4"
```

It needs Rust 1.85 or newer, and nothing else: there are no dependencies and no build scripts. XML Schema, XSLT, XQuery and
Schematron are [features](#only-a-part-of-nimloth) that can be left out.

## Which type for which task

| Task | Types |
|---|---|
| Read XML | `Document`, `ParseOptions` |
| Select and compute | `XPath`, `Expression` |
| Transform | `xslt::Stylesheet`, `xslt::Transformation` |
| Query | `xquery::Query`, `xquery::Execution` |
| Validate | `Schema`, `ValidationOptions`, or `Document::validate_dtd` for DTDs |
| Check rules | `schematron::Schema`, `schematron::Validation` |
| Validate and check rules in one call | `Validator` |
| Write XML, HTML, JSON or text | `serialize_sequence` with `OutputParams`, `Document::to_xml` |

The other crates of the workspace are the parts that `nimloth` consists of. Use them only if you need something
that `nimloth` does not have; their interfaces change more often (see [Stability](#stability)).

## Compile once, use often

Expressions, stylesheets, queries and schemas are compiled into values that never change. They can be used any
number of times and in several threads at once:

```rust
use nimloth::{Document, XPath};

fn main() -> Result<(), nimloth::Error> {
    let price = XPath::compile("sum(//item/@price)")?;
    for text in ["<o><item price='1'/></o>", "<o><item price='2'/><item price='3'/></o>"] {
        let total = price.evaluate(&Document::parse(text)?)?;
        println!("{}", total.first().map(|item| item.string_value()).transpose()?.unwrap_or_default());
    }
    Ok(())
}
```

## Values

The result of an expression is a `Sequence` of `Item`s: nodes, atomic values, maps, arrays and functions.

- `item.string_value()` is the text of nodes and atomic values.
- `sequence.atomize()` gives the atomic values.
- `sequence.effective_boolean_value()` is what `if` would make of it.

Pass values in with variables, never by putting them into the text of an expression. That is faster, as the expression
is compiled once, and input cannot become a part of the program:

```rust
use nimloth::{Document, XPath};

fn main() -> Result<(), nimloth::Error> {
    let users = Document::parse("<users><user name='a'/><user name='b'/></users>")?;
    let by_name = XPath::builder().variable("name")?.compile("//user[@name = $name]")?;
    let found = by_name.context().document(&users).variable("name", "' or '1' = '1")?.evaluate()?;
    assert!(found.is_empty());
    Ok(())
}
```

## Errors

Every operation that can fail returns `nimloth::Error`:

```rust
use nimloth::{ErrorCategory, XPath};

let error = XPath::compile("1 +").unwrap_err();
assert_eq!(error.category(), ErrorCategory::Static);
assert!(error.is("XPST0003"));              // a code of the W3C
assert_eq!(error.location().map(|l| l.line), Some(1));
```

- `category()` is what most programs need to decide what to do: `Input` for a bad document, `Static` and `Type` for a
  bad expression, `Dynamic` while it runs, `Limit` if it was too much work, `Unsupported` for what Nimloth does not have.
- `limit_kind()` tells for a `Limit` which one it was: `Steps` if the budget is used up, so that more steps can help, `Depth` if
  something is nested too deeply or calls do not end, `Cancelled`, or `Other` such as the length of a value. The code is
  `err:XPDY0130` for most of them.
- `code()` is the code of the specification, such as `err:FOAR0001`, or one of Nimloth in the namespace
  `urn:nimloth:errors`, such as `nmlt:NMLT0003` for a document that is not well-formed. `is()` compares codes of the W3C;
  for those of Nimloth, compare `code().local_name()`.
- `location()` is the place in the expression or document, if it is known, and `origin()` the file. For stylesheets,
  `origin()` also has the line of the element. `Stylesheet::from_file`, `Stylesheet::parse` and those of `schematron::Schema` know the lines; for a document that
  you parse yourself, ask for them with `ParseOptions::line_numbers(true)`.
- The display form has all of that. The wording of messages is not stable: do not compare it.

### Where a budget ended

With a `WorkBudget` of your own, you can ask which part of the expression needed more steps than there were, and how many were used:

```rust
use nimloth::{LimitKind, WorkBudget, XPath};

let source = "1 + sum((1 to 1000) ! (. * 2))";
let expression = XPath::compile(source).unwrap();
let budget = WorkBudget::new(500);
let error = expression.context().evaluate_within(&budget).unwrap_err();
assert_eq!(error.limit_kind(), Some(LimitKind::Steps));
assert_eq!(budget.spent(), 500);
let place = error.span().unwrap();
let part = &source[place.start..place.end];
assert!("(1 to 1000) ! (. * 2)".contains(part));
```

- `span()` is the innermost part whose evaluation needed the step, in bytes of the expression as it was written. That also holds if parts of it
  were calculated in advance or an index is used. `location()` is the line and column where it starts. In long rows of operators it can be
  the row up to the operator.
- `spent()` is the limit then: the step that was missing is not counted. After a success it is what the evaluation took, and exactly so many
  are enough the next time.
- The part is where the budget ended, which need not be the one that takes the most work.

## Files, the network and the environment

Nothing is read unless you allow it. `fn:doc`, `fn:unparsed-text`, `xsl:include`, external entities and environment
variables fail or are empty by default, and Nimloth never uses the network by itself.

```rust,no_run
use std::sync::Arc;

use nimloth::{Document, Resources, XPath};

fn main() -> Result<(), nimloth::Error> {
    let mut resources = Resources::new();
    resources.add_document("urn:prices", Document::from_file("prices.xml")?.as_xdm().clone());
    resources.allow_file_access(true);          // everything the process can read: only for expressions you trust
    let sum = XPath::compile("sum(doc('urn:prices')//price)")?.context().resources(Arc::new(resources)).evaluate()?;
    Ok(())
}
```

## Input you do not trust

By default there are limits for depth and size, but not for time. For documents and expressions of others, set a limit
for the steps or cancel the work with a `CancellationToken`, as the example
[untrusted.rs](../crates/nimloth/examples/untrusted.rs) does. A limit that is exceeded is an error of the
category `Limit`; it never gives a wrong or partial result. [security.md](security.md) lists all limits and what is left to
the host.

## Rules in Schematron

An XML Schema says which elements there can be. Rules such as "the total is the sum of the lines" are easier in
Schematron, which also has messages for people:

```rust
use nimloth::Document;
use nimloth::schematron::Schema;

fn main() -> Result<(), nimloth::Error> {
    let schema = Schema::parse(
        r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">
             <pattern>
               <rule context="line">
                 <assert test="@amount > 0" id="L1" role="error">A line needs an amount.</assert>
                 <report test="@amount > 1000" id="L2" role="warning">Is <value-of select="@amount"/> right?</report>
               </rule>
             </pattern>
           </schema>"#,
    )?;
    let order = Document::parse(r#"<order><line amount="5000"/></order>"#)?;
    let report = schema.validate(&order.root())?;
    assert!(report.findings().iter().all(|finding| finding.is_marked("warning")));
    assert_eq!(report.findings()[0].message(), "Is 5000 right?");
    Ok(())
}
```

- `Report::is_valid` is false as soon as anything was found. Many schemas mark warnings in `role`, `flag` or `severity`: then
  decide with `Finding::is_marked`.
- `Report::fired_rules` is 0 if no rule matched anything, which often means that the schema is for other documents.
- `Schema::from_file` reads what the schema includes. `Schema::builder` chooses a phase, and `Validation` sets limits and
  where documents come from that the rules refer to.
- `Report::to_svrl` gives the report in SVRL for other programs.
- With the phase `#ANY`, each document chooses its phase: the first one whose condition `when` holds. `Report::phase` tells which.

### Structure and rules together

`Validator` applies an XML Schema and any number of schemas in Schematron, and gives one list of problems:

```rust
use nimloth::{Document, Schema, Validator, schematron};

fn main() -> Result<(), nimloth::Error> {
    let structure = Schema::parse(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="total" type="xs:decimal"/></xs:schema>"#,
    )?;
    let rules = schematron::Schema::parse(
        r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2"><pattern><rule context="total">
             <assert test=". >= 0" id="T1">The total is negative.</assert></rule></pattern></schema>"#,
    )?;
    let validator = Validator::new().schema(structure).rules(rules);
    let problems = |xml| Ok::<_, nimloth::Error>(validator.run(&Document::parse(xml)?)?.problems().to_vec());
    assert_eq!(problems("<total>-5</total>")?[0].to_string(), "T1: The total is negative. (at /Q{}total[1])");
    assert_eq!(problems("<total>five</total>")?[0].code(), Some("cvc-datatype-valid"));
    assert!(problems("<total>5</total>")?.is_empty());
    Ok(())
}
```

Rules are only applied to documents that conform to the schema, since others often make them fail. `rules_always` changes that, and
`hint` names what does not make a document invalid, such as `warning`.

Documents that are too large for the memory can be checked against an XML Schema while they are read: `Schema::assess_reader` gives the
violations with their lines.

## What takes the time

`Transformation::profile(true)` and `schematron::Validation::profile(true)` measure templates, patterns, functions, variables and
expressions. `Outcome::profile` and `Report::profile` then list them with their place in the stylesheet or schema, what took most by
itself first. The program prints the same with `--profile`:

```sh
nimloth xslt --profile books.xsl books.xml > books.html
```

The time depends on the machine and on measuring itself. The steps are the same in every run, so they suit tests.

## Functions of your own

`XPathBuilder::function` makes a Rust closure callable from expressions; see the example
[functions.rs](../crates/nimloth/examples/functions.rs). The closure is a part of the compiled expression.

If the answers depend on what is evaluated, such as the current record, only declare the function, and answer its calls in
each evaluation. The host can borrow data, and its errors come out as they went in:

```rust
use nimloth::{AtomicValue, Error, FunctionCall, XPath};

#[derive(Debug)]
struct NoSuchField(String);
impl std::fmt::Display for NoSuchField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no field {}", self.0)
    }
}
impl std::error::Error for NoSuchField {}

fn main() -> Result<(), Error> {
    let rule = XPath::builder()
        .namespace("db", "urn:example:db")?
        .declare_function("db:field", &["xs:string"], "xs:integer")?
        .compile("db:field('net') + db:field('tax')")?;
    let total = |record: &[(&str, i64)]| {
        let host = |call: &FunctionCall<'_>| {
            let name = call.arguments()[0].first().map(|item| item.string_value()).transpose()?.unwrap_or_default();
            match record.iter().find(|(field, _)| *field == name) {
                Some((_, value)) => Ok(AtomicValue::from(*value).into()),
                None => Err(Error::new("FOER0000", "unknown field").with_source(NoSuchField(name.to_string()))),
            }
        };
        rule.context().functions(&host).evaluate()
    };
    assert_eq!(total(&[("net", 100), ("tax", 19)])?.first().map(|i| i.string_value()).transpose()?.as_deref(), Some("119"));
    let error = total(&[("net", 100)]).unwrap_err();
    assert_eq!(error.source_as::<NoSuchField>().map(|e| e.0.as_str()), Some("tax"));
    Ok(())
}
```

With many functions, `call.index()` is quicker than comparing names: 0 is the function that was declared first, 1 the next.

Within one evaluation, the same arguments must give the same result: calls can be left out, repeated and reordered.

Stylesheets, queries and Schematron have the same two methods, with a `QName` for the name. They run on a stack of their own, so
the host is shared instead of borrowed:

```rust
use std::sync::Arc;

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{AtomicValue, Document, Error, FunctionCall, QName, SharedFunctionHost};

fn main() -> Result<(), Error> {
    let xsl = Document::parse(
        "<price xsl:version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:my='urn:example:my'
                xsl:exclude-result-prefixes='my'><xsl:value-of select='my:rate(/order/@currency) * /order/@net'/></price>",
    )?;
    let sheet = Stylesheet::builder()
        .declare_function(QName::new(Some("urn:example:my"), "rate"), &["xs:string"], "xs:integer")?
        .compile(&xsl.root())?;
    let rates = Arc::new([("EUR", 1), ("XYZ", 3)]);
    let host: SharedFunctionHost = Arc::new(move |call: &FunctionCall<'_>| {
        let currency = call.arguments()[0].first().map(|item| item.string_value()).transpose()?.unwrap_or_default();
        match rates.iter().find(|(name, _)| *name == currency) {
            Some((_, rate)) => Ok(AtomicValue::from(*rate).into()),
            None => Err(Error::new("FOER0000", format!("no rate for {currency}"))),
        }
    });
    let order = Document::parse("<order currency='XYZ' net='14'/>")?;
    let results = Transformation::new(&sheet).source(order.root()).functions(host).run().into_result()?;
    assert!(results.principal().serialize()?.ends_with("<price>42</price>"));
    Ok(())
}
```

- A function that the stylesheet declares itself wins, unless it has `override-extension-function="no"`.
- A query may declare the function as `external`, but need not.
- With parameters of atomic types, streamable stylesheets stay streamable.

## What an expression does, before it runs

- `XPathBuilder::block_function("fn:doc")` takes a function away. Expressions that name it are the error `XPST0017`, and
  `fn:function-lookup` does not find it.
- `Expression::function_uses` lists the functions that an expression names, with the literals among their arguments.
- `Expression::static_type` is the type of the result as a `SequenceType`, as far as it is known.

`Expression::external_variables` has the external variables that an expression reads, so that the others need no value.

## The time

`fn:current-dateTime` reads the system clock once per evaluation, and only if the expression needs the time. With
`Evaluation::current_date_time` it has a fixed value, and with `Evaluation::without_clock` the error `XPDY0002`, so that no
result depends on the time unnoticed. Stylesheets and queries have the same methods.

## Only a part of Nimloth

XML Schema, XSLT, XQuery and Schematron are features of the crate. All are on by default. This leaves XML and XPath:

```toml
[dependencies]
nimloth = { version = "0.4", default-features = false }      # or with features = ["xsd"], "xslt", "xquery", "schematron"
```

## WebAssembly in Rust programs

Nimloth runs on `wasm32-unknown-unknown` and needs no imports. There is no clock: the time is absent unless you set it. Programs for
JavaScript can use the [npm package](../crates/nimloth-wasm/README.md) instead.

## Documents larger than the memory

A streamable stylesheet (`<xsl:mode streamable="yes"/>`) reads a document piece by piece, and
`Transformation::write_results` writes the result the same way: see the example
[streaming.rs](../crates/nimloth/examples/streaming.rs). `Outcome::streamed_documents` says whether it worked, and
`StylesheetBuilder::check_streamability` makes it an error if the stylesheet does not allow it.

XPath and XQuery on their own need the whole document in memory.

## Speed

- Build with `--release`; debug builds are many times slower.
- Compile once (see above).
- If you only serialize the results of a stylesheet, say so with `Transformation::text_results(true)`. They are then written as text
  while they are made, without a tree.
- `nimloth xpath --explain` and `Expression::explain` show what an expression was compiled to.
- Joins such as `$orders[@customer = $c/@id]` use indexes by themselves. [ADR 0029](decisions/0029-indexes-for-comparisons.md) says for which forms.

## Stability

Versions follow [SemVer](https://semver.org) as Cargo uses it. Before 1.0, a new minor version (0.4, 0.5) can change
interfaces, and a patch version does not. The changelog lists what breaks programs under *Breaking changes*, with what to do.

- The promise is for `nimloth`, the program `nimloth`, and the JavaScript API.
- The crates `nimloth-xdm`, `nimloth-xml`, `nimloth-functions`, `nimloth-xpath`, `nimloth-xsd`, `nimloth-xslt`,
  `nimloth-xquery` and `nimloth-schematron` are parts of it. Types that `nimloth` exports from them are in the promise; the rest is not.
- Options and error codes can grow: `ParseOptions`, `OutputParams`, `EvaluationLimits` and `ValidationOptions` are made
  with `default()` and their methods, and a `match` on `ErrorCategory`, `LimitKind` or `NimlothCode` needs a `_` arm.
- Codes of the W3C are stable, the text of messages is not.
- The number of steps that an XPath expression takes does not change within a minor version, so that a limit which was enough for 0.4.0 is
  enough for 0.4.5. The numbers do not depend on the machine or on earlier evaluations. They can change in a patch version only to close a
  security hole, which the changelog then says, and change with a new minor version. A [test](../tests/integration/tests/step_counts.rs)
  has the numbers for typical expressions. This is not promised for stylesheets, queries and schemas.
- Features of the crate are not removed without a new minor version. What is new in the default features is not a breaking change.
- A correction that makes Nimloth follow a specification is not a breaking change.
- The minimum Rust version rises only with a new minor version.
