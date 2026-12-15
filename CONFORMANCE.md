# Conformance

Pegnix does **not** claim XPath 3.1 conformance. This file records what is
implemented, how it is tested, and the measured QT3 results.

## QT3 results (XPath 3.1 applicable tests)

Run on 2026-12-15 against a shallow clone of `w3c/qt3tests` (master) with
`cargo run --release -p qt3-runner`:

| Status | Tests |
|---|---|
| Passed | 21,860 |
| Failed | 0 |
| Unsupported (feature not implemented, `PGNX0002`, or unsupported environment) | 151 |
| Not applicable (XQuery-only, optional features, other spec versions) | 9,810 |
| **Total in catalog** | **31,821** |

Pass rate over applicable tests (pass + fail + unsupported): 99.3%.

The unsupported tests: 142 need schema-aware processing (`<schema>`
environments; XML Schema is a future milestone), 8 format dates in IANA time
zones (`America/New_York`, `Europe/Paris`; Pegnix has no time zone database
and raises `PGNX0002`), 1 needs external parsed entities, which Pegnix never
loads.

UCA collation tests pass through the fallback collation that F&O 3.1
§5.3.4 permits (see "Collations" below), not through an exact DUCET
implementation.

An `any-of` assertion whose alternatives fail except for ones that cannot be
evaluated (because they use unsupported features) counts as unsupported.

Runner notes: the default static base URI is the test set file; environment
`<resource>`, `<source uri>` and `<collection>` elements become `Resources`
(with file access); `<collation>` declares collation URIs (QT3's
`caseblind` maps to the UCA fallback at secondary strength). `assert-xml`
is checked with `fn:deep-equal` after dropping whitespace-only text, plus an
exact comparison of comments, processing instructions and (unless
`ignore-prefixes` is set) element and attribute prefixes; namespace
declarations themselves are not compared. `serialization-matches`,
`assert-serialization` and `assert-serialization-error` serialize the result
with `fn:serialize` and default parameters; the runner declares the
`serialization` feature. Any
outcome raising `PGNX0002` is counted as unsupported, never as pass or fail.

## Coverage matrix

| Spec section | Feature | Status | Tests | Known limitations |
|---|---|---|---|---|
| XPath §2.1 | Static/dynamic context incl. default collation, decimal formats, available documents/collections (via `Resources`) | Done | xpath tests | No context item static type |
| XPath §2.4.3 | Effective boolean value | Done | xdm, xpath | — |
| XPath §2.5.4 | Sequence types, including function, map and array tests and subtyping | Done | xpath, function_items | — |
| XPath §3.1 | Primary expressions, literals, variables, static and dynamic calls, named function references, inline functions with closures, partial application | Done | xpath, function_items | — |
| XPath §3.1.5.3 | Function coercion | Done | function_items | — |
| XPath §3.2 | Postfix: predicates, dynamic calls, lookups | Done | xpath, function_items | — |
| XPath §3.3 | Paths, steps, all axes, node tests | Done | integration | Namespace axis unsupported (XPST0010), as allowed |
| XPath §3.4 | Sequence, range, union/intersect/except | Done | xpath, integration | Ranges are lazy only when counted, sliced, iterated by `for` or compared; elsewhere materialized (limit) |
| XPath §3.5 | Arithmetic | Done (numeric, duration, date/time) | xdm, xpath | — |
| XPath §3.6 | String concatenation | Done | xpath | — |
| XPath §3.7 | Value/general/node comparisons | Done (implemented types) | xpath | — |
| XPath §3.8 | Logical expressions | Done | xpath | — |
| XPath §3.10–3.12 | for, let, map (!), some/every | Done | xpath | — |
| XPath §3.13 | if | Done | xpath | — |
| XPath §3.14 | instance of, cast, castable, treat | Done | xpath | User-defined (schema) types n/a |
| XPath §3.11 | Maps and arrays, lookup and unary lookup | Done | function_items | — |
| XPath §3.16 | Arrow operator (static and dynamic specifiers) | Done | xpath, function_items | — |
| F&O §16.2, §16.3, §17 | Higher-order functions, `map:` and `array:` functions, `fn:sort`, `fn:apply`, `random-number-generator` | Done | function_items, misc_functions | — |
| XDM | Nodes, identity, order, string/typed values, base URIs (`xml:base`) | Done | xdm, integration | Untyped only (not schema-aware) |
| XDM | Atomic types | Done | xdm, datetime | All XSD 1.1 built-in primitive and derived atomic types; list types in casts; NOTATION abstract |
| F&O §8, §9 | Durations, dates and times: comparison, arithmetic, components, timezone adjustment, `dateTime`, `parse-ietf-date`, current date/time, `format-date`/`-time`/`-dateTime` | Done | datetime, formatting | English names only (other languages output `[Language: en]`); Gregorian calendar only (`[Calendar: AD]`); IANA place names raise PGNX0002 |
| F&O §19 | Casting table | Done | xdm, xpath | — |
| F&O §4 | Numeric functions, math: | Done | functions | — |
| F&O §5 | String functions, regular expressions (`matches`, `replace`, `tokenize`, `analyze-string`), `normalize-unicode` (NFC, NFD, NFKC, NFKD), `contains-token` | Done | functions, regex | `FULLY-NORMALIZED` raises FOCH0003; Unicode 15.0 tables |
| F&O §5.3 | Collations: codepoint, HTML ASCII case-insensitive, UCA URIs, `collation-key`, default and host-declared collations | Done (UCA via fallback) | misc_functions, QT3 | UCA is a decomposition-based fallback, not the DUCET; `fallback=no` raises FOCH0002 |
| F&O §7 | Boolean functions | Done | functions | — |
| F&O §10 | QName functions | Done | functions | — |
| F&O §6 | `resolve-uri`, `encode-for-uri`, `iri-to-uri`, `escape-html-uri` | Done | functions, misc_functions | — |
| F&O §13 | Node functions incl. `path`, `generate-id`, `id`, `idref`, `element-with-id`, `nilled` | Done | integration, misc_functions | IDs from `xml:id` and DTD `ID`/`IDREF(S)` declarations (no schema types) |
| F&O §14 | Sequence and aggregate functions, `doc`, `doc-available`, `collection`, `uri-collection`, `unparsed-text` family, `parse-xml`, `parse-xml-fragment`, `serialize` | Done | functions, resources, serialize | Resources are opt-in (`Resources`); external entities never loaded |
| F&O §16 | Context functions incl. environment variables and `default-language` | Done | functions, resources | Environment variables only when the host exposes them |
| XML 1.0 | Parsing & well-formedness | Done (non-validating) | xml tests | No parameter entities; external entities/DTD never loaded |
| Namespaces in XML | Namespace constraints | Done | xml tests | — |
| F&O §4.6, §4.7 | `format-integer`, `format-number`, decimal formats | Done | formatting | English words and ordinals only |
| F&O §17.5 | `parse-json`, `json-doc`, `json-to-xml`, `xml-to-json` | Done | json | `liberal` accepts strict JSON only; `validate=true` raises FOJS0004 (not schema-aware) |
| F&O §17.6 | `load-xquery-module`, `transform` | Not available | misc_functions | Raise FOQM0006 / FOXT0004 (no XQuery or XSLT processor) |
| Serialization 3.1 | `xml`, `xhtml`, `html`, `text`, `json`, `adaptive` methods; indent, character maps, CDATA sections, doctype, XML declaration, encodings UTF-8/16, ISO-8859-1, US-ASCII | Done | serialize | Output is a string (byte-order-mark ignored); XHTML namespace-prefix normalization for version 5.0 not applied |

