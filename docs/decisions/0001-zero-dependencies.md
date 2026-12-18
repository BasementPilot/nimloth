# 0001 — Zero third-party dependencies

**Status:** accepted (project requirement)

**Context.** Nimloth must be fully auditable, reproducible and embeddable
(including WebAssembly) without supply-chain exposure.

**Decision.** Only std/core/alloc and internal crates. Regex engine, decimal
and big-integer arithmetic, XML parsing, CLI argument parsing, the test
runner and benchmarks are written in-house.

**Consequences.** More code to own and test; every substitute must follow the
relevant spec. Verified by `cargo tree` and Cargo.lock inspection in the
regular workflow.
