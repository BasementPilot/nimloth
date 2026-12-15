# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 9 are done. The next large step is a language project (XSLT
or XQuery), which the maintainer has to start. The queue below improves what
exists.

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
- Output has the encodings that every XML processor can read, and ISO-8859-1.
- The Static Typing Feature is optional, and limits protect the host.
- `fn:transform` and `fn:load-xquery-module` come with an XSLT or XQuery
  processor, which are projects of their own.
- Resources, external entities and environment variables need the consent of
  the host (docs/security.md).
- Assertions see only built-in types and no other documents, as XSD 1.1 says.
- Typed trees come from validation, and `xs:NOTATION` is abstract: both are
  rules of the specifications.
- `validate=true` in `json-to-xml` needs a schema, as F&O says.

### F. Gaps that remain

| # | Limitation | Remark |
|---|---|---|
| F1 | A parameter entity with the end of a declaration and more text after it raises `PGNX0002` | The parser expands a declaration before it reads it; the rest of the entity has to be read afterwards. Documents like that are not valid |
| F2 | Documents in Shift_JIS, EUC-JP, GB18030 and the like | Needs large tables, and so data files from the maintainer. All encodings with one byte for a character are done |
| F3 | Other languages in `format-*` | With the CLDR files in `target/` and `tools/unicode-gen`. The maintainer chooses the languages |
| F4 | Defaulted QNames whose prefix means something else in the document | XSD 1.1 does not say what to do. Another prefix could be chosen for the value |
| F5 | Identity constraints and assertions only for documents that are valid otherwise | Could list more violations at once; the verdict does not change |

### Suggested order

F2 and F5 first, then F1. F3 and F4 need a decision of the maintainer.
