# nimloth-xsd

XML Schema 1.1 in pure Rust, without dependencies: schema documents, their components, and the validation of documents,
also while they are read.

This crate is a part of [Nimloth](https://github.com/BasementPilot/nimloth). Most programs should use the crate
[`nimloth`](https://crates.io/crates/nimloth), which has all of it behind one stable interface. The interface of this crate
can change with every minor version.

With the crate `nimloth`:

```rust,ignore
let schema = nimloth::Schema::from_file("order.xsd")?;
let order = schema.validate(&nimloth::Document::from_file("order.xml")?)?;
```

## License

MIT or Apache-2.0, at your option. The files `src/schemas.xsd`, `src/functions.xsd` and `src/xml.xsd`
include material copied from or derived from documents of the W3C, changed to the form that this crate needs, under the
[W3C Software and Document License](LICENSES/W3C.txt):

- XML Schema Definition Language (XSD) 1.1 Part 1: Structures, <https://www.w3.org/TR/2012/REC-xmlschema11-1-20120405/>,
  and Part 2: Datatypes, <https://www.w3.org/TR/2012/REC-xmlschema11-2-20120405/>.
  Copyright (c) 2012 World Wide Web Consortium.
- XPath and XQuery Functions and Operators 3.1, <https://www.w3.org/TR/2017/REC-xpath-functions-31-20170321/>.
  Copyright (c) 2017 World Wide Web Consortium.
- The schema document for the XML namespace, <https://www.w3.org/2001/xml.xsd>.
  Copyright (c) 2009 World Wide Web Consortium.
