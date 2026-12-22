# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 15 are done. Version 0.4.0 is prepared; 0.3.0 is published ([releasing.md](releasing.md)). Groups A to L are done, except for
sending the reports of J3.

Version 0.2.0 has streaming in JavaScript (ADR 0032), faster parsing and streaming with a comparison of the speed
([performance.md](performance.md)), and Schematron (ADR 0033), which passes the rules of EN 16931. After the first
report of a user it also has functions that each evaluation answers itself, a clock that can be absent, blocked functions, an analysis of
expressions, features for the languages, stable numbers of steps, and tests on `wasm32-unknown-unknown` (ADR 0034).

In version 0.3.0, stylesheets, queries, Schematron and JavaScript have functions of the host (ADR 0035). Stylesheets are 1.3 to 2.7 times
as fast ([performance.md](performance.md)), with results that are written without a tree (`Transformation::text_results`) and short ways
for small expressions and patterns. Seven kinds of expressions, and many rules for the same name, no longer take time with the square of the
input (ADR 0029). Rows of operators have any length, and errors tell which limit was exceeded (`Error::limit_kind`).

In version 0.4.0: validation against XML Schema and Schematron in one call (`Validator`), violations while a document is read
(`Schema::assess_reader`, `validateStream`), phases by condition, profiles, and lists of nodes by name (ADR 0029). A
prototype showed that compiling expressions to closures gains nothing, but handling single values without sequences does (ADR 0036). `nimloth lsp` brings all errors at once to editors (ADR 0037).

For version 0.5.0, because it changes numbers of steps: predicates that can only be nodes, such as `b[following-sibling::b]`, need their first
node only (`apply_predicate` in `eval/path.rs` and `visit_filtered` in `eval/stream.rs` of nimloth-xpath; `ebv` does this for conditions), and
for this question `suitable_steps` could permit steps in all directions, as in `[../b]`.

Also open: accumulators whose value is a growing sequence copy it for each node, as the values before and after nodes are kept
(`run/accumulate.rs`, `run/stream.rs` of nimloth-xslt).

Possible later, none of it decided: more expressions with single values, rules of the form `*[ends-with(name(), ...)]` without trying
every element; in editors, all uses of a name and renaming, proposals from the schema of a document, and more than the first error of queries
and schemas.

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
(tables of Unicode 18.0),
C2 (German, French, Spanish and Italian names and number words) and C3 (orders of
languages and `reorder` in collations), both from CLDR 49.

### D. Optional features

All done: D1 (calendars), D2 (namespace axis), D3 (XML 1.1), D4 (validation
against DTDs, ADR 0020), D5 (`FULLY-NORMALIZED`) and D6 (measured: sequences stay
vectors, but the first items are computed without the rest, ADR 0021).

### E. Stays as it is

Streaming and static typing were here; they are now in L.

- By default, references to undeclared entities stay an error and `disable-output-escaping` has no
  effect: both would change documents without anybody noticing. The host can choose.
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
repository. Sizes: S, M, L, XL. Order: K, then a decision about L.

### G. Run what is left out without need

All done: G1 (QT3 tests for `infoset-dtd` and years before year 1: 29 and 34 more
passes), G2 (`xslt-runner -- --streaming` runs only the tests for streaming, also in the
weekly workflow) and G3 (36 failures there; all are explained in
`tools/xslt-runner/src/streaming.txt`, none is a mistake of Nimloth).

### H. XML 1.1 in values and queries

All done: H1 and H2 (the host chooses the version of XML for expressions, ADR 0026). The 33
QT3 tests that need XML 1.1 pass: 15 for XPath, all for XQuery.

### I. Small gaps

All done: I1 (`disable-output-escaping` on request), I2 (documents without the entities that are
not known), I3 (ideographic numbers), I4 (default language, package versions and version of HTML by
choice of the host), I5 (smaller frames, and calls at the end of functions and templates that
take no stack), I6 (case mappings of Unicode 18.0) and I7 (XInclude 1.1, ADR 0027).

### J. Review of explained failures

- J1, done: readers who did not know the first answers read the 66 reasons of XSLT and 50 of
  XML Schema once more. Two were mistakes of Nimloth and are corrected: the code of items that no
  result can have (`SENR0001`), and unknown instructions without a fallback, which are static errors.
  Two were choices of the host that now exist or that the runner did not use. The others
  stay, some with a more exact reason.
- J2, done: `SchemaBuilder::allow_undeclared` for the 195 schemas of XSD 1.0.
- J3: the reports to the W3C are written, see [suite-reports.md](suite-reports.md). Sending
  them needs the approval of the maintainer, as it is public.

### K. Beyond the suites

All done:

- K1: every error code of XPath, XQuery, F&O, Serialization and XSLT is raised and has a test in this
  repository, or a reason why it is never raised (`tests/integration/tests/error_codes_listed.rs`).
- K2: tables with about 170 examples for the rules of XSLT 3.0 and 220 for those of XQuery 3.1
  (`tests/rules.rs` of both crates).
- K3: large inputs. Matching characters with classes was not the reason for the 3 seconds, but
  `$all[not(. = $some)]`. Such comparisons, joins, recursion with `tail`, arrays that grow,
  counting siblings and positions in patterns no longer grow with the square of the input (ADR 0028 and
  0029); `tests/large.rs` of both crates limits their steps. What still goes through the
  sequence for every call is listed in ADR 0029.

### L. Large optional features (need a decision)

| | Item | Gain | Size |
|---|---|---|---|
| L1 | Done: streamability analysis (XSLT §19) on request, `XTSE3430` for what is not streamable (ADR 0030) | 151 of 152 tests; needed for L2 | L |
| L2 | Done: documents are processed while they are read, and results written while they are made (ADR 0031). | 9 MB for a document of 697 MB, 20 MB with `xsl:fork`; 2,867 of the 2,900 streaming tests, the others explained | XL |
| L3 | Not planned (decision of the maintainer, 2026-12-16): Static Typing Feature for XPath and XQuery | 46 and 75 tests; hardly used in practice | XL |
| L4 | Done: validation of documents while they are streamed (`validation` and `type` of `xsl:source-document` and `xsl:merge-source`). With the check of L1, `supports-streaming` is `yes` | 10 MB for a validated document of 249 MB; `xsd-runner -- --streaming` finds no difference for 26,000 documents | L |
| L5 | Done: results of any size for all methods, with indentation, a document type declaration and item separators; maps and arrays for JSON are written while they are made | 9 MB for a document of 249 MB with `html`, `json`, `adaptive` and indentation | L |
| L6 | Done: branches of `xsl:fork` and entries of maps share one pass through a document (ADR 0031) | Three branches take half of the time, and 9 MB instead of 2.3 GB for standard input | L |

Also not planned: XSLT 2.0 as a version of its own (1,098 tests, replaced by 3.0), categories of
older Unicode versions (1,580), XSD 1.0 as a mode, EBCDIC, and languages without a reader.
