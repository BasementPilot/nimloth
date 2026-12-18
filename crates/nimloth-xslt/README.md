# nimloth-xslt

An XSLT 3.0 processor in pure Rust, without dependencies: templates, packages, grouping, accumulators, maps, and
transformations of documents that are larger than the memory.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

With the crate `nimloth`:

```rust,ignore
let sheet = nimloth::Document::from_file("books.xsl")?;
let sheet = nimloth::xslt::Stylesheet::builder().compile(&sheet.root())?;
let books = nimloth::Document::from_file("books.xml")?;
let results = nimloth::xslt::Transformation::new(&sheet).source(books.root()).run().into_result()?;
println!("{}", results.principal().serialize()?);
```

## License

MIT or Apache-2.0, at your option.
