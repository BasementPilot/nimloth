# Conformance testing

The W3C QT3 suite is not committed (size and licensing). Fetch it manually:

```
git clone --depth 1 https://github.com/w3c/qt3tests.git tests/conformance/qt3tests
cargo run --release -p qt3-runner                       # all test sets
cargo run --release -p qt3-runner -- --filter fn-sub    # sets whose name starts with fn-sub
```

The report is written to `tests/conformance/reports/qt3-report.txt` (gitignored):
totals, per-test-set counts, unsupported reasons and every failure with its
expression. Statuses: pass, fail, unsupported, not applicable. Expected
results are never modified. Normal `cargo test` never needs the suite or the network.
