# nimloth

A zero-dependency XML processing engine written in pure Rust, targeting XPath 3.1, XSLT 3.0 and XQuery 3.1. It also has an
XML parser and validates documents against XML Schema 1.1, ISO Schematron and DTDs. There is no `unsafe` code.

```rust
use nimloth::{Document, XPath};

fn main() -> Result<(), nimloth::Error> {
    let document = Document::parse(r#"<books><book price="42">Rust</book><book price="7">XML</book></books>"#)?;
    let expression = XPath::compile("//book[@price > 20]")?;
    let titles: Vec<String> = expression.evaluate(&document)?.iter().map(|item| item.string_value()).collect::<Result<_, _>>()?;
    assert_eq!(titles, ["Rust"]);
    Ok(())
}
```

| For | Use |
|---|---|
| Reading XML | `Document`, `ParseOptions` |
| XPath 3.1 | `XPath`, `Expression` |
| XSLT 3.0 | `xslt::Stylesheet`, `xslt::Transformation` |
| XQuery 3.1 | `xquery::Query`, `xquery::Execution` |
| XML Schema 1.1 | `Schema` |
| ISO Schematron | `schematron::Schema`, `schematron::Report` |
| Both kinds of validation in one call | `Validator` |

XML and XPath are always there. The rest are the features `xsd`, `xslt`, `xquery` and `schematron`, all on by default.

Documents, expressions and stylesheets may come from others: nothing is read from files or the network unless you allow
it, and limits apply to everything. See the [user guide](https://github.com/BasementPilot/nimloth/blob/main/docs/guide.md)
and the [report on conformance](https://github.com/BasementPilot/nimloth/blob/main/CONFORMANCE.md), which says what was
tested and what is missing.

## License

MIT or Apache-2.0, at your option.
