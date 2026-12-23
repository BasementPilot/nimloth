# Nimloth roadmap

Legend: [x] done and tested · [~] partially done · [ ] not started

## Milestone 0 — Foundation
- [x] Cargo workspace, Edition 2024, `forbid(unsafe_code)`, workspace lints
- [x] Crate boundaries: xdm, xml, functions, xpath, facade, cli
- [x] AGENTS.md, ROADMAP.md, CONFORMANCE.md, CHANGELOG.md, docs/
- [x] Test infrastructure (unit, integration, fixtures, doctests)
- [x] Zero external dependencies verified (Cargo.lock)

## Milestone 1 — Minimal executable XPath engine
- [x] Basic XDM values, integer/decimal/double arithmetic, booleans, strings, sequences
- [x] Lexer (nested comments, EQNames, literals), recursive-descent parser, AST
- [x] Evaluation, structured errors with W3C codes and line/column
- [x] Public facade, minimal CLI
- [x] All 12 required expressions covered by tests
- [x] Integer limit documented (i128) with explicit FOAR0002 on overflow

## Milestone 2 — XML and node model
- [x] XML 1.0 parser: declarations, encodings (UTF-8/16/32, one-byte sets, East Asia), CDATA,
      comments, PIs, references, line-ending and attribute normalization
- [x] Namespaces in XML well-formedness
- [x] XML 1.1: characters, line ends, undeclared prefixes, versions of entities
- [x] Internal DTD subset: general entities, ATTLIST defaults
- [x] External entities and DTDs through a resolver; parameter entities;
      conditional sections
- [x] Validation against DTDs: all validity constraints of XML 1.0
- [x] XInclude 1.1 through the resolver (ADR 0027)
- [x] Run the W3C XML test suite (`tools/xml-runner`): all failures explained
- [x] Security limits: entity expansion count/size/nesting, element depth
- [x] Arena document storage, stable node identity, document order
- [x] All axes, including the optional `namespace`
- [x] Predicates with correct reverse-axis positions; path/union semantics
- [x] Serialization (all Serialization 3.1 string-output methods, see M6)
- [x] `xml:base` handling in `base-uri()`, absolute file URIs
- [x] `fn:id`/`fn:idref` (xml:id and DTD ID/IDREF types)

## Milestone 3 — Complete core expression language
- [x] for / let / some / every / if, simple map, arrow (static), range, concat
- [x] General, value and node comparisons
- [x] instance of, treat as, cast as, castable as, constructor functions
- [x] Static context (namespaces, default element ns, variables), XPST0008/0017/0081
- [x] Constant folding that preserves dynamic errors
- [x] `xs:error`, `xs:NOTATION` in sequence types; casts to `xs:numeric`/`xs:error`
- [x] Static type inference (types for every subexpression, shown by `--explain`)
- [x] Static reporting of necessarily-failing type errors (§2.3.1); the optional
      Static Typing Feature (pessimistic static typing) is intentionally not implemented

## Milestone 4 — Complete atomic type system
- [x] Arbitrary-precision integers (i128 fast path, big-integer fallback)
- [x] Arbitrary-precision decimals
- [x] Date/time types, durations, timezones, comparison, arithmetic
- [x] Date/time component, adjustment and current-time functions, `parse-ietf-date`
- [x] hexBinary, base64Binary, list-type casts
- [x] Full casting table (19.1)

## Milestone 5 — Advanced XPath 3.1
- [x] Function items, named references, inline functions, closures
- [x] Dynamic calls, partial application, function coercion, higher-order functions
- [x] Maps, arrays, lookup and unary lookup, `map:` and `array:` libraries
- [x] `Item::string_value` and atomization fallible (FOTY0013/FOTY0014)
- [x] Stack-safe handling of arbitrarily nested values

## Milestone 6 — Functions and operators
- [x] Every F&O 3.1 function is implemented (`transform` and
      `load-xquery-module` when the host sets a processor)
- [x] Native W3C regular expressions (matches/replace/tokenize/analyze-string)
- [x] Unicode 18.0 tables, normalization (NFC/NFD/NFKC/NFKD), collation keys
- [x] UCA collation URIs with the default Unicode table; default and declared collations
- [x] Orders of languages (`lang`) and of scripts (`reorder`) from the Unicode CLDR 49
- [x] JSON (parse-json, json-doc, xml-to-json, json-to-xml)
- [x] fn:doc / collection / unparsed-text / environment variables via opt-in `Resources`
- [x] format-number/integer/date/time/dateTime with decimal formats, serialize

## Milestone 7 — Conformance
- [x] Native QT3 runner (catalog, environments, dependencies, assertions)
- [x] First full run recorded in CONFORMANCE.md
- [x] `assert-xml` with prefix checking (`ignore-prefixes`), assertion files;
      `serialization-matches`, `assert-serialization(-error)` via `fn:serialize`
- [x] Systematic failure resolution (0 failures, 0 unsupported)
- [x] Runner support for `<resource>`, `<collection>`, `<collation>`, `<decimal-format>`

## Milestone 8 — Optimization and stabilization
- [x] Benchmark harness (tools/bench)
- [~] Lazy ranges in count/empty/exists/subsequence/for/general comparison
- [x] Early exit over step paths for exists/empty/boolean/not/EBV, some/every,
      `head`, `(path)[n]` and `(path)[position() < n]`
