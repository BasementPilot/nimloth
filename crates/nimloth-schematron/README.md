# nimloth-schematron

ISO Schematron in pure Rust, without dependencies: rules about documents that grammars cannot state, with reports in SVRL.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

With the crate `nimloth`:

```rust,ignore
let rules = nimloth::schematron::Schema::from_file("rules.sch")?;
let report = rules.validate(&nimloth::Document::from_file("invoice.xml")?.root())?;
for finding in report.findings() {
    println!("{finding}");
}
```

## License

MIT or Apache-2.0, at your option.