## Static analysis

Pegnix does not implement the optional Static Typing Feature (QT3 tests that
depend on `staticTyping` are not applicable). It does infer a static type for
every subexpression and, as permitted by XPath 3.1 §2.3.1, reports a type
error (`XPTY0004`, `XPTY0019`, `XPTY0020`) during static analysis when an
expression, if evaluated, would *necessarily* raise it — even when that
subexpression might not be evaluated (for example in one branch of an `if`).
The check applies the runtime operation to sample values of the exactly
known operand types, so it never reports an error the runtime would not.
Dynamic errors (such as division by zero) are never raised statically.

## Implementation-defined and implementation-dependent choices

- `xs:integer`: arbitrary precision up to 2^20 bits (about 315,000 decimal
  digits); beyond that FOAR0002 (arithmetic) or FOCA0003 (casts).
- `xs:decimal`: arbitrary precision (same limit); `+`, `-`, `*` are exact;
  `div` yields `max(18, operand scales)` fractional digits, rounded half-to-even.
- Date/time: years up to ±200,000,000,000 (FODT0001 beyond); fractional
  seconds of arbitrary precision; `current-dateTime()` has millisecond precision.
- Durations: months fit in i64 and whole seconds below 2^63 (FODT0002 beyond).
- Map entries are kept in insertion order (`map:keys`, `?*` and adaptive
  serialization are deterministic).
- Casting `xs:float`/`xs:double` to `xs:decimal` yields the exact value of
  the binary number (unlimited decimal precision), consistent with
  `op:same-key`, which compares numeric keys by mathematical value.
- Implicit timezone: UTC unless set by the host (`DynamicContext::set_implicit_timezone`).
- Duration × / ÷ number: the number (an xs:double) is converted exactly via its
  shortest decimal representation; yearMonthDuration results round half up to whole months.
- Double/float formatting: shortest round-trip digits (F&O §19.1.2.2 rules).
- Document order across trees: order of document creation (stable).
- Default collation: Unicode codepoint (hosts may set another one).
- Collations: UCA URIs use the fallback collation described in
  docs/decisions/0011 (decomposition-based, levels 1–5).
- Unicode data: version 15.0.0 tables (categories, blocks, decompositions);
  case mappings from the Rust standard library.
- Regular expressions: step budget of 200 million for expressions with
  back-references (XPDY0130 beyond); nesting depth 200.
- `random-number-generator`: SplitMix64 seeded from the seed's type and
  value; without a seed, from the (stable) current dateTime.
- `generate-id`: `d<tree>n<index>`.
- `format-*`: English; ordinals and words as in "twenty-first"; unknown
  numbering sequences fall back to decimal digits.
- `parse-json` numbers become `xs:double`; `liberal=true` changes nothing.
- The formatting, regex, JSON, resource and serialization rules were
  checked against the W3C texts (F&O 3.1 and Serialization 3.1), not only QT3.
- `serialize`: `omit-xml-declaration` defaults to `yes`; output beyond the
  string length limit raises XPDY0130.
- Resources (doc, unparsed-text, collections, environment variables) are
  available only when the host registers them or enables file access; the
  CLI enables file access and exposes the process environment.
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
