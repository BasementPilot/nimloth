# Conformance testing

The W3C test suites are not committed (size and licensing). Fetch them manually.
On GitHub, the workflow `conformance.yml` does that for fixed versions, weekly
or on demand.

## QT3 (XPath 3.1 and XQuery 3.1)

```
git clone --depth 1 https://github.com/w3c/qt3tests.git tests/conformance/qt3tests
cargo run --release -p qt3-runner                       # all test sets
cargo run --release -p qt3-runner -- --filter fn-sub    # sets whose name starts with fn-sub
cargo run --release -p qt3-runner -- --xquery           # the same tests as queries
```

The report is written to `tests/conformance/reports/qt3-report.txt` (gitignored),
for XQuery to `qt3-xquery-report.txt`:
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

## XML 1.0 and 1.1

Download <https://www.w3.org/XML/Test/xmlts20130923.zip> and unpack it, so that
`tests/conformance/xmlconf/xmlconf.xml` exists.

```
cargo run --release -p xml-runner                       # all tests
cargo run --release -p xml-runner -- --filter P45       # tests whose ID contains P45
```

The report is `tests/conformance/reports/xml-report.txt`. It also lists the
message of every expected rejection. Known reasons for failures are in
`tools/xml-runner/src/deviations.txt`.

## XSLT 3.0

```
git -c core.autocrlf=false clone --depth 1 https://github.com/w3c/xslt30-test.git tests/conformance/xslt30-test
cargo run --release -p xslt-runner                      # all test sets
cargo run --release -p xslt-runner -- --filter number   # sets whose name starts with number
```

With `--streaming` only the tests for streaming run, and documents are processed while they are read. The reports are
`tests/conformance/reports/xslt-report.txt` and `xslt-streaming-report.txt`. Known
reasons for failures are in `tools/xslt-runner/src/deviations.txt` and
`streaming.txt`; only others make the runner fail. Line ends
must stay as they are in the repository, hence `autocrlf`.

Statuses of all runners: pass, fail, unsupported, not applicable. Expected
results are never modified. Normal `cargo test` never needs the suites or the
network.

## Schematron

```
git clone --depth 1 https://github.com/Schematron/schematron-conformance.git tests/conformance/schematron-conformance
git clone --depth 1 --branch validation-1.3.17 https://github.com/ConnectingEurope/eInvoicing-EN16931.git tests/conformance/en16931
cargo run --release -p schematron-runner                     # both collections
cargo run --release -p schematron-runner -- --filter BR-CO   # files whose path contains BR-CO
```

The second collection has the European rules for electronic invoices (EUPL 1.2) with tests, examples, and stylesheets
that were made of the rules. The report is `tests/conformance/reports/schematron-report.txt`. Known reasons for failures are in
`tools/schematron-runner/src/deviations.txt`.
