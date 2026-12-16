# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 12 are done. Publishing crates and the JavaScript package needs a
decision of the maintainer. Groups A to F are done; the queue goes on with G.

## Plan for the known limitations

Every entry of "Known limitations" in [CONFORMANCE.md](../CONFORMANCE.md) is in
one of the groups below. Within a group, the order is the suggested one. An item is
done when it has tests as AGENTS.md asks for, the suites show no new failures,
and its limitation is gone from CONFORMANCE.md.

### A. Deviations from a specification

All done: prefixes in HTML 5 output, `cos-ct-extends.1.5`, defaulted QNames.

### B. Gaps for users, no new data needed

All done: B1 (step limit for parsing, compiling and loading schemas), B2
(output as bytes), B3 (`fn:trace`), B4 (annotations of schemas), B5 (type of
the context item), B6 (`liberal` in `parse-json`), B7 (`xsi:schemaLocation`).

### C. Needs data files from the maintainer

Nothing may be downloaded without approval. The generators exist or extend
`tools/unicode-gen`; new data needs an entry in THIRD-PARTY.md. All done: C1
(tables of Unicode 18.0; case mappings still come from the Rust standard library),
C2 (German, French, Spanish and Italian names and number words) and C3 (orders of
languages and `reorder` in collations), both from CLDR 49.

### D. Optional features

All done: D1 (calendars), D2 (namespace axis), D3 (XML 1.1), D4 (validation
against DTDs, ADR 0020), D5 (`FULLY-NORMALIZED`) and D6 (measured: sequences stay
vectors, but the first items are computed without the rest, ADR 0021).

### E. Stays as it is

Undeclared entities, case mappings, `disable-output-escaping`, streaming and static typing
were here; they are now in I and L.

- Languages are added on demand; others use English and say so.
- EBCDIC and other encodings that hardly any document has are not read.
- Output has the encodings that every XML processor can read, and ISO-8859-1.
- Defaulted QNames without a namespace cannot be written where the document has a
  default namespace, as `xmlns=""` would change the names around them.
- Limits protect the host.
- `fn:transform` and `fn:load-xquery-module` need the consent of the host, as they
  run other programs.
- Resources, external entities and environment variables need the consent of
  the host (docs/security.md).
- Assertions see only built-in types and no other documents, as XSD 1.1 says.
- Typed trees come from validation, and `xs:NOTATION` is abstract: both are
  rules of the specifications.
- `validate=true` in `json-to-xml` needs a schema, as F&O says.

### F. Gaps that remained

All done: F1 (markup across parameter entities), F2 (encodings), F3 (Danish, Dutch,
Norwegian, Polish, Portuguese and Swedish in `format-*`), F4 (prefixes of defaulted
QNames) and F5 (identity constraints and assertions after other violations).
Further languages need an entry in `tools/unicode-gen` (ADR 0018); a reader of the
language should look at the words, as the CLDR has mistakes.

## Plan for conformance

Measured on 2026-12-16 by running tests that the runners leave out as not applicable.
Numbers of tests are from that experiment; its changes to the runners are not in the
repository. Sizes: S, M, L, XL. Order: G to K, then a decision about L.

### G. Run what is left out without need

| | Item | Found | Size |
|---|---|---|---|
| G1 | QT3: switch on `infoset-dtd`, `limits=year_lt_0` and other dependencies that Pegnix meets | All tests of `infoset-dtd` (27 and 32) and `year_lt_0` pass already | S |
| G2 | XSLT: run the streaming tests in memory in the weekly workflow, as a result of its own | About 2,700 of 2,897 pass; 152 only miss `XTSE3430` (group L), about 36 need a look | S |
| G3 | Sort out those 36: whitespace of the expected result, or a mistake of Pegnix | Candidates: untyped copies without schema awareness (`si-copy-023`), `merge-082`, `XTTE1512` in `streamable-021`, accumulators through function items (`accumulator-061`) | M |

The numbers in CONFORMANCE.md stay separate: tests that need streaming do not count as
passes while Pegnix does not stream.

### H. XML 1.1 in values and queries

Documents can be XML 1.1, but strings, constructors and the text of queries follow XML 1.0.
All of this is permitted, and one option closes it: the host chooses the version.

| | Item | Found | Size |
|---|---|---|---|
| H1 | Option for the XML version in the static context: characters in `codepoints-to-string`, JSON, literals and character references | About 15 tests that fail in both languages or only in XQuery | M |
| H2 | XQuery: line endings of XML 1.1 (`&#x85;`, `&#x2028;`) and `xmlns:p=""` in constructors, with `undeclare-prefixes` in the output | 7 tests (`line-ending-Q004` to `Q006`, `XQST0085b`, `c`, `K2-Serialization-20`, `21`) | M |

### I. Small gaps

| | Item | Found | Size |
|---|---|---|---|
| I1 | `disable-output-escaping`, as an option of the host | 33 tests do not apply, about 20 of them and 3 others fail | M |
| I2 | References to undeclared entities: an option that leaves them out and tells the host. The only limitation that a specification does not allow | 1 test of the XML suite | S |
| I3 | Ideographic numbers in `format-integer` (`一`) as the suite expects them | 1 test | S |
| I4 | Default language by the host, also with a region (`fr-CA`); XSLT package versions by choice of the host (`lowest_version`); HTML 4 as default | 1, 8 and 2 tests | S |
| I5 | Recursion as WebAssembly: smaller frames of function and template calls | 10 tests of QT3 and XSLT | M |
| I6 | Case mappings of Unicode 18.0 instead of those of the Rust standard library. Needs `UnicodeData.txt` and `SpecialCasing.txt` for the generator | Limitation in CONFORMANCE.md | S |
| I7 | XInclude 1.1 for documents, through the resolver of the host | 1 test; useful beyond the suites | M |

### J. Review of explained failures

Nothing is wrong by the suites, but the reasons are our own reading.

- J1: read the 65 reasons of XSLT and the 12 + 38 of XML Schema once more against the
  text of the specification, by somebody who does not know the first answer. (S)
- J2: the 195 schemas that XSD 1.1 §3.4.6.4 rejects: an option that accepts such
  restrictions with a warning, for schemas written for XSD 1.0. The default stays. (M)
- J3: report the mistakes of the suites to the W3C. Needs the approval of the
  maintainer, as it is public. (S)

### K. Beyond the suites

- K1: error codes. 54 codes that the suites name do not occur in the crates. Most are of
  XSLT 2.0 or alternatives to the code Pegnix raises; the others need a test or a
  reason. Then the same with the lists of codes in the specifications themselves. (M)
- K2: a table of rules of XSLT 3.0 and XQuery 3.1 ("must") with the test for each, as
  for F&O. (L)
- K3: XQuery and XSLT with large inputs: the 1,460 tests for Unicode 9.0 take 3 seconds
  each, mostly for matching a character class with every character. (M)

### L. Large optional features (need a decision)

| | Item | Gain | Size |
|---|---|---|---|
| L1 | Streamability analysis (XSLT §19): `XTSE3430` for what is not streamable | 152 tests; needed for L2 | L |
| L2 | Execution without the whole document in memory | Documents larger than the memory; the 2,897 streaming tests apply | XL |
| L3 | Static Typing Feature for XPath and XQuery | 46 and 75 tests; hardly used in practice | XL |

Not planned: XSLT 2.0 as a version of its own (1,098 tests, replaced by 3.0), categories of
older Unicode versions (1,580), XSD 1.0 as a mode, EBCDIC, and languages without a reader.
