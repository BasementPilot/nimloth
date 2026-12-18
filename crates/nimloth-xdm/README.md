# nimloth-xdm

The XQuery and XPath Data Model 3.1 in pure Rust, without dependencies: atomic values with their operations, trees of
nodes, sequences, maps, arrays and errors.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

```rust
use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::{AtomicType, DocumentBuilder, QName};

fn main() -> Result<(), nimloth_xdm::Error> {
    let mut builder = DocumentBuilder::new();
    builder.start_element(QName::local("price"), &[])?;
    builder.attribute(QName::local("currency"), "EUR")?;
    builder.text("9.50");
    builder.end_element()?;
    let document = builder.finish()?;
    assert_eq!(document.root().string_value(), "9.50");

    let price = cast_from_str("9.50", AtomicType::Decimal)?;
    assert_eq!(price.string_value(), "9.5");
    Ok(())
}
```

## License

MIT or Apache-2.0, at your option.
