# Conformance

Pegnix does **not** claim XPath 3.1 conformance. This file records what is
implemented, how it is tested, and the measured QT3 results.

## QT3 results (XPath 3.1 applicable tests)

Run on 2026-12-15 against a shallow clone of `w3c/qt3tests` (master) with
`cargo run --release -p qt3-runner`:

| Status | Tests |
|---|---|
| Passed | 10,227 |
| Failed | 135 |
| Unsupported (feature not implemented, `PGNX0002`, or unsupported environment) | 11,639 |
| Not applicable (XQuery-only, optional features, other spec versions) | 9,820 |
| **Total in catalog** | **31,821** |

Pass rate over applicable tests (pass + fail + unsupported): 46.5%.
All 135 failures use the optional UCA collation family
(`http://www.w3.org/2013/collation/UCA`), which Pegnix rejects with FOCH0002.

Runner caveats: `assert-xml` is checked with `fn:deep-equal` after dropping
whitespace-only text, plus an exact comparison of comments and processing
instructions (namespace declarations and prefixes are not compared);
`serialization-matches` and serialization assertions are reported as
unsupported. Any outcome raising `PGNX0002` is counted as unsupported, never
as pass or fail.

## Coverage matrix

| Spec section | Feature | Status | Tests | Known limitations |
|---|---|---|---|---|
| XPath §2.1 | Static/dynamic context | Partial | xpath tests | No context item static type; no available documents |
| XPath §2.4.3 | Effective boolean value | Done | xdm, xpath | — |
| XPath §2.5.4 | Sequence types | Partial | xpath, integration | function/map/array types unsupported |
| XPath §3.1 | Primary expressions, literals, variables, calls | Done (static calls) | xpath | Named function refs, inline functions, placeholders unsupported |
| XPath §3.2 | Postfix: predicates | Done | xpath, integration | Dynamic calls, lookups unsupported |
| XPath §3.3 | Paths, steps, all axes, node tests | Done | integration | Namespace axis unsupported (XPST0010), as allowed |
| XPath §3.4 | Sequence, range, union/intersect/except | Done | xpath, integration | Ranges are lazy only when counted, sliced, iterated by `for` or compared; elsewhere materialized (limit) |
| XPath §3.5 | Arithmetic | Numeric only | xdm, xpath | Date/duration arithmetic missing |
| XPath §3.6 | String concatenation | Done | xpath | — |
| XPath §3.7 | Value/general/node comparisons | Done (implemented types) | xpath | — |
| XPath §3.8 | Logical expressions | Done | xpath | — |
| XPath §3.10–3.12 | for, let, map (!), some/every | Done | xpath | — |
| XPath §3.13 | if | Done | xpath | — |
| XPath §3.14 | instance of, cast, castable, treat | Done (implemented types) | xpath | Unions other than `xs:numeric`/`xs:error` |
| XPath §3.11 | Maps and arrays | Not started | — | M5 |
| XPath §3.16 | Arrow operator | Static names only | xpath | Dynamic specifiers |
| XDM | Nodes, identity, order, string/typed values, base URIs (`xml:base`) | Done | xdm, integration | Untyped only (not schema-aware) |
| XDM | Atomic types | Partial | xdm | string family, boolean, decimal, integer family, float, double, anyURI, QName, untypedAtomic. No date/time/duration/binary |
| F&O §4 | Numeric functions, math: | Done | functions | — |
| F&O §5 | String functions | Partial | functions | No regex functions, normalize-unicode, encode-for-uri |
| F&O §5.3 | Collations | Codepoint + HTML ASCII case-insensitive | QT3 | UCA collations unsupported (FOCH0002) |
| F&O §7 | Boolean functions | Done | functions | — |
| F&O §10 | QName functions | Done | functions | — |
| F&O §6 | `resolve-uri` | Done | functions | Other URI functions missing |
| F&O §13 | Node functions | Partial | integration | `path`, `generate-id`, `id`, `idref` missing |
| F&O §14 | Sequence & aggregate functions | Partial | functions | `sort`, HOFs, `doc`, `collection` missing |
| F&O §16 | Context functions | Partial | functions | current-dateTime etc. need date types |
| XML 1.0 | Parsing & well-formedness | Done (non-validating) | xml tests | No parameter entities; external entities/DTD never loaded |
| Namespaces in XML | Namespace constraints | Done | xml tests | — |
| Serialization | XML output | Basic | xml tests | No parameters, no other methods |

## Implementation-defined and implementation-dependent choices

- `xs:integer`: i128 range (±1.7×10^38); overflow raises FOAR0002 (casts: FOCA0003).
- `xs:decimal`: up to 38 significant digits, 36 fractional digits; `div`
  yields ≥18 fractional digits, rounded half-to-even; excess digits on
  casting raise FOCA0006. Decimal literals with excess fractional digits are
  rounded half-to-even; literals whose integer part exceeds the limit raise FOAR0002.
- Double/float formatting: shortest round-trip digits (F&O §19.1.2.2 rules).
- Document order across trees: order of document creation (stable).
- Default collation: Unicode codepoint.
- `fn:trace` output is discarded.
- Statically known namespaces: xml, xs, xsi, fn, math, map, array, err.
- Pegnix error namespace `urn:pegnix:errors`: PGNX0001 limit exceeded,
  PGNX0002 unsupported, PGNX0003 malformed XML, PGNX0004 resource error,
  PGNX0005 invalid API argument.
- Evaluation limits raise `err:XPDY0130` (with a `pgnx:PGNX0001` cause):
  depth 512, sequence length 50,000,000, string length 1 GiB, stack budget 512 KiB.
- Compilation limits raise `pgnx:PGNX0001`: stack budget 512 KiB (configurable
  with `XPathBuilder::stack_budget`), nesting 200 (parser) / 400 (compiler).
  With the default budget, release builds accept about 120 levels of nested
  parentheses or function calls and operator chains of 200+ terms; debug builds
  about 30 and 80. The CLI uses a 64 MiB budget.
- XML limits raise `pgnx:PGNX0001`: depth 4096, 100,000 entity expansions,
  16 MiB expanded text, entity nesting 32.
- Entities referenced but only declarable in an unread external DTD subset
  raise `pgnx:PGNX0002` (not a well-formedness error, XML 1.0 §4.1).
- `Document::from_file` assigns the file's absolute `file:` URI as document URI.

## Decisions requiring verification

- Error code for numeric literals beyond implementation limits (FOAR0002 chosen;
  QT3 accepts FOAR0002 or a rounded value).
- Unprefixed names in casts to `xs:QName` use the default element namespace.
