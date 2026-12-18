# User guide

How to use the crate `nimloth` in a program. The complete reference is the documentation of the crate
(`cargo doc -p nimloth --open`); programs to start from are in
[crates/nimloth/examples](../crates/nimloth/examples).

## Installation

Nimloth is not on crates.io yet. Until then, depend on the repository:

```toml
[dependencies]
nimloth = { git = "https://github.com/BasementPilot/nimloth" }
```

It needs Rust 1.85 or newer, and nothing else: there are no dependencies, no build scripts and no features to choose.

## Which type for which task

| Task | Types |
|---|---|
| Read XML | `Document`, `ParseOptions` |
| Select and compute | `XPath`, `Expression` |
| Transform | `xslt::Stylesheet`, `xslt::Transformation` |
| Query | `xquery::Query`, `xquery::Execution` |
| Validate | `Schema`, `ValidationOptions`, or `Document::validate_dtd` for DTDs |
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
- `code()` is the code of the specification, such as `err:FOAR0001`, or one of Nimloth in the namespace
  `urn:nimloth:errors`, such as `nmlt:NMLT0003` for a document that is not well-formed. `is()` compares codes of the W3C;
  for those of Nimloth, compare `code().local_name()`.
- `location()` is the place in the expression or document, if it is known.
- The display form has all of that. The wording of messages is not stable: do not compare it.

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

## Functions of your own

`XPathBuilder::function` makes a Rust closure callable from expressions; see the example
[functions.rs](../crates/nimloth/examples/functions.rs). Stylesheets and queries have functions in their own languages,
but cannot call Rust closures yet.

## Documents larger than the memory

A streamable stylesheet (`<xsl:mode streamable="yes"/>`) reads a document piece by piece, and
`Transformation::write_results` writes the result the same way: see the example
[streaming.rs](../crates/nimloth/examples/streaming.rs). `Outcome::streamed_documents` says whether it worked, and
`StylesheetBuilder::check_streamability` makes it an error if the stylesheet does not allow it.

XPath and XQuery on their own need the whole document in memory.

## Speed

- Build with `--release`; debug builds are many times slower.
- Compile once (see above).
- `nimloth xpath --explain` and `Expression::explain` show what an expression was compiled to.
- Joins such as `$orders[@customer = $c/@id]` use indexes by themselves. [ADR 0029](decisions/0029-indexes-for-comparisons.md) says for which forms.

## Stability

Versions follow [SemVer](https://semver.org) as Cargo uses it. Before 1.0, a new minor version (0.2, 0.3) can change
interfaces, and a patch version does not. The changelog says what changed.

- The promise is for `nimloth`, the program `nimloth`, and the JavaScript API.
- The crates `nimloth-xdm`, `nimloth-xml`, `nimloth-functions`, `nimloth-xpath`, `nimloth-xsd`, `nimloth-xslt` and
  `nimloth-xquery` are parts of it. Types that `nimloth` exports from them are in the promise; the rest is not.
- Options and error codes can grow: `ParseOptions`, `OutputParams`, `EvaluationLimits` and `ValidationOptions` are made
  with `default()` and their methods, and a `match` on `ErrorCategory` or `NimlothCode` needs a `_` arm.
- Codes of the W3C are stable, the text of messages is not.
- A correction that makes Nimloth follow a specification is not a breaking change.
- The minimum Rust version rises only with a new minor version.
