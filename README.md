# Pegnix

*Born in Franconia. Forged in Rust.*

Pegnix is a modern, standards-driven XML processing platform written entirely
in safe, stable Rust with **zero third-party dependencies**. Its name comes from
the Pegnitz river flowing through Nürnberg, Middle Franconia.

Pegnix has an XPath 3.1 engine, an XML Schema 1.1 validator, an XSLT 3.0
processor and an XQuery 3.1 processor, for Rust, the command line, and as
WebAssembly for JavaScript.

> **Status:** early development (0.1.0). The XPath 3.1 language and the
> F&O 3.1 function library are implemented; every applicable QT3 test passes,
> also those for the optional namespace axis. XML Schema 1.1 is implemented
> and passes 99.4 % of the applicable tests of the W3C XSD test suite; the
> reason for every other result is documented. XSLT 3.0 is implemented and
> passes 99.3 % of the applicable tests of the W3C XSLT suite; the others are
> explained as well. Documents can be larger than the memory, also where several
> branches of `xsl:fork` need them. XQuery 3.1 is implemented with all optional features
> except static typing, and every applicable QT3 test passes. Unsupported features fail
> with the explicit error `pgnx:PGNX0002`. Pegnix does **not** claim
> compliance with any of them. See [CONFORMANCE.md](CONFORMANCE.md).

## Quick start

```rust
use pegnix::{Document, XPath};

fn main() -> Result<(), pegnix::Error> {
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
use pegnix::{Document, Schema, XPath};

let schema = Schema::from_file("order.xsd")?;
let order = schema.validate(&Document::from_file("order.xml")?)?;
let total = XPath::builder().schema(&schema).compile("sum(//price)")?.evaluate(&order)?;
```

XSLT:

```rust
use pegnix::Document;
use pegnix::xslt::{Stylesheet, Transformation};

let sheet = Stylesheet::builder().compile(&Document::from_file("books.xsl")?.root())?;
let books = Document::from_file("books.xml")?;
let results = Transformation::new(&sheet).source(books.root()).run().into_result()?;
println!("{}", results.principal().serialize()?);
```

XQuery:

```rust
use pegnix::Document;
use pegnix::xquery::{Execution, Query};

let query = Query::parse("for $b in //book order by $b/title return <li>{data($b/title)}</li>")?;
let books = Document::from_file("books.xml")?;
println!("{}", Execution::new(&query).source(books.root()).run()?.serialize()?);
```

## Command line

```
cargo build --release -p pegnix-cli
pegnix xpath "1 + 2"
pegnix xpath "//book/title" books.xml
pegnix xpath "count(//book)" books.xml
pegnix xpath --namespace lib=urn:library "//lib:book" books.xml
pegnix xpath --var min=20 "//book[@price > $min]" books.xml
pegnix xpath --explain "//book"
pegnix xpath --encoding UTF-16 / books.xml
pegnix xpath --schema books.xsd "sum(//price)" books.xml
pegnix validate --schema books.xsd books.xml
pegnix validate --use-locations books.xml
pegnix validate --allow-undeclared --schema old.xsd books.xml
pegnix validate --dtd --entities . books.xml
pegnix xpath --xinclude --entities . "count(//chapter)" book.xml
pegnix xslt books.xsl books.xml
pegnix xslt --param year=2026 --output out/index.html books.xsl books.xml
pegnix xslt --stream --output out.xml filter.xsl larger-than-memory.xml
pegnix xquery books.xq books.xml
pegnix xquery --query "<n>{count(//book)}</n>" books.xml
cat books.xml | pegnix xpath "//title" -
```

Exit codes: 0 success, 1 error in an expression, query or stylesheet, or invalid document, 2 usage error, 3 input error.

## JavaScript

[`crates/pegnix-wasm`](crates/pegnix-wasm/README.md) runs in browsers, Node.js, Deno and Bun:

```js
import { load } from "./js/pegnix.js";

const pegnix = await load();
const books = pegnix.parse("<books><book price='42'>Rust</book></books>");
pegnix.xpath("//book[@price > 20]/string()", { context: books });   // [ "Rust" ]
pegnix.transform(stylesheet, books, { parameters: { title: "Books" } }).text;
```

## Workspace

| Crate | Purpose |
|---|---|
| `pegnix` | Public facade: `Document`, `XPath`, `Expression`, `Schema`, `xslt`, `xquery` |
| `pegnix-xdm` | XDM 3.1: atomic values, node store, sequences, errors, sequence types |
| `pegnix-xml` | XML 1.0 and 1.1 + Namespaces parser, DTD validation, XInclude and serializer |
| `pegnix-functions` | F&O 3.1 function library, shared by all languages |
| `pegnix-xpath` | Lexer, parser, compiler and evaluator for XPath 3.1 and the expressions of XQuery 3.1 |
| `pegnix-xsd` | XML Schema 1.1: schema reader, components and validator |
| `pegnix-xslt` | XSLT 3.0: stylesheets, packages, transformations |
| `pegnix-xquery` | XQuery 3.1: modules, prologs, running queries |
| `pegnix-cli` | The `pegnix` binary |
| `pegnix-wasm` | WebAssembly module and API for JavaScript |
| `tools/qt3-runner` | W3C QT3 conformance runner |
| `tools/xsd-runner` | W3C XML Schema test suite runner |
| `tools/xml-runner` | W3C XML conformance test suite runner |
| `tools/xslt-runner` | W3C XSLT 3.0 test suite runner |
| `tools/bench` | Dependency-free benchmark harness |
| `tools/fuzz` | Dependency-free mutation fuzzer |
| `tools/wasm` | Runs tests and suites as WebAssembly in Node.js |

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
cargo run --release -p pegnix-bench
cargo run --release -p pegnix-fuzz -- 400000 1   # mutation fuzzing, must report no problems
cargo run --release -p pegnix-fuzz -- joins 50000 1   # joins with and without indexes
cargo run --release -p pegnix-fuzz -- steps      # time per step of expensive operations
node crates/pegnix-wasm/build.mjs        # WebAssembly, see crates/pegnix-wasm/README.md
node --expose-gc crates/pegnix-wasm/test/run.mjs
```

Contributor and agent instructions: [AGENTS.md](AGENTS.md). Plan: [ROADMAP.md](ROADMAP.md).

## License

Pegnix is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Some files are generated from data of Unicode, Inc. and the W3C,
whose notices are in [THIRD-PARTY.md](THIRD-PARTY.md).

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.
