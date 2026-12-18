# nimloth-functions

The XPath and XQuery Functions and Operators 3.1 in pure Rust, without dependencies, with the regular expressions,
collations, calendars and number formats that they need.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

```rust
use nimloth_functions::{FunctionLibrary, SchemaPattern};

fn main() -> Result<(), nimloth_xdm::Error> {
    let library = FunctionLibrary::standard();
    let name = nimloth_xdm::QName::with_prefix(Some("fn"), Some(nimloth_xdm::namespaces::FN), "upper-case");
    assert!(library.lookup(&name, 1).is_some());

    let pattern = SchemaPattern::new("[A-Z]{2}[0-9]+")?;
    assert!(pattern.matches("DE42")?);
    Ok(())
}
```

## License

MIT or Apache-2.0, at your option. The tables for Unicode, collations and languages are generated
from data of Unicode, Inc. ([Unicode License V3](LICENSES/Unicode-3.0.txt)), those for time zones from the IANA time zone
database, which is in the public domain.
