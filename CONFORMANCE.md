# Conformance

Nimloth does **not** claim conformance with any specification. This file records
what is implemented, how it is tested, and the measured results.

## QT3 results (XPath 3.1 and XQuery 3.1)

Run on 2026-12-28 against a shallow clone of `w3c/qt3tests` (master) with
`cargo run --release -p qt3-runner`, and for XQuery with `-- --xquery`:

| Status | XPath | XQuery |
|---|---|---|
| Passed | 22,382 | 31,402 |
| Failed | 0 | 0 |
| Unsupported (feature not implemented, `NMLT0002`, or unsupported environment) | 0 | 0 |
| Not applicable (other language, optional features, other spec versions) | 9,439 | 419 |
| **Total in catalog** | **31,821** | **31,821** |

Pass rate over applicable tests (pass + fail + unsupported): 100.0 % for both.

Of the 419 tests that do not apply to XQuery, most are for earlier versions of XQuery or
for XPath, 75 for the Static Typing Feature, and 37 for XSD 1.0 as the only version. The
33 tests that only apply to XML 1.1 run with that version as an option (ADR 0026). Others require that a feature is absent which Nimloth has. The report of the
runner lists all reasons.

The runner lets documents load external entities and DTDs from the suite's
directory.

Tests that depend on a schema feature (`schemaImport`, `schemaValidation`,
`schemaAware`, `typedData`) run with the schemas and the typed documents of
their environment; tests that require such a feature to be *absent* run
without one, because using a schema is the host's choice for each expression.
One QT3 schema (`substitution.xsd`) is marked as valid for XSD 1.0 only and is
treated that way: XSD 1.1 rejects it (e-props-correct.4).

UCA collations follow the Unicode Collation Algorithm with the default table
of version 18.0 and the rules of the Unicode CLDR 49 for languages (see "Collations" below).

An `any-of` assertion whose alternatives fail except for ones that cannot be
evaluated (because they use unsupported features) counts as unsupported.

Runner notes: the default static base URI is the test set file; environment
`<resource>`, `<source uri>` and `<collection>` elements become `Resources`
(with file access); `<collation>` declares collation URIs (QT3's
`caseblind` maps to a UCA collation at secondary strength). `assert-xml`
is checked with `fn:deep-equal` after dropping whitespace-only text, plus an
exact comparison of comments, processing instructions and (unless
`ignore-prefixes` is set) element and attribute prefixes; namespace
declarations themselves are not compared. `serialization-matches`,
`assert-serialization` and `assert-serialization-error` serialize the result
with `fn:serialize` and default parameters; the runner declares the
`serialization` feature. Any
outcome raising `NMLT0002` is counted as unsupported, never as pass or fail.

## Coverage matrix

Notes say how something works. What is missing is in "Known limitations" below.

