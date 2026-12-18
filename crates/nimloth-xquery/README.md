# nimloth-xquery

An XQuery 3.1 processor in pure Rust, without dependencies, with modules, schema import and serialization.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

With the crate `nimloth`:

```rust,ignore
let query = nimloth::xquery::Query::parse("for $b in //book order by $b/title return <li>{data($b/title)}</li>")?;
let books = nimloth::Document::from_file("books.xml")?;
println!("{}", nimloth::xquery::Execution::new(&query).source(books.root()).run()?.serialize()?);
```

## License

MIT or Apache-2.0, at your option.
