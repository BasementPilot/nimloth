# nimloth-xpath

A compiler and evaluator for XPath 3.1, and for the expressions of XQuery 3.1, in pure Rust and without dependencies.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

```rust
use nimloth_xpath::{DynamicContext, StaticContext, compile};

fn main() -> Result<(), nimloth_xdm::Error> {
    let expression = compile("sum(for $n in 1 to 4 return $n * $n)", &StaticContext::new())?;
    let result = expression.evaluate(&DynamicContext::new())?;
    assert_eq!(result.first().map(|item| item.string_value()).transpose()?.as_deref(), Some("30"));
    Ok(())
}
```

## License

MIT or Apache-2.0, at your option.
