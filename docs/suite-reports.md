# Reports about the test suites

Expected results that contradict the specification in our reading. **Nothing here has
been sent**; that is up to the maintainer. Each file below is one issue: the first line is
the title, the text after the rule is the body.

| Issue | Repository | Tests |
|---|---|---|
| [Error codes](suite-reports/xslt-1-error-codes.md) | `w3c/xslt30-test` | 15 |
| [Results that cannot be reached, dependencies](suite-reports/xslt-2-results-and-dependencies.md) | `w3c/xslt30-test` | 12 |
| [White space](suite-reports/xslt-3-white-space.md) | `w3c/xslt30-test` | 17 |
| [Results of XSD 1.0](suite-reports/xsd-versions.md) | `w3c/xsdtests` | 107 groups |

## How they were checked

- The tests were read twice (2026-12-16), the second time by readers who did not know the first
  answer. Before writing, every claim was compared with the test files and the text of the
  specifications again (2026-12-17). The suites were at `fddf1cf` and `7bc3365`, the current state
  of both repositories on that day.
- Where a text says that a correction gives the expected result, it was tried with a copy of
  the files: `package-021err`, `package-022err`, `accumulator-038`, `accumulator-073`, `assert_029` and
  `targetNamespace_005`.
- All issues and pull requests of both repositories were searched on 2026-12-17, with their comments
  and the changes of the open pull requests. None is about these tests.

## Left out

- `particlesZ007` contradicts `simple093` about `xs:NOTATION` as the member of a union. The open issue
  12 of `w3c/xsdtests` is about this question; a comment there could name the two tests.
- Tests that Bugzilla lists as queried, and others where only the choice of the implementation differs, such as
  generated prefixes (`attribute-0004`) or indentation (`output-0102c`).
- `w3c/qt3tests` and the XML suite: no deviations that a report could resolve.
