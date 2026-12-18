# nimloth-xml

A parser for XML 1.0 and 1.1 with namespaces, DTDs and XInclude, and a serializer, in pure Rust and without dependencies.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

```rust
use nimloth_xml::{ParseOptions, parse_str, serialize_node};

fn main() -> Result<(), nimloth_xdm::Error> {
    let options = ParseOptions::default().max_depth(100);
    let document = parse_str("<a><b>1 &lt; 2</b></a>", &options)?;
    assert_eq!(document.root().string_value(), "1 < 2");
    assert_eq!(serialize_node(&document.root()), "<a><b>1 &lt; 2</b></a>");

    // External entities are never loaded unless you provide a resolver.
    let outside = "<!DOCTYPE a [<!ENTITY e SYSTEM 'file:///etc/passwd'>]><a>&e;</a>";
    assert!(parse_str(outside, &options).is_err());
    Ok(())
}
```

## License

MIT or Apache-2.0, at your option. The tables for encodings are generated from data of
Unicode, Inc. ([Unicode License V3](LICENSES/Unicode-3.0.txt)) and the WHATWG
([BSD 3-Clause](LICENSES/WHATWG.txt)).
