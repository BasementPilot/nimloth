# Conformance testing

The W3C test suites are not committed (size and licensing). Fetch them manually.

## QT3 (XPath 3.1)

```
git clone --depth 1 https://github.com/w3c/qt3tests.git tests/conformance/qt3tests
cargo run --release -p qt3-runner                       # all test sets
cargo run --release -p qt3-runner -- --filter fn-sub    # sets whose name starts with fn-sub
```

The report is written to `tests/conformance/reports/qt3-report.txt` (gitignored):
totals, per-test-set counts, unsupported reasons and every failure with its
expression.

## XML Schema 1.1

```
git clone --depth 1 https://github.com/w3c/xsdtests.git tests/conformance/xsdtests
cargo run --release -p xsd-runner                       # all test sets
cargo run --release -p xsd-runner -- --filter Wild      # sets or groups whose name contains Wild
```

The report is `tests/conformance/reports/xsd-report.txt`. Failures with a
known reason are grouped by it (`tools/xsd-runner/src/deviations.txt`); only
others make the runner fail. Two liberties of the host are used: the runner
follows `xsi:schemaLocation` for namespaces that the schema does not cover,
and stands in for `xlink.xsd`, which some tests import from the network, with
a schema of its own.

Statuses of both runners: pass, fail, unsupported, not applicable. Expected
results are never modified. Normal `cargo test` never needs the suites or the
network.
