# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 9 are done. The next large step is a language project (XSLT
or XQuery), which the maintainer has to start. The queue below improves what
exists.

## Plan for the known limitations

Every limitation in the tables of [CONFORMANCE.md](../CONFORMANCE.md) is in one
of the groups below. Within a group, the order is the suggested one. An item is
done when it has tests as AGENTS.md asks for, the suites show no new failures,
and its limitation is gone from CONFORMANCE.md.

### A. Deviations from a specification (first)

| # | Limitation | What to do | Where |
|---|---|---|---|
| A1 | XHTML output for `html-version` 5.0 keeps prefixes. Serialization 3.1 §6 requires prefix normalization, so the output is wrong without a message | Elements in the XHTML, SVG and MathML namespaces lose their prefix and get a default namespace declaration; other declarations of these namespaces go, unless an attribute needs them. Check whether `html` needs the same | `pegnix-xml/src/output.rs` |
| A2 | `cos-ct-extends.1.5` is only checked through its consequences | Check the constraint itself, or show that the consequences cover it and drop the remark | `pegnix-xsd/src/build/` |
| A3 | A defaulted `xs:QName` or `xs:NOTATION` attribute with an unbound prefix raises `PGNX0002` | Find out what Structures §3.4.5.1 asks for, then add the namespace binding or keep the error as a documented choice | `pegnix-xsd/src/validate.rs` |

### B. Gaps for users, no new data needed

| # | Limitation | What to do |
|---|---|---|
| B1 | Parsing, compiling and loading schemas have fixed limits, but no step limit and no cancellation | Pass a `WorkBudget` to them (extends ADR 0014) |
| B2 | Serialized output is only a string; `byte-order-mark` is ignored | A function of the facade that returns bytes in the requested encoding, with the byte order mark, and an option of the CLI |
| B3 | `fn:trace` output is discarded | A callback of the host; the CLI writes to standard error |
| B4 | Annotations of schemas are not available to the host | Give them to `Schema` with the component they belong to |
| B5 | No static type for the context item | Let the host declare it; path errors are then found when compiling |
| B6 | `liberal` in `parse-json` changes nothing (allowed) | Accept comments, trailing commas, unquoted keys and single quotes |
| B7 | `xsi:schemaLocation` is never followed (allowed) | An option that loads these documents through a resolver of the host; off by default |

### C. Needs data files from the maintainer

Nothing may be downloaded without approval. The generators exist or extend
`tools/unicode-gen`; new data needs an entry in THIRD-PARTY.md.

| # | Limitation | Data |
|---|---|---|
| C1 | Unicode 15.0 for categories, blocks and normalization, but 18.0 for collation | Unicode Character Database 18.0 (`UCD.zip`); the generator must read its format |
| C2 | Names of months and days, ordinals and number words only in English | CLDR; start with German, French, Spanish and Italian. Number words need rules, not only names |
| C3 | No tailorings of collations for languages; no `reorder` | CLDR collation rules; `reorder` needs only the scripts from C1 |

### D. Optional features, when someone needs them

| # | Limitation | Remark |
|---|---|---|
| D1 | Other calendars than the Gregorian | `OS` (Julian) and `BE` (Buddhist) are simple calculations; the others are rarely asked for |
| D2 | Namespace axis | Deprecated; the one QT3 test that is unsupported |
| D3 | XML 1.1 | 4 tests of the XSD suite, and the tests of the XML suite for it |
| D4 | Validation against DTDs | Large: content models, attribute types and all validity constraints. XML Schema covers the need |
| D5 | `FULLY-NORMALIZED` | Follows from the tables of normalization |
| D6 | Ranges and sequences are only evaluated lazily in some places | Only if measurements justify it |

### E. Stays as it is

- `fn:transform` and `fn:load-xquery-module` come with an XSLT or XQuery
  processor, which are projects of their own.
- Resources, external entities and environment variables need the consent of
  the host (docs/security.md).
- Assertions see only built-in types and no other documents, as XSD 1.1 says.
- Typed trees come from validation, and `xs:NOTATION` is abstract: both are
  rules of the specifications.
- `validate=true` in `json-to-xml` needs a schema, as F&O says.

### Suggested order

1. A1, A2, A3: correctness first.
2. B1, B2, B3: what programs that use Pegnix are most likely to miss.
3. C1, as soon as the data is there; then C2 and C3.
4. B4 to B7 and group D on demand.
