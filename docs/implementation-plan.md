# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 12 are done. Publishing crates and the JavaScript package needs a
decision of the maintainer. The queue below improves what exists.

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

- References to undeclared entities raise an error without validation, as Pegnix
  never drops them silently (ADR 0015).
- Case mappings have the Unicode version of the Rust standard library.
- Languages are added on demand; others use English and say so.
- EBCDIC and other encodings that hardly any document has are not read.
- Output has the encodings that every XML processor can read, and ISO-8859-1.
- Defaulted QNames without a namespace cannot be written where the document has a
  default namespace, as `xmlns=""` would change the names around them.
- The Static Typing Feature is optional, and limits protect the host.
- `fn:transform` and `fn:load-xquery-module` need the consent of the host, as they
  run other programs.
- XSLT: streaming is optional, and needs an analysis of streamability (§19) and a
  second way to execute every instruction. `disable-output-escaping` is deprecated
  and optional; it is ignored.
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