| Spec section | Feature | Status | Tests | Notes |
|---|---|---|---|---|
| XPath §2.1 | Static/dynamic context incl. default collation, decimal formats, available documents/collections (via `Resources`) | Done | xpath, static_typing | The host can declare the type of the context item; only errors that every item of the type leads to are static |
| XPath §2.4.3 | Effective boolean value | Done | xdm, xpath | — |
| XPath §2.5.4 | Sequence types, including function, map and array tests and subtyping | Done | xpath, function_items | — |
| XPath §3.1 | Primary expressions, literals, variables, static and dynamic calls, named function references, inline functions with closures, partial application | Done | xpath, function_items | — |
| XPath §3.1.5.3 | Function coercion | Done | function_items | — |
| XPath §3.2 | Postfix: predicates, dynamic calls, lookups | Done | xpath, function_items | — |
| XPath §3.3 | Paths, steps, all axes, node tests | Done | integration | — |
| XPath §3.4 | Sequence, range, union/intersect/except | Done | xpath, integration | Ranges are not built when they are counted, sliced, compared, filtered or iterated, or when the first items are enough (ADR 0021); as variables and arguments they are, up to the limit for sequences |
| XPath §3.5 | Arithmetic | Done (numeric, duration, date/time) | xdm, xpath | — |
| XPath §3.6 | String concatenation | Done | xpath | — |
| XPath §3.7 | Value/general/node comparisons | Done (implemented types) | xpath | — |
| XPath §3.8 | Logical expressions | Done | xpath | — |
| XPath §3.10–3.12 | for, let, map (!), some/every | Done | xpath | — |
| XPath §3.13 | if | Done | xpath | — |
| XPath §3.14 | instance of, cast, castable, treat, `schema-element`, `schema-attribute`, user-defined types | Done | xpath, schemas | — |
| XPath §3.11 | Maps and arrays, lookup and unary lookup | Done | function_items | — |
| XPath §3.16 | Arrow operator (static and dynamic specifiers) | Done | xpath, function_items | — |
| F&O §16.2, §16.3, §17 | Higher-order functions, `map:` and `array:` functions, `fn:sort`, `fn:apply`, `random-number-generator` | Done | function_items, misc_functions | — |
| XDM | Nodes, identity, order, string/typed values, base URIs (`xml:base`) | Done | xdm, integration, schemas | Typed trees come from validation; untyped otherwise |
| XDM | Atomic types | Done | xdm, datetime | All XSD 1.1 built-in primitive and derived atomic types; list types in casts; NOTATION abstract |
| F&O §8, §9 | Durations, dates and times: comparison, arithmetic, components, timezone adjustment, `dateTime`, `parse-ietf-date`, current date/time, `format-date`/`-time`/`-dateTime` | Done | datetime, formatting | Names in Danish, Dutch, English, French, German, Italian, Norwegian (Bokmål and Nynorsk), Polish, Portuguese (Brazil and Portugal), Spanish and Swedish (other languages output `[Language: en]`); calendars `AD`, `ISO`, `CE`, `OS`, `AH`, `AM`, `BE`, `EE`, `JE`, `SE`, `SH` (others output `[Calendar: AD]`); `$place`: IANA time zones (2026f) and countries |
| F&O §19 | Casting table | Done | xdm, xpath | — |
| F&O §4 | Numeric functions, math: | Done | functions | — |
| F&O §5 | String functions, regular expressions (`matches`, `replace`, `tokenize`, `analyze-string`), `normalize-unicode` (NFC, NFD, NFKC, NFKD, FULLY-NORMALIZED), `contains-token` | Done | functions, regex | Unicode 18.0 tables. |
| F&O §5.3 | Collations: codepoint, HTML ASCII case-insensitive, UCA URIs, `collation-key`, default and host-declared collations | Done | misc_functions, collation, QT3 | UCA with the rules of the Unicode CLDR 49 for languages |
| F&O §7 | Boolean functions | Done | functions | — |
| F&O §10 | QName functions | Done | functions | — |
| F&O §6 | `resolve-uri`, `encode-for-uri`, `iri-to-uri`, `escape-html-uri` | Done | functions, misc_functions | — |
| F&O §13 | Node functions incl. `path`, `generate-id`, `id`, `idref`, `element-with-id`, `nilled` | Done | integration, misc_functions | IDs from `xml:id`, DTD `ID`/`IDREF(S)` declarations and schema types |
| F&O §14 | Sequence and aggregate functions, `doc`, `doc-available`, `collection`, `uri-collection`, `unparsed-text` family, `parse-xml`, `parse-xml-fragment`, `serialize` | Done | functions, resources, serialize | Resources are opt-in (`Resources`), external entities separately |
| F&O §16 | Context functions incl. environment variables and `default-language` | Done | functions, resources | Environment variables only when the host exposes them |
| XML 1.0, XML 1.1 | Parsing & well-formedness, validity | Done | xml, validity tests | External entities, DTDs and parameter entities are read through a `ResourceResolver` (none by default). Validation against DTDs on request (`Document::validate_dtd`, ADR 0020). W3C XML test suite: see below |
| Namespaces in XML | Namespace constraints | Done | xml tests | — |
| F&O §4.6, §4.7 | `format-integer`, `format-number`, decimal formats | Done | formatting | Words and ordinals in the same languages as dates |
| F&O §17.5 | `parse-json`, `json-doc`, `json-to-xml`, `xml-to-json` | Done | json | `liberal` also accepts comments, a comma after the last member, strings in single quotes and keys without quotes; `validate=true` needs a schema in the static context (FOJS0004 otherwise) |
| F&O §16.3 | `transform` | Done | transform_function | When the host sets a transformer (`Resources::set_transformer`); `FOXT0004` otherwise. The command line tool does |
| F&O §16.3 | `load-xquery-module` | Done | xquery (integration), QT3 | When the host sets a module loader (`Resources::set_module_loader`); `FOQM0006` otherwise. The command line tool does |
| Serialization 3.1 | `xml`, `xhtml`, `html`, `text`, `json`, `adaptive` methods; indent, character maps, CDATA sections, doctype, XML declaration, encodings UTF-8/16, ISO-8859-1, US-ASCII | Done | serialize | Bytes with `byte-order-mark` from `serialize_to_bytes`; `fn:serialize` gives a string |

## Known limitations

What Nimloth does not do although a specification describes it. The last column is the
entry in [docs/implementation-plan.md](docs/implementation-plan.md).

