# Conformance

Pegnix does **not** claim XPath 3.1 conformance. This file records what is
implemented, how it is tested, and the measured QT3 results.

## QT3 results (XPath 3.1 applicable tests)

Run on 2026-12-15 against a shallow clone of `w3c/qt3tests` (master) with
`cargo run --release -p qt3-runner`:

| Status | Tests |
|---|---|
| Passed | 17,714 |
| Failed | 138 |
| Unsupported (feature not implemented, `PGNX0002`, or unsupported environment) | 4,149 |
| Not applicable (XQuery-only, optional features, other spec versions) | 9,820 |
| **Total in catalog** | **31,821** |

Pass rate over applicable tests (pass + fail + unsupported): 80.5%.
All 138 failures use the optional UCA collation family
(`http://www.w3.org/2013/collation/UCA`), which Pegnix rejects with FOCH0002.

An `any-of` assertion whose alternatives fail except for ones that cannot be
evaluated (because they use unsupported features) counts as unsupported.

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
| F&O §16.2, §17 | Higher-order functions, `map:` and `array:` functions, `fn:sort`, `fn:apply` | Done | function_items | `random-number-generator` missing |
| XDM | Nodes, identity, order, string/typed values, base URIs (`xml:base`) | Done | xdm, integration | Untyped only (not schema-aware) |
| XDM | Atomic types | Done | xdm, datetime | All XSD 1.1 built-in primitive and derived atomic types; list types in casts; NOTATION abstract |
| F&O §8, §9 | Durations, dates and times: comparison, arithmetic, components, timezone adjustment, `dateTime`, `parse-ietf-date`, current date/time | Done | datetime | `format-date`/`-time`/`-dateTime` missing (picture strings) |
| F&O §19 | Casting table | Done | xdm, xpath | — |
| F&O §4 | Numeric functions, math: | Done | functions | — |
| F&O §5 | String functions | Partial | functions | No regex functions, normalize-unicode, encode-for-uri |
| F&O §5.3 | Collations | Codepoint + HTML ASCII case-insensitive | QT3 | UCA collations unsupported (FOCH0002) |
| F&O §7 | Boolean functions | Done | functions | — |
| F&O §10 | QName functions | Done | functions | — |
| F&O §6 | `resolve-uri` | Done | functions | Other URI functions missing |
| F&O §13 | Node functions | Partial | integration | `path`, `generate-id`, `id`, `idref` missing |
| F&O §14 | Sequence & aggregate functions | Partial | functions | `sort`, HOFs, `doc`, `collection` missing |
| F&O §16 | Context functions | Done except `available-environment-variables`, `environment-variable`, `default-language` | functions | — |
| XML 1.0 | Parsing & well-formedness | Done (non-validating) | xml tests | No parameter entities; external entities/DTD never loaded |
| Namespaces in XML | Namespace constraints | Done | xml tests | — |
| Serialization | XML output | Basic | xml tests | No parameters, no other methods |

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
