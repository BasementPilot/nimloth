# Nimloth

*Born in Franconia. Forged in Rust.*

[![CI](https://github.com/BasementPilot/nimloth/actions/workflows/ci.yml/badge.svg)](https://github.com/BasementPilot/nimloth/actions/workflows/ci.yml)
![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-blue)
![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)

A zero-dependency XML processing engine written in pure Rust,
targeting XPath 3.1, XSLT 3.0 and XQuery 3.1.

The code is safe, stable Rust with **zero third-party dependencies**.

Nimloth has an XPath 3.1 engine, validators for XML Schema 1.1 and ISO Schematron,
an XSLT 3.0 processor and an XQuery 3.1 processor, for Rust, the command line, and as
WebAssembly for JavaScript.

> **Status:** version 0.4.0. The languages are implemented and tested with the official W3C test suites:
>
> | Language | Applicable tests passed |
> |---|---|
> | XPath 3.1 | 100 % |
> | XQuery 3.1 (without static typing) | 100 % |
> | XSLT 3.0 | 99.3 % |
> | XML Schema 1.1 | 99.4 % |
>
> Nimloth is new and not widely used yet, and interfaces can still change before 1.0. What is missing fails with a clear
> error (`nmlt:NMLT0002`) instead of a wrong result. [CONFORMANCE.md](CONFORMANCE.md) explains every remaining test; the
> results are no official certification, and Nimloth does **not** claim compliance.

## Installation

```
cargo add nimloth
```

It needs Rust 1.85 or newer. With `--no-default-features` it has XML and XPath only; `xsd`, `xslt`, `xquery` and
`schematron` are features. The command line program:

```
cargo install nimloth-cli
```

The [releases](https://github.com/BasementPilot/nimloth/releases) have it ready to run for Windows, Linux and macOS, and
the package for JavaScript.

## Is it for you?

Nimloth fits if you need XPath, XSLT, XQuery or XML Schema in current versions, in Rust or WebAssembly, without
libraries in C and without Java, or if documents and expressions come from others. Something else is the better choice if

- you only want to read XML into structs, or need the fastest parser: a small crate for that does less and is quicker;
- you need a processor that has been in production for years: Nimloth is new, and hardly anybody else has tested it;
- you need XSLT 1.0 with the extensions of libxslt, static typing, or XQuery Update.

## Quick start

```rust
use nimloth::{Document, XPath};

fn main() -> Result<(), nimloth::Error> {
    let document = Document::parse(r#"<books><book price="42">Rust</book></books>"#)?;
    let expression = XPath::compile("//book[@price > 20]")?;
    for item in expression.evaluate(&document)?.iter() {
        println!("{}", item.string_value()?);
    }
    Ok(())
}
```

Namespaces and external variables:

```rust
let expression = XPath::builder()
    .namespace("lib", "https://example.org/library")?
    .variable("minimum")?
    .compile("//lib:book[@price > $minimum]")?;

let result = expression.context().document(&document).variable("minimum", 20)?.evaluate()?;
```

Compiled expressions are immutable, `Send + Sync`, and reusable across documents.

XML Schema validation, and typed trees in XPath:

```rust
use nimloth::{Document, Schema, XPath};

let schema = Schema::from_file("order.xsd")?;
let order = schema.validate(&Document::from_file("order.xml")?)?;
let total = XPath::builder().schema(&schema).compile("sum(//price)")?.evaluate(&order)?;
```

XSLT:

```rust
use nimloth::Document;
use nimloth::xslt::{Stylesheet, Transformation};

let sheet = Stylesheet::from_file("books.xsl")?;
let books = Document::from_file("books.xml")?;
let results = Transformation::new(&sheet).source(books.root()).run().into_result()?;
println!("{}", results.principal().serialize()?);
```

XQuery:

```rust
use nimloth::Document;
use nimloth::xquery::{Execution, Query};

let query = Query::parse("for $b in //book order by $b/title return <li>{data($b/title)}</li>")?;
let books = Document::from_file("books.xml")?;
println!("{}", Execution::new(&query).source(books.root()).run()?.serialize()?);
```

Schematron, for rules that a schema cannot state, with messages for people:

```rust
use nimloth::Document;
use nimloth::schematron::Schema;

let rules = Schema::from_file("rules.sch")?;
for finding in rules.validate(&Document::from_file("invoice.xml")?.root())?.findings() {
    println!("{finding}");
}
```

More: the [user guide](docs/guide.md) and the [examples](crates/nimloth/examples).

## Command line

```
cargo build --release -p nimloth-cli
nimloth xpath "1 + 2"
nimloth xpath "//book/title" books.xml
nimloth xpath "count(//book)" books.xml
nimloth xpath --namespace lib=urn:library "//lib:book" books.xml
nimloth xpath --var min=20 '//book[@price > number($min)]' books.xml
nimloth xpath --explain "//book"
nimloth xpath --encoding UTF-16 / books.xml
nimloth xpath --schema books.xsd "sum(//price)" books.xml
nimloth validate --schema books.xsd books.xml
nimloth validate --use-locations books.xml
nimloth validate --allow-undeclared --schema old.xsd books.xml
nimloth validate --schematron rules.sch --allow warning invoice.xml
nimloth validate --schematron rules.sch --svrl report.xml invoice.xml
nimloth validate --schema invoice.xsd --schematron rules.sch --profile invoice.xml
nimloth validate --dtd --entities . books.xml
nimloth xpath --xinclude --entities . "count(//chapter)" book.xml
nimloth xslt books.xsl books.xml
nimloth xslt --param year=2026 --output out/index.html books.xsl books.xml
nimloth xslt --stream --output out.xml filter.xsl larger-than-memory.xml
nimloth xquery books.xq books.xml
nimloth xquery --query "<n>{count(//book)}</n>" books.xml
cat books.xml | nimloth xpath "//title" -
```

`nimloth lsp` shows errors in stylesheets, rules, schemas and queries in your editor while you write them:
[how to set it up](docs/editors.md).

Exit codes: 0 success, 1 error in an expression, query or stylesheet, or a document that `validate` finds not valid, 2 usage error,
3 input error, such as a document that is malformed or not valid for `--schema` of the other commands.

## JavaScript

[`crates/nimloth-wasm`](crates/nimloth-wasm/README.md) runs in browsers, Node.js, Deno and Bun:

```js
import { load } from "nimloth";                 // npm install nimloth

const nimloth = await load();
const books = nimloth.parse("<books><book price='42'>Rust</book></books>");
nimloth.xpath("//book[@price > 20]/string()", { context: books });   // [ "Rust" ]
nimloth.transform(stylesheet, books, { parameters: { title: "Books" } }).text;
```

Streamable stylesheets also transform documents there that are larger than the memory, from web streams and other sources
in pieces.

## Workspace

| Crate | Purpose |
|---|---|
| `nimloth` | Public facade: `Document`, `XPath`, `Expression`, `Schema`, `Validator`, `xslt`, `xquery`, `schematron` |
| `nimloth-xdm` | XDM 3.1: atomic values, node store, sequences, errors, sequence types |
| `nimloth-xml` | XML 1.0 and 1.1 + Namespaces parser, DTD validation, XInclude and serializer |
| `nimloth-functions` | F&O 3.1 function library, shared by all languages |
| `nimloth-xpath` | Lexer, parser, compiler and evaluator for XPath 3.1 and the expressions of XQuery 3.1 |
| `nimloth-xsd` | XML Schema 1.1: schema reader, components and validator |
| `nimloth-xslt` | XSLT 3.0: stylesheets, packages, transformations |
| `nimloth-xquery` | XQuery 3.1: modules, prologs, running queries |
| `nimloth-schematron` | ISO Schematron: rules, findings, reports in SVRL |
| `nimloth-cli` | The `nimloth` binary, with the language server |
| `nimloth-wasm` | WebAssembly module and API for JavaScript |
| `tools/qt3-runner` | W3C QT3 conformance runner |
| `tools/xsd-runner` | W3C XML Schema test suite runner |
| `tools/xml-runner` | W3C XML conformance test suite runner |
| `tools/xslt-runner` | W3C XSLT 3.0 test suite runner |
| `tools/schematron-runner` | Runner for the conformance tests of Schematron and the rules of EN 16931 |
| `tools/bench` | Dependency-free benchmark harness |
| `tools/fuzz` | Dependency-free mutation fuzzer |
| `tools/unicode-gen` | Makes the tables of characters, languages, time zones and encodings |
| `tools/wasm` | Runs tests and suites as WebAssembly in Node.js |
| `editors/vscode` | Extension for Visual Studio Code |

See [docs/architecture.md](docs/architecture.md).

## Development

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
cargo run --release -p qt3-runner        # needs the QT3 suite, see tests/conformance/README.md
cargo run --release -p qt3-runner -- --xquery    # the same suite for XQuery
cargo run --release -p xsd-runner        # needs the W3C XSD suite, likewise
cargo run --release -p xml-runner        # needs the W3C XML suite, likewise
cargo run --release -p xslt-runner       # needs the W3C XSLT suite, likewise
cargo run --release -p schematron-runner # needs two collections, likewise
cargo run --release -p nimloth-bench
cargo run --release -p nimloth-fuzz -- 400000 1   # mutation fuzzing, must report no problems
cargo run --release -p nimloth-fuzz -- joins 50000 1   # joins with and without indexes
cargo run --release -p nimloth-fuzz -- steps      # time per step of expensive operations
node crates/nimloth-wasm/build.mjs        # WebAssembly, see crates/nimloth-wasm/README.md
node --expose-gc crates/nimloth-wasm/test/run.mjs
```

Contributions are welcome: [CONTRIBUTING.md](CONTRIBUTING.md). Vulnerabilities: [SECURITY.md](SECURITY.md).
Rules and places in the code: [AGENTS.md](AGENTS.md). Plan: [ROADMAP.md](ROADMAP.md).

## Name

Nimloth takes its name from the White Tree of Númenor in J.R.R. Tolkien's legendarium,
reflecting the tree-based structure of XML documents and the navigation of their
branches through XPath.

## License

Nimloth is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Some files are generated from data of Unicode, Inc. and the W3C,
whose notices are in [THIRD-PARTY.md](THIRD-PARTY.md).

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.