| Limitation | What happens | Allowed by the specification | Plan |
|---|---|---|---|
| References to undeclared entities, where that is only a validity error, without validation | `NMLT0002` by default, as there is no text to put in place. On request they are left out, and the document says which ones (`ParseOptions::skip_unknown_entities`, ADR 0015) | Only on request: such a document is well-formed (XML 1.0 §4.1) | E |
| Documents in EBCDIC and other rare encodings, such as UTF-7, HZ and EUC-TW | `NMLT0002`; `FOUT1190` for `unparsed-text` | Yes, XML 1.0 §4.3.3 | E |
| Output in other encodings than UTF-8, UTF-16, UTF-32, ISO-8859-1 and US-ASCII | `SESU0007` | Yes, Serialization §5.1.3 | E |
| Names and number words in other languages than Danish, Dutch, English, French, German, Italian, Norwegian (Bokmål and Nynorsk), Polish, Portuguese (Brazil and Portugal), Spanish and Swedish | English, marked with `[Language: en]` in dates | Yes, F&O §4.6.1, §9.8.4 | E |
| A defaulted `xs:QName` or `xs:NOTATION` value that cannot be written in the document: without a namespace where there is a default one, or with a pattern for a prefix that means something else there | `NMLT0002` in validation | Left open by XSD 1.1 | E |
| Streaming in XSLT: what stays in memory | Documents are processed while they are read, also with validation (ADR 0031). In memory are the items of the groups of `group-by` and of instructions where `last()` is used, the results of branches of `xsl:fork` until their turn comes, what such branches need again of input that can be read once only and cannot share (such as an `xsl:fork` within another one), elements whose schema type has assertions, keys and IDs, results with validation or within `xsl:try`, and the keys of maps in JSON. Constructs that are declared to be streamable and are not run in memory, unless the host asks for the error (`StylesheetBuilder::check_streamability`, ADR 0030); only then `system-property('xsl:supports-streaming')` is `yes` | Yes, XSLT §2.12, §19.10 | E |
| Web streams in JavaScript engines without Promise Integration for WebAssembly | `NMLT0002` for `Stylesheet.streamAsync`. `Stylesheet.stream` works in all engines, with sources that do not take their time (ADR 0032) | Yes, XSLT §27.5 | E |
| `disable-output-escaping` | Ignored unless the host allows it (`StylesheetBuilder::allow_unescaped_output`) | Yes, XSLT §26.2 | E |
| Static Typing Feature | Only certain type errors are static | Yes, optional | not planned |
| Limits for depth, length, numbers and work | `XPDY0130`, `NMLT0001`, `FOAR0002` and others | Yes | E |

Apart from the suites, `tests/integration/tests/error_codes_listed.rs` checks that every error code of
the specifications is raised and tested or has a reason, and `tests/rules.rs` of `nimloth-xslt` and
`nimloth-xquery` has examples for their rules.

Besides, 245 tests of the XML Schema suite, 4 of the XML suite and 58 of the
XSLT suite fail for reasons that are explained in their sections.

## XML Schema 1.1

