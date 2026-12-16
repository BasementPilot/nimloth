# Drafts of reports about the test suites

Expected results that contradict the specification in our reading, checked twice
(2026-12-16), the second time by readers who did not know the first answer.
**Nothing here has been sent.** Each section could become an issue of the repository it
names, if the maintainer decides so. Tests that Bugzilla already lists as queried are
left out, as are those where the specification permits both results.

## w3c/xslt30-test

### Codes of XSLT 2.0 that XSLT 3.0 does not have

| Tests | Expected | By XSLT 3.0 |
|---|---|---|
| `error-0720a` to `error-0720d` | `XTSE0720` | `XTDE0640`: the note on attribute sets that use themselves says that this was a static error before |
| `error-0600a` | `XTTE0600` | `XTTE0590`: the default value counts as the supplied one (§9.2.1) |
| `extension-functions-0105` | `XTSE0800` | `XTSE0085` (§24.2.1) |

### Other codes

| Tests | Expected | By XSLT 3.0 |
|---|---|---|
| `error-0610d`, `static-012` | `XTDE0700` | `XTDE0050` (§2.3.2, §9.2.2): a stylesheet parameter without its value; `XTDE0700` is for template parameters |
| `static-013` | `XTDE0050` | `XTTE0590` (§9.2.1): there is a default value, but of another type |
| `validation-0006` | `XTTE1555` | `XTTE1540` (§25.4.1.2): a value that is not valid against `type`; `XTTE1555` is for the constraints of documents |
| `validation-1702` | `XTTE1510` | `XTTE1515`: `validation="lax"`; `XTTE1510` is for `strict` |
| `package-021err`, `package-022err` | `XTSE3050` | `XTSE0020`: `me:function1#0` as `name` of `xsl:function`, and `function#0` as `component` |
| `evaluate-042` | `XPST0008` | `XTDE3160` (§10.4) for every static error of the expression |
| `import-schema-203` | `XXXX9999` | A placeholder; `XTSE0220` (§3.15) |

### Expected results that cannot be reached

- `accumulator-038`: the template `main` of an `xsl:package` has no `visibility`, so it is
  private (§3.5.3.1) and the transformation cannot start with it (`XTDE0040`).
- `accumulator-073`: the mode has no `use-accumulators`, so the accumulator does not apply to
  the source document, nor to its copy (§18.2.2, §18.2.10): `XTDE3362`. With
  `use-accumulators="#all"` the expected result comes out.
- `date-064`: `[PNn,3-3]` needs at least three characters, so `AM` gets a space
  (F&O 3.1 §9.8.4.2); the expected result has none.
- `base-uri-052`: with XInclude 1.1 §4.7.5 the base URI is that of the included
  document. The comment in the test says that it follows Xerces.
- `evaluate-048`: if `document()` is not available in `xsl:evaluate` (§10.4.2), the result of
  `function-lookup` is empty and calling it is `XPTY0004`, which is not among the expected codes.

### White space

In these tests the expected XML has white space that the stylesheet does not write, or lacks
some that it does, so that only a comparison without white space succeeds: `as-1303`, `as-1304`,
`attribute-set-1508`, `attribute-set-1509`, `function-1701`, `use-package-170` to
`use-package-173`, `for-each-group-085`, `accumulator-054`, `type-0114`,
`type-functions-0401`, `namespace-2606`, `on-non-empty-004`, `on-non-empty-005`, `validation-0201`.

### Dependencies

- `merge-097` needs the `?select=` of Saxon's collection URIs, as its comment says.
- `docbook-001` needs one of the extension instructions `exsl:document`, `saxon:output` or
  `redirect:write`; without one the stylesheet ends with `xsl:message terminate="yes"`.
- `error-1160a` needs `http://www.w3.org/2005/11/schema-for-xslt20.xsd` from the network.
- `date-094e`, `date-094f`, `date-095e`, `date-095f` need a processor with a limit for years. XSD 1.1
  Part 2 §5.4 sets only a minimum.

## w3c/xsdtests

These results are those of XSD 1.0. They could get a version, such as
`<expected validity="valid" version="1.0"/>` and `<expected validity="invalid" version="1.1"/>`.

- 195 tests (100 schemas and their documents), for example `ctD029`, `particlesJb003` and
  `assert_029`, which is marked 1.1 itself: the restriction declares an element or attribute that the
  base type allows only through a strict wildcard, without a global declaration. By XSD 1.1
  Part 1 §3.4.6.4 the default binding in the base type is the keyword *strict*, which
  subsumes no declaration. W3C bug 4067 came to the same result. The list is the first
  group in `tools/xsd-runner/src/deviations.txt`.
- `disallowedSubst00503m3` to `m5`: §3.3.6.1 clause 4 (`e-props-correct.4`) with the definition of
  *validly substitutable* in §3.3.4 makes the schema an error, as the type of the head blocks
  restrictions.
- `s3_4_2_4si03`: §3.6.2.1 permits attribute groups that refer to each other in a circle.
- `particlesK006`: the restriction accepts nothing that the base type does not (§3.4.6.4).
- `particlesZ033_g`: an element may compete with a wildcard (§3.8.6.4).
- `annotF001`: the schema for `xml:lang` permits the empty string.
- `particlesZ007` and `simple093` contradict each other: both have a union with the member
  `xs:NOTATION`; one expects that the schema is valid, the other one that it is not.

## w3c/qt3tests and the XML suite

No deviations that a report could resolve.
