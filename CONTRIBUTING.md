# Contributing

Thank you for your interest. Bug reports, tests and corrections of the documentation are as welcome as code.

## Reporting a bug

Please give the smallest document and expression, stylesheet, query or schema that shows it, what you expected, and the
section of the specification that says so, if you know it. Problems of security go [another way](SECURITY.md).

## Before you write code

For anything larger than a correction, open an issue first. Some things are fixed and not up for change:

- **No dependencies**, also not for tests or builds, and no `unsafe` code.
- The W3C specifications decide about behaviour, not other processors. Errors have the codes of the specification.
- What is missing fails with `nmlt:NMLT0002` and never gives a wrong result.
- No `unwrap`, `expect` or `panic!` outside of tests.

[AGENTS.md](AGENTS.md) has all rules and says where things are, [docs/architecture.md](docs/architecture.md) how they fit
together, and [docs/decisions](docs/decisions) why.

## Checks

You need Rust 1.85 or newer. CI runs these for every pull request:

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
```

Every change of behaviour needs tests: for what works, for what must fail and with which code, and for edge cases. Changes
of the parser, the evaluator or a processor should also pass the official test suites and the fuzzer;
[tests/conformance/README.md](tests/conformance/README.md) says how to get and run them. If you cannot, say so in the
pull request. The expected results of the suites are never changed.

## Pull requests

Keep them to one topic, describe what changes for users, and add it to [CHANGELOG.md](CHANGELOG.md) under "Unreleased".

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as
defined in the Apache-2.0 license, shall be dual licensed as MIT or Apache-2.0, without any additional terms or conditions.

Please be kind: the [code of conduct](CODE_OF_CONDUCT.md) applies everywhere in the project.