- [ ] Fully lazy sequences (optional; `for`, FLWOR-like pipelines and
      `subsequence` over paths still materialize)
- [x] Stack-safety: measured stack budget, iterative tree walks, fuzzer (tools/fuzz)
- [x] `//T[P]` → `descendant::T[P]` rewrite for position-independent predicates
- [x] Positional predicate optimization beyond constants (`position() op N` windows)
- [x] Specification review of M6 (F&O 3.1, Serialization 3.1)
- [x] API review, diagnostics polish, security review (docs/security.md)
- [x] Step limit and cancellation for evaluations and validations (ADR 0014),
      and for parsing, compiling and loading schemas
- [x] Output as bytes with byte order mark; handler for `fn:trace`
- [x] Threads share documents without waiting for each other (ADR 0038)
- [x] Predicates that ask for nodes stop at the first one; errors of budgets name the place

## Milestone 9 — XML Schema 1.1
- [x] Typed trees and user-defined types in the data model and XPath
- [x] Schema reader: include, import, redefine, override, `vc:`
- [x] Components and their constraints, content models, UPA, restriction
- [x] Validator: typed copies, identity constraints, assertions, alternatives
- [x] Facade (`Schema`), `nimloth validate`, `nimloth xpath --schema`
- [x] Schema-aware QT3 tests; schema fuzzer with an independent oracle
- [x] Run the W3C XSD test suite (`tools/xsd-runner`): 99.4 %, all failures explained
- [x] Components of the schema for schemas (`xs:schema` as a type library)

## Milestone 10 — XSLT 3.0
- [x] Host interface of the XPath engine for languages around it (ADR 0022)
- [x] Templates, modes, patterns, sequence constructors, variables, functions
- [x] Grouping, merging, iteration, sorting, numbering, accumulators, keys
- [x] Packages, schema awareness, backwards and forwards compatible behaviour
- [x] `xsl:evaluate`, `xsl:try`, result documents, all output methods
- [x] `fn:transform`; facade (`nimloth::xslt`), `nimloth xslt`
- [x] W3C XSLT 3.0 test suite (`tools/xslt-runner`), all failures explained; fuzzer
- [x] Check of streamability on request (ADR 0030)
- [x] Streaming: documents and results larger than the memory (ADR 0031)
- [x] Streaming of `xsl:fork` and maps without their content in memory, in one pass for all branches
- [x] Validation of documents while they are streamed; the streaming feature
- [x] Results of any size for all output methods, with indentation

## Milestone 11 — XQuery 3.1
- [x] Expressions of XQuery in the XPath engine (ADR 0023): FLWOR with windows and
      grouping, constructors, `switch`, `typeswitch`, `try`, `validate`, string constructors
- [x] Modules, imports that form cycles, prologs, variables, annotations, options
- [x] Schema Aware, Module, Serialization and Higher-Order Function Features
- [x] `fn:load-xquery-module`; facade (`nimloth::xquery`), `nimloth xquery`
- [x] Persistent maps (ADR 0024)
- [x] QT3 suite for XQuery (`qt3-runner -- --xquery`), no failures; fuzzer
- Not planned: Static Typing (optional feature, decided on 2026-12-16)

## Milestone 12 — WebAssembly
- [x] The crates without threads and with 32-bit addresses
- [x] `nimloth-wasm`: module without `unsafe`, API for JavaScript with types (ADR 0025)
- [x] Tests in Node.js, Deno, Bun and a browser; Rust tests, suites and fuzzer as WebAssembly
- [x] Package on npm (since 0.1.1)
- [x] Streaming: sources and results in pieces, also as web streams (ADR 0032)

## Milestone 13 — Schematron
- [x] `nimloth-schematron`: schemas as stylesheets in memory (ADR 0033), reports in SVRL
- [x] Facade (`nimloth::schematron`), `nimloth validate --schematron`, JavaScript (`compileSchematron`)
- [x] Fuzzer with an independent oracle
- [x] Conformance tests and the rules of EN 16931 (`tools/schematron-runner`), all failures explained

## Milestone 14 — Embedding
- [x] Functions answered by each evaluation, errors of hosts, absent clock, blocked functions (ADR 0034)
- [x] The same for stylesheets, queries, Schematron and JavaScript (ADR 0035)
- [x] Indexes for nodes beside others, positions, `fn:index-of`, `fn:path` and the conditions of template rules (ADR 0029)
- [x] Analysis of expressions: functions with literal arguments, static type
- [x] Features of the crate for XSD, XSLT, XQuery and Schematron
- [x] Stable numbers of steps within a minor version
- [x] `wasm32-unknown-unknown` in the CI

## Milestone 15 — Validation in practice
- [x] XML Schema and Schematron in one call with one report (`Validator`, `Nimloth.validate`)
- [x] Violations while a document is read (`Schema::assess_reader`, `validateStream`)
- [x] Schematron: phases by condition (`when`, `#ANY`)
- [x] Profiles of stylesheets and rules
- [x] Support for editors (`nimloth lsp`, all errors at once, an extension for VS Code)