The whole of Structures and Datatypes is implemented except for what is in
"Known limitations" above. Results of the W3C XML Schema test suite
(https://github.com/w3c/xsdtests), run for XSD 1.1 with
`cargo run --release -p xsd-runner` on 2026-12-28:

| | Tests |
|---|---|
| Total | 41,675 |
| Passed | 41,378 |
| Failed | 245 |
| Unsupported | 0 |
| Not applicable (other versions, or no result to compare) | 52 |
| Pass rate of applicable tests | 99.41 % |

All 245 failures are deliberate: the expected result contradicts our reading
of the specification. `tools/xsd-runner/src/deviations.txt` lists every test
with its reason, and the runner fails if another one appears. They still
count as failures, and expected results are used as they are.

- 195 (100 schemas and their documents): a restriction declares an element or
  attribute that the base type only allows through a strict wildcard and that
  has no global declaration. XSD 1.1 §3.4.6.4 does not allow this; the
  expectation is that of XSD 1.0 (W3C bug 4067). A schema written for XSD
  1.0 may therefore be rejected. On request it is accepted, with a warning for each
  such type (`SchemaBuilder::allow_undeclared`, `nimloth validate --allow-undeclared`,
  `allowUndeclared`). With `xsd-runner -- --allow-undeclared` these 195 tests
  pass, and no other result changes. Imports in stylesheets and queries do not have this option.
- 38 are marked as queried or disputed in the suite itself (patterns of
  W3C bug 4113, `xsi:schemaLocation` hints, and single cases).
- 12 expect other rules of XSD 1.0 or an older `xml.xsd`.

The suite does not test everything; beyond it there are our own tests, the
QT3 tests that need schemas, and a fuzzer that compares validity, Unique
Particle Attribution and Content Type Restricts with an independent
automaton, and the schema reader with the schema for schema documents.

| Spec section | Feature | Status | Notes |
|---|---|---|---|
| Part 1 §4.2 | `include` (with chameleon), `import`, `redefine`, `override`, conditional inclusion (`vc:`) | Done | Documents come from the host, `Schema::from_file` or registered documents; a location that cannot be found is only an error if components are missing |
| Part 1 §3.2–3.10 | Elements, attributes, complex and simple types, groups, wildcards (`notNamespace`, `notQName`), open content, `defaultAttributes`, all-group extensions, local `targetNamespace` | Done | — |
| Part 1 §3.3.4 | `xsi:type`, `xsi:nil`, defaults, fixed values, substitution groups, ID/IDREF | Done | `xsi:schemaLocation` is only used if the host asks for it (`SchemaBuilder::located_by`) |
| Part 1 §3.11 | `unique`, `key`, `keyref` | Done | — |
| Part 1 §3.12, §3.13 | Type alternatives, assertions, inherited attributes | Done | Full XPath 3.1; only built-in types in scope; no access to other documents |
| Part 1 §3.14–3.16 | Notations, annotations | Done | `Schema::annotations`; not for definitions that a redefinition replaces |
| Part 2 | Built-in types, all facets including `assertion` and `explicitTimezone` | Done | — |

- The components for schema documents (Part 1 appendix A), and those for the
  results of `fn:analyze-string` and `fn:json-to-xml`, are built in; importing
  their namespace is enough. The published schema for schema documents has no
  `notQName` in open content and needs a name for identity constraints with
  `ref`; the schema reader follows the prose, which allows both.
- Validation starts at the document element, which needs a global
  declaration (`RootMode::Strict`) or may lack one (`RootMode::Lax`).
- In documents with other violations, only those violations of identity
  constraints and assertions are listed that are no mere consequences:
  assertions of elements that contain other violations are not evaluated, nor
  are keys in such elements, and references to them are not reported.
- An extension that adds back what a restriction removed
  (`cos-ct-extends.1.5`) is checked against the most general extension of the
  first type of the derivation, as the rule only asks whether there is one.
- The prefix of a defaulted `xs:QName` or `xs:NOTATION` value is declared on the
  element if the document does not declare it (Structures leaves this open). If
  it has another meaning in the document, or the value has no prefix and the
  default namespace differs, the value gets another prefix for its namespace:
  one that the document has, or a new one. So the string value can differ from
  the schema, but the typed value does not.
- A simple type with a facet that is not in the specification is not in the schema (Part 1 §3.16.2), which
  `Schema::warnings` says. What refers to it is an error.
- An `xs:assert` without `test` is an error, as is the circular
  substitution group that XSD 1.0 already forbade.
- Limits (`NMLT0001`): 1,000 derivation steps, 200 nested schema documents,
  100,000 particles in a group, 10,000 members of a union, 1,000,000
  substitution group memberships, 20,000 simultaneous counter states, and a
  budget for the static checks of content models. Occurrence bounds
  above about 100,000 in restrictions exceed the last one, unless those of
  the base type are small or unbounded and the restriction has no wildcards.

## XSLT 3.0

The language is implemented except for what is in "Known limitations" above.
Results of the W3C XSLT 3.0 test suite (https://github.com/w3c/xslt30-test,
commit `fddf1cf`) with `cargo run --release -p xslt-runner` on 2026-12-28:

| Status | Tests |
|---|---|
| Passed | 8,871 |
| Failed without a known reason | 0 |
| Failed for a known reason | 58 |
| Unsupported | 10 |
| Not applicable | 5,662 |
| **Total** | **14,601** |

Pass rate of applicable tests: 99.3 %.

Known reasons are listed with their tests in
`tools/xslt-runner/src/deviations.txt`; the runner fails if another test does. They
are no passes. The largest groups:

- 17: the expected result has other whitespace than the stylesheet produces.
- The rest are codes of errors that the specification names otherwise, choices that
  it leaves to the processor, and tests that need another processor or the network.

The reasons were checked a second time on 2026-12-16 by readers who did not know them, here and
for XML Schema. What could be reported to the W3C is in
[docs/suite-reports.md](docs/suite-reports.md).

Every test gets the choices of the host that it depends on, such as the version of HTML or of XML.
Beyond that the documents are read with one option that is not the default:
`skip_element_whitespace`, as three tests depend on it.

Unsupported are tests whose documents come from the network, do not
exist or are not valid against their DTD or schema. Not applicable are tests for
streaming (2,900), for categories of characters in Unicode 6.0 and 9.0 (1,580), for
XSLT 1.0 or 2.0 only, and for properties that Nimloth does not have or cannot switch
off.

### Tests for streaming

Nimloth has the streaming feature if the host asks for the check of streamability (`XTSE3430`). The
numbers above are without it, so its 2,900 tests do not count there.
With `cargo run --release -p xslt-runner -- --streaming` they run with the check, and documents are
processed while they are read. In 2,561 of them at least one document was (2026-12-17):

| Status | Tests |
|---|---|
| Passed | 2,867 |
| Failed for a known reason (`tools/xslt-runner/src/streaming.txt`) | 33 |
| Failed without a known reason | 0 |

| Spec section | Feature | Status | Notes |
|---|---|---|---|
| §3.5 | Packages: `use-package`, `accept`, `expose`, `override`, visibility, versions | Done | The host gives the packages (`StylesheetBuilder::package`); of several versions the highest one that fits |
| §3.6–3.13, §9.6 | `import`, `include`, simplified stylesheets, backwards and forwards compatible behaviour, `use-when`, shadow attributes, static variables | Done | XSLT 1.0 behaviour for `version="1.0"` |
| §3.15, §4.4, §25.4 | Schema awareness: `import-schema`, `validation`, `type`, typed modes, `input-type-annotations` | Done | — |
| §5.5, §6 | Patterns, templates, modes, conflict resolution, built-in rules, `next-match`, `apply-imports` | Done | — |
| §7–§9 | Repetition, `iterate`, conditions, `try`, variables, parameters, tunnel parameters | Done | — |
| §10 | Named templates, attribute sets, functions with `new-each-time`, `evaluate` | Done | The host can turn `evaluate` off |
| §8.4, §11, §12 | Constructing nodes, `on-empty`, `on-non-empty`, `where-populated`, numbering | Done | Languages as in `format-integer` |
| §13–§15 | Sorting, grouping, merging | Done | Collations and languages as in XPath |
| §16–§18 | `analyze-string`, streaming instructions, accumulators | Done | See the known limitations for what stays in memory |
| §20–§22 | Keys, additional functions, maps and JSON | Done | — |
| §23, §24 | `message`, `assert`, extension instructions | Done | Assertions are ignored unless the host asks for them (`Transformation::assertions`), as §23.2 says. No extension instructions of its own; `fallback` is used. The host can add extension functions (`StylesheetBuilder::function`) |
| §25, §26 | Result documents, `xsl:output`, character maps, serialization | Done | All methods of Serialization 3.1 |

Implementation-defined choices (appendix F):

- Transformations start with the initial mode, a template or a function, as the host
  says; without a source document with `xsl:initial-template`.
- Secondary results are values with their URIs, relative to the output URI that the
  host sets; the command line tool uses `--output`.
- What follows in a streamed document after the last part that is needed is not read, so errors in
  it are not reported, also violations of its schema.
- Source documents keep all white space, also where the DTD allows only elements, unless the host
  asks for what XDM 3.1 §6.7.3 describes (`ParseOptions::skip_element_whitespace`).
- `xsl:try` discards what was written before an error. With `rollback-output="no"`
  it raises `XTDE3530` if something was written to a final result.
- Messages and warnings are given to the host. `xsl:message` without a code has
  `XTMM9000`, and a message that terminates ends the transformation with it.
- If several errors are in a stylesheet, the one reported is always the same.
- Results are HTML 5 unless the stylesheet or the host (`default_html_version`) says otherwise.
- Of several versions of a package the highest one that fits is used; the host can ask for the
  lowest one instead (`StylesheetBuilder::prefer_lowest_package_versions`).
- `disable-output-escaping` has no effect, with a warning, unless the host allows it.
- Limits: a stack of 256 MiB, enough for 20,000 and more nested calls of templates,
  depth and steps as in XPath (`Transformation::limits`), and 16 nested
  `fn:transform`. A template that calls another one or itself as the last thing it does
  takes no stack, up to 10 million times in a row.

## XQuery 3.1

The language is implemented except for the Static Typing Feature. The results of
the QT3 suite are above. The optional features are Schema Aware, Typed Data,
Module, Serialization and Higher-Order Functions.

| Spec section | Feature | Status | Notes |
|---|---|---|---|
| §3 | All expressions of XPath 3.1 | Done | As in the matrix above |
| §3.9 | Direct and computed constructors for all kinds of nodes | Done | Including namespace fixup, `copy-namespaces`, `construction`, `boundary-space` |
| §3.10 | String constructors | Done | — |
| §3.12 | FLWOR: `for`, `let`, `window`, `where`, `count`, `group by`, `order by`, `return` | Done | Collations as in XPath |
| §3.13 | `ordered`, `unordered` | Done | `unordered` keeps the order |
| §3.15, §3.18 | `switch`, `typeswitch` | Done | — |
| §3.17 | `try`/`catch` with the variables of the error | Done | Limits cannot be caught |
| §3.21 | Validation | Done | `strict`, `lax`, `type` |
| §3.22 | Extension expressions | Done | No pragmas of its own |
| §4 | Version, library modules, all declarations of the prolog, annotations | Done | `%private` and `%public`; other annotations in reserved namespaces are errors, the rest is ignored |
| §4.11 | `import schema` | Done | Documents come from the host |
| §4.12 | `import module` | Done | Modules can import each other |
| §2.2.4 | Serialization, options `output:*`, `parameter-document` | Done | All methods of Serialization 3.1 |

Implementation-defined choices (appendix D):

- Queries are XQuery 3.1 whatever version they declare: 1.0, 3.0 or 3.1. Others
  raise `XQST0031`. The encoding of a query file comes from its byte order mark,
  then its declaration, and is UTF-8 otherwise.
- The prefixes `xml`, `xs`, `xsi`, `fn`, `local`, `math`, `map`, `array` and `err` are
  declared. Hosts can change the static context (`QueryBuilder::context`).
- The construction mode is `preserve` if the query has a schema in scope, and
  `strip` otherwise. `empty least` is the default order, and the default policy for
  boundary space is `strip`.
- A module is found by its location or its namespace among the registered
  modules, then by its location in the resources that the host allows. If there is none,
  the error is `XQST0059`.
- Variables are computed when they are first used. Their errors cannot be caught.
- External variables take values of their declared type. Untyped atomic values are
  converted to it.
- External functions come from the function library that the host gives.
  Without one the error is `XPST0017`.
- `$err:additional` is empty. Other annotations have no effect, also as assertions in
  function tests.
- The context item is what the host gives; without one it is absent.
- Results are written without an XML declaration unless the query asks for one.
- The host chooses XML 1.0, the default, or XML 1.1 (ADR 0026). With XML 1.1 lines also end
  at U+0085 and U+2028, `xmlns:p=""` undeclares a prefix instead of raising `XQST0085`, and
  the result is written as XML 1.1 unless the query says otherwise.
- Limits: a stack of 256 MiB, depth and steps as in XPath (`Execution::limits`). A function that
  calls another one or itself as the last thing it does takes no stack, up to 10 million times
  in a row, also at the end of a branch of `if`, `switch` or `typeswitch`. It does if the two declare different types for
  their results.

## ISO Schematron

`nimloth-schematron` follows the grammar of ISO/IEC 19757-3:2025 and what the editions since 2016 have in common. The text of the standard
was not available, only its grammars and public descriptions.

| Collection (`cargo run --release -p schematron-runner`) | Tests | Passed |
|---|---|---|
| [schematron-conformance](https://github.com/Schematron/schematron-conformance), commit 1d73a16 | 50 | 46 |
| [Rules of EN 16931](https://github.com/ConnectingEurope/eInvoicing-EN16931) for UBL and CII, version 1.3.17 | 1,203 | 1,203 |

Three of the four failures are about variables of patterns: by the edition of 2016 they are global in the whole schema, in Nimloth
they belong to their pattern. The fourth test looks in the wrong document and cannot pass (`tools/schematron-runner/src/deviations.txt`).

For EN 16931, the IDs that the tests expect are checked, and for every document of the collection all findings with ID, flag,
place and message are compared with those of the published stylesheets, which another implementation made of the rules.
Nimloth's own XSLT processor runs them, so that an error in XPath would be in both.

The fuzzer compares findings with a second, simple implementation.

Supported: `schema`, `library`, `include`, `extends` (rules and `href`), `phase` with `from` and `when`, `pattern`, `group`, abstract patterns with
defaults for parameters, `rule` with `visit-each`, `rules`, `let` on all levels, `assert`, `report`, diagnostics, properties, `subject`, `role`,
`flag` and `severity` with fixed values or variables, `documents`, and SVRL. Declarations of XSLT (`xsl:function`, `xsl:key`,
`xsl:import` and so on) can be in schemas and patterns.

| Choice | Nimloth |
|---|---|
| Query bindings | `xslt`, `xpath` (the default, rules of 1.0), `xslt2`, `xpath2`, `xslt3`, `xpath3`, `xpath31`; others are `nmlt:NMLT0002` |
| Version | All of them run on XPath 3.1 and XSLT 3.0; with the rules of 1.0 for the first two |
| Prefixes in expressions | Only those of `ns` |
| Context | Elements, attributes, text, comments, processing instructions and the document node |
| A variable that hides one of an outer level | Allowed, as in the newer editions; a second one on the same level is an error |
| Declarations that are global | Computed once per pattern |
| `is_valid` | No failed assertion and no successful report; `Finding::is_marked` tells warnings apart |
| An error in the pattern of a context | The node does not match, with a warning, as in XSLT (§5.5.4) |
| Location | As `fn:path` gives it |
| `path` of `name` | The value of the expression, as in the conformance tests, not the name of the node that it selects |
| Phase `#ANY` | The first one in the schema whose `when` holds at the root of the document, with the variables of the schema; if there is none, `nmlt:NMLT0005`. There are no official tests for it |
| A parameter that is there twice | The last value counts, with a warning, as published rules have such |

Not supported (`nmlt:NMLT0002`): `param` outside of patterns,
instructions of XSLT in rules, schemas for Schematron 1.5, and other query languages. `suppressed-rule`, which some
processors write, is not in the grammar of SVRL and not written. Unknown attributes are warnings.

## W3C XML test suite

The suite of 2013-09-23 (`xmlts20130923.zip`) with
`cargo run --release -p xml-runner` on 2026-12-28, for a namespace-aware parser,
with and without validation, of XML 1.0, fifth edition, and XML 1.1:

| Status | Tests |
|---|---|
| Passed | 2,222 |
| Failed | 4 |
| Unsupported | 0 |
| Not applicable (earlier editions, optional errors, documents against Namespaces in XML) | 359 |

Not well-formed documents must be rejected with `nmlt:NMLT0003`, all others
accepted, with the expected canonical output where the suite has one
(without notations and the version, which the data model does not have). Every document is
also parsed without access to external entities, and validated against its DTD:
valid documents must have no violation, and invalid ones at least one.

Three of the failures expect processing instructions of the DTD in the output,
which are not part of the data model; for one, the suite says that no entities
are needed to see the error, but it is in the external subset. References to undeclared
entities are left out (`skip_unknown_entities`), as one test expects.

## XInclude 1.1

Documents include others, parts of them and texts if the host asks for it
(`ParseOptions::xinclude`, ADR 0027); what is included comes from its resolver. The W3C has no
current test suite for it. Our own tests are in `crates/nimloth-xml/tests/xinclude.rs`, and the fuzzer
checks that results can be written and read again with the same base URIs and namespaces.
The one XSLT test that needs it expects what Xerces does instead of the specification, as
the test itself says.

What the specification leaves open:

- Pointers are IDs and the scheme `element()`; others, such as `xpointer()` and `xpath()`, are
  passed over. In texts `char=` and `line=` (RFC 5147) are supported, with `length=` but not `md5=`.
- `parse` other than XML and text is a resource error, so that the fallback is used.
- `href=""` without a pointer works for text if the resolver gives the document itself.
- The attributes `accept` and `accept-language` are checked, but resolvers do not get them.
- Unparsed entities of included documents are all taken, as the data model does not know which
  ones attributes refer to; different ones with the same name are an error.
- `xml:base` is absolute. The host can do without `xml:base` and `xml:lang` (`xinclude_fixup`).
- A document that is included while it is being processed includes itself, whatever the pointers are, and that is a fatal error. The specification
  permits such a circle if each inclusion has a pointer of its own.
- Fatal errors are `NMLT0009`, resource errors without a fallback `NMLT0004`.

## WebAssembly

The suites also run as WebAssembly in Node.js (tools/wasm/README.md), last on 2026-12-28 with
the same versions as above:

| Suite | Passed | Native | Why not the same |
|---|---|---|---|
| QT3, XPath 3.1 | 22,382 | 22,382 | |
| QT3, XQuery 3.1 | 31,402 | 31,402 | |
| XML Schema 1.1 | 41,378 | 41,378 | |
| XML 1.0 and 1.1 | 2,222 | 2,222 | |
| XSLT 3.0 | 8,869 | 8,871 | 2 tests recurse deeper than the stack allows |

There are no threads, so stylesheets and queries have the 512 KiB of the crates instead of
256 MiB (576 KiB in `nimloth-wasm`, 170 to 400 nested calls of functions or templates; the host can
set more). Calls at the end of a function or a named template take no stack. These tests
raise `XPDY0130`; no result is wrong.

## Static analysis

Nimloth does not implement the optional Static Typing Feature (QT3 tests that
depend on `staticTyping` are not applicable), neither for XPath nor for XQuery. It does infer a static type for
every subexpression and, as permitted by XPath 3.1 §2.3.1, reports a type
error (`XPTY0004`, `XPTY0019`, `XPTY0020`) during static analysis when an
expression, if evaluated, would *necessarily* raise it — even when that
subexpression might not be evaluated (for example in one branch of an `if`).
The check applies the runtime operation to sample values of the exactly
known operand types, so it never reports an error the runtime would not.
Dynamic errors (such as division by zero) are never raised statically.

## Implementation-defined and implementation-dependent choices

- `xs:integer`: arbitrary precision up to 2^20 bits (315,653 decimal
  digits); beyond that FOAR0002 (arithmetic) or FOCA0003 (casts).
- `xs:decimal`: arbitrary precision (same limit), with up to about 314,000 fractional
  digits: smaller products and quotients are rounded, in the end to 0 (F&O §4.2.3); otherwise
  `+`, `-`, `*` are exact;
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
- Collations: UCA URIs use the Default Unicode Collation Element Table 18.0
  (ADR 0016). `alternate` defaults to `non-ignorable`, `maxVariable` to `punct`,
  `strength` to `tertiary`, unless the rules of the language say otherwise.
  `lang` and `reorder` follow the Unicode CLDR 49 (ADR 0019), with other kinds of
  order as in `de-u-co-phonebk`; without `lang` the order is that of the table.
  Languages that the CLDR does not know, other extensions of language tags and
  unknown codes of scripts are ignored; with `fallback=no` they raise `FOCH0002`.
- Time zones: IANA database 2026f, part of the library (ADR 0017). The default
  place is none. Formatting an `xs:time` in a zone uses its standard time.
- Unicode data: version 18.0.0 tables (categories, blocks, decompositions);
  also for case mappings, which do not depend on the language.
- "Alphanumeric" characters in pictures and formats are letters and numbers by their general
  category, as F&O and XSLT say, so that circled letters are separators.
- Calendars: `AH` is the tabular Islamic calendar from 16 July 622 (Julian), `SE`
  the national calendar of India, `BE` the Gregorian calendar with years from 543
  BC, `JE` starts with the Gregorian calendar in Japan (1873), and `SH` covers the
  years 1178 to 1501 (1799 to 2123), where its leap years follow a simple rule.
  Earlier and later dates output `[Calendar: AD]`. All calendars are applied
  before their introduction, too. Months of `AM` are counted from Tishri. Weeks
  go from Monday to Sunday and belong to the year of their Thursday; week 1 of a
  month is the one with its first Thursday, and days before it are in the last week of the month before (`[w]`).
- Regular expressions: step budget of 300 million per input string
  (XPDY0130 beyond); nesting depth 200.
- `random-number-generator`: SplitMix64 seeded from the seed's type and
  value; without a seed, from the (stable) current dateTime.
- `generate-id`: `d<tree>n<index>`, for namespace nodes with `s<number>` after it.
- Namespace nodes of an element are in the order of the declarations, with that of
  `xml` first.
- `format-*`: the languages of "Known limitations", with names and
  number words of the Unicode CLDR 49 (ADR 0018); regions such as `de-AT` make no
  difference. The default language is `en` unless the host sets another one, also with a region
  (`Resources::set_default_language`). Ideographic numbers (`一`) are positional. Text in parentheses of a modifier:
  `o(-er)` is the form whose word for 1 ends in `er`, `o(%spellout-ordinal)`
  names a rule set of the CLDR, and anything else is ignored. Numbers from
  10^18 (English: 10^21) and unknown numbering sequences fall back to decimal
  digits.
- `parse-json` numbers become `xs:double`; `liberal=true` accepts
  comments (`//`, `/* */`), a comma after the last member, strings in single
  quotes and keys without quotes.
- The formatting, regex, JSON, resource and serialization rules were
  checked against the W3C texts (F&O 3.1 and Serialization 3.1), not only QT3.
- `serialize`: `omit-xml-declaration` defaults to `yes`; output beyond the
  string length limit raises XPDY0130. `normalization-form` takes all forms of the
  specification. With `fully-normalized`, strings of JSON and the output of the
  text method must not begin with a composing character either (`SERE0012`).
  Attributes and namespace nodes of the adaptive method have no declarations, and
  errors in nodes are raised.
- Resources (doc, unparsed-text, collections, environment variables) are
  available only when the host registers them or enables file access; the
  CLI enables file access and exposes the process environment.
- `fn:trace` output goes to a handler of the host (`Evaluation::trace`) and is
  ignored without one; the CLI writes it to standard error.
- Output as bytes: UTF-16 and UTF-32 have the most significant byte first and,
  unless `byte-order-mark` is `no`, a byte order mark; UTF-8 has one only on
  request. It is never written for UTF-16LE and UTF-16BE, which prohibit it.
- Numeric literals beyond the limits raise `FOAR0002` (XPath 3.1 §3.1.1).
  Unprefixed names in casts to `xs:QName` are in the default element namespace
  (F&O §18.2).
- Statically known namespaces: xml, xs, xsi, fn, math, map, array, err.
- Nimloth error namespace `urn:nimloth:errors`: NMLT0001 limit exceeded,
  NMLT0002 unsupported, NMLT0003 malformed XML, NMLT0004 resource error,
  NMLT0005 invalid API argument, NMLT0006 invalid schema, NMLT0007 document
  not valid against its schema or DTD, NMLT0008 cancelled, NMLT0009 wrong inclusions (XInclude).
- Evaluation limits raise `err:XPDY0130` (with a `nmlt:NMLT0001` cause):
  depth 512, sequence length 50,000,000, string length 1 GiB, stack budget 512 KiB.
  With 32-bit addresses: 10,000,000 items and 256 MiB.
  The number of steps is not limited unless the host sets `max_steps`, which
  also exists for parsing, compiling, loading schemas and validation.
- Compilation limits raise `nmlt:NMLT0001`: stack budget 512 KiB (configurable
  with `XPathBuilder::stack_budget`), nesting 200 (parser) / 400 (compiler).
  Rows of `+`, `-`, `*`, `div`, `idiv` and `mod`, of `and`, `or`, `||` and `|` do not nest and can have any length.
  Rows of `/`, `!`, `=>`, `intersect` and `except` count as nested.
  With the default budget, release builds accept about 120 levels of nested
  parentheses or function calls and paths of 200 steps; debug builds
  about 30 and 60. The CLI uses a 64 MiB budget.
- A document that declares version 1.1 follows the rules of XML 1.1 and
  Namespaces in XML 1.1; any other version counts as 1.0. An XML 1.0 document
  cannot refer to an entity that declares version 1.1 (`nmlt:NMLT0003`).
- Literals and the strings that functions make (`codepoints-to-string`, `json-to-xml`,
  `unparsed-text` and so on) have the characters of XML 1.0, or those of XML 1.1 if the
  host chooses it (`xml_version` of the builders, ADR 0026). Documents follow the version
  that they declare. Writing controls as XML 1.0 raises SERE0006.
- The text of an XPath expression is used as it is; its line ends are not normalized.
- Documents and text resources can be in UTF-8, UTF-16, UTF-32, US-ASCII, all parts
  of ISO 8859, windows-874 and 1250 to 1258, KOI8-R, KOI8-U, TIS-620 and the code
  pages 437, 850, 852 and 866, and in Shift_JIS, EUC-JP, ISO-2022-JP, EUC-KR,
  GBK, GB18030 and Big5 as the Encoding Standard of the WHATWG has them, which
  follows Windows where there are several mappings. Bytes without a character
  are an error.
- XML limits raise `nmlt:NMLT0001`: depth 4096, 100,000 entity expansions,
  16 MiB expanded text, entity nesting 32.
- Entities referenced but only declarable in an unread external DTD subset
  or parameter entity raise `nmlt:NMLT0002` (not a well-formedness error, XML
  1.0 §4.1), as do external entities that the resolver does not provide.
- Content models of DTDs that are not deterministic, and several declarations of
  one attribute or entity, are not reported: XML 1.0 leaves that to the processor.
- A reference to an undeclared entity raises `nmlt:NMLT0002` where XML 1.0
  only calls for a validity error, since there is no text for it (ADR 0015).
  With validation it is a violation instead.
- A parameter entity referred to within a declaration may contain the end of it
  and more, even the beginning of other markup. That is only a validity error;
  comments and processing instructions must be in one entity (§4.4.8).
- `Document::from_file` assigns the file's absolute `file:` URI as document URI.
