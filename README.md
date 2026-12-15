# Pegnix

*Born in Franconia. Forged in Rust.*

Pegnix is a modern, standards-driven XML processing platform written entirely
in safe, stable Rust with **zero third-party dependencies**. Its name comes from
the Pegnitz river flowing through Nürnberg, Middle Franconia.

The first milestone is a complete XPath 3.1 engine. XSLT 3.0, XQuery 3.1,
XML Schema and WebAssembly support are planned on the same foundations.

> **Status:** early development (0.1.0). The XPath 3.1 language and the
> F&O 3.1 function library are implemented; every applicable QT3 test passes
> except 151 that need schema awareness, a time zone database or external
> entities (reported as unsupported). Unsupported features fail with the
> explicit error `pgnx:PGNX0002`. Pegnix does **not** claim XPath 3.1
> compliance. See [CONFORMANCE.md](CONFORMANCE.md).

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

## Command line

```
cargo build --release -p pegnix-cli
pegnix xpath "1 + 2"
pegnix xpath "//book/title" books.xml
pegnix xpath "count(//book)" books.xml
pegnix xpath --namespace lib=urn:library "//lib:book" books.xml
pegnix xpath --var min=20 "//book[@price > $min]" books.xml
pegnix xpath --explain "//book"
cat books.xml | pegnix xpath "//title" -
```

Exit codes: 0 success, 1 expression error, 2 usage error, 3 input error.

## Workspace

| Crate | Purpose |
|---|---|
| `pegnix` | Public facade: `Document`, `XPath`, `Expression` |
| `pegnix-xdm` | XDM 3.1: atomic values, node store, sequences, errors, sequence types |
| `pegnix-xml` | XML 1.0 + Namespaces parser and serializer |
| `pegnix-functions` | F&O 3.1 function library, shared by all languages |
| `pegnix-xpath` | XPath 3.1 lexer, parser, compiler and evaluator |
| `pegnix-cli` | The `pegnix` binary |
| `tools/qt3-runner` | W3C QT3 conformance runner |
| `tools/bench` | Dependency-free benchmark harness |
| `tools/fuzz` | Dependency-free mutation fuzzer |

See [docs/architecture.md](docs/architecture.md).

## Development

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
cargo run --release -p qt3-runner        # needs the QT3 suite, see tests/conformance/README.md
cargo run --release -p pegnix-bench
cargo run --release -p pegnix-fuzz -- 400000 1   # mutation fuzzing, must report no problems
```

Contributor and agent instructions: [AGENTS.md](AGENTS.md). Plan: [ROADMAP.md](ROADMAP.md).

## License

Not decided yet.
