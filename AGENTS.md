# Instructions for development sessions (humans and coding agents)

Read this file first. It lets a new session continue without the original
conversation. Keep it accurate.

## Mission

Build Nimloth: a production-grade, standards-compliant XML platform in pure Rust.
Current focus: **XPath 3.1** with its foundations (XDM, XML parsing, F&O),
**XML Schema 1.1**, **XSLT 3.0**, **XQuery 3.1** and **ISO Schematron**, also as **WebAssembly** for JavaScript.

## Name

The project is called **Nimloth**, for good: crates and folders `nimloth-*`, modules `nimloth_*`, the program
`nimloth`, environment variables `NIMLOTH_*`, its own errors `nmlt:NMLT0001` and so on in the namespace
`urn:nimloth:errors`. Motto: "Born in Franconia. Forged in Rust." The origin of the name is told in README.md
and nowhere else; no fictional terms in APIs.

## Non-negotiable rules

1. **Zero third-party dependencies.** Only `std`/`core`/`alloc` and internal
   workspace crates. No dev-, build- or proc-macro dependencies, no git
   dependencies, no FFI, no vendored code, no shelling out to XML tools,
   no network access during build or `cargo test`. Verify with
   `cargo tree --workspace` and `grep '^name = ' Cargo.lock` (only nimloth packages).
2. Stable Rust, Edition 2024, `#![forbid(unsafe_code)]` in every crate
   (also enforced by `[workspace.lints]`).
3. No `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` in production paths
   (Clippy denies them; tests are exempt via `#![allow]` in test files).
4. Follow the W3C specifications; never invent behaviour the spec defines.
   Use the exact W3C error codes. Unsupported features must raise
   `nmlt:NMLT0002` — never return a wrong result silently.
5. Never present incomplete features as complete; keep CONFORMANCE.md honest.
6. Never modify official QT3, XSD, XML, XSLT or Schematron expected results; explain deviations in
   `src/deviations.txt` of the runner. Never count skipped or
   unsupported tests as passed.
7. Do not publish crates, push, or create releases without explicit authorization.
8. Commits in this repository are authored solely by the configured git user;
   do not add AI co-author trailers.

## Specifications

- XPath 3.1: https://www.w3.org/TR/xpath-31/
- XDM 3.1: https://www.w3.org/TR/xpath-datamodel-31/
- F&O 3.1: https://www.w3.org/TR/xpath-functions-31/
- Serialization 3.1: https://www.w3.org/TR/xslt-xquery-serialization-31/
- XML 1.0: https://www.w3.org/TR/xml/  — XML 1.1: https://www.w3.org/TR/xml11/  — Namespaces: https://www.w3.org/TR/xml-names/
- XSD 1.1 Structures: https://www.w3.org/TR/xmlschema11-1/
- XSD 1.1 Datatypes: https://www.w3.org/TR/xmlschema11-2/
- XSLT 3.0: https://www.w3.org/TR/xslt-30/
- XQuery 3.1: https://www.w3.org/TR/xquery-31/
- Schematron: ISO/IEC 19757-3:2025 (its text has to be bought); grammars: https://github.com/Schematron/schema
- Schematron tests: https://github.com/Schematron/schematron-conformance, https://github.com/ConnectingEurope/eInvoicing-EN16931
- QT3 tests: https://github.com/w3c/qt3tests
- XSD tests: https://github.com/w3c/xsdtests
- XML tests: https://www.w3.org/XML/Test/
- XSLT tests: https://github.com/w3c/xslt30-test

## Architecture in one paragraph

`nimloth-xdm` (no deps) ← `nimloth-xml`, `nimloth-functions` ← `nimloth-xpath` ←
`nimloth-xsd` ← `nimloth-xslt`, `nimloth-xquery` ← `nimloth-schematron` (on `nimloth-xslt` only) ← `nimloth` (facade) ← `nimloth-cli`, `nimloth-wasm`, tools. XDM is language-neutral. Functions get
the dynamic context through the `FunctionContext` trait. XPath pipeline:
lexer → parser (names resolved against the static context) → AST → compiler
(variables → slots, functions → registry, constant folding) → IR →
tree-walking evaluator. Details: docs/architecture.md; decisions: docs/decisions/.

## Workflow

After each meaningful increment:

1. `cargo fmt --all`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (includes doctests)
4. `cargo doc --workspace --no-deps`
5. Dependency check (rule 1)
6. Run QT3 when behaviour changed: `cargo run --release -p qt3-runner`,
   for XQuery with `-- --xquery`
   (after schema changes `cargo run --release -p xsd-runner`, also with `-- --streaming`, which must
   report no failure without a known reason; the same for changes of the XML
   parser and `cargo run --release -p xml-runner`, and for everything that
   stylesheets use `cargo run --release -p xslt-runner`, also with `-- --streaming`,
   and after changes of Schematron `cargo run --release -p schematron-runner`)
   and the fuzzer after parser/evaluator changes:
   `cargo run --release -p nimloth-fuzz -- 400000 <seed>` (must report no problems);
   after schema changes also `-- schema 60000 <seed>`, after XInclude changes `-- xinclude 200000 <seed>`, after XSLT changes `-- xslt 100000 <seed>` and `-- streaming 200000 <seed>`, after XQuery changes `-- xquery 200000 <seed>`, after changes of Schematron or patterns `-- schematron 40000 <seed>`, after changes of indexes `-- joins 200000 <seed>`, after new functions or
   operators add them to `tools/fuzz/src/steps.rs` and run `-- steps`
   (report in `tests/conformance/reports/`, gitignored) and update CONFORMANCE.md
   After changes of `crates/nimloth-wasm`, the stack or anything that uses threads, files or
   the clock: `node crates/nimloth-wasm/build.mjs` and
   `node --expose-gc crates/nimloth-wasm/test/run.mjs`, and `node tools/wasm/bare.mjs` for `wasm32-unknown-unknown`; the Rust tests and the suites also run as
   WebAssembly (tools/wasm/README.md).
   `.github/workflows/` runs steps 1 to 5 and the fuzzer for every push, and the
   suites weekly or on demand.
7. Update ROADMAP.md, docs/implementation-plan.md and CHANGELOG.md

Every feature needs positive, negative, edge-case and error-code tests.
Recursive code must either be iterative or check the measured stack budget
(`nimloth_xdm::stack::StackGuard`); tests in `tests/integration/tests/limits.rs`
run on 2 MiB test threads and catch regressions. Keep frames of recursive
functions small (delegate match arms to helper methods). Python or other
scripted edits on Windows must write UTF-8 with `\n` line endings.
Work that grows with a value must take steps from the `WorkBudget`
(`nimloth-xdm/src/budget.rs`, ADR 0014); handlers of errors must pass on those of
the category `Limit`.
Put specification references in comments where behaviour is subtle.

## Licenses

MIT OR Apache-2.0. Data of others (Unicode, W3C, IANA) is listed in
THIRD-PARTY.md; add an entry with every new table or file of that kind.

## Where things are

- For users: README.md, `docs/guide.md` (its examples are tests), `crates/nimloth/examples/`; the README.md of every crate is
  tested as well. Copies of the licenses in the crates must equal those in the root (`tests/integration/tests/packages.rs`)
- Options (`ParseOptions`, `OutputParams`, `EvaluationLimits`, `ValidationOptions`) are `#[non_exhaustive]`: a new field needs a
  method of the same name
- Error codes and `Error` type: `crates/nimloth-xdm/src/error.rs`
- Atomic types, casting, comparison, arithmetic: `crates/nimloth-xdm/src/atomic/`
- Node store and axes: `crates/nimloth-xdm/src/node/` (nodes that a host gives to a new way of starting an evaluation need
  `detached`, ADR 0038)
- XML parser: `crates/nimloth-xml/src/parser/` (DTDs: `dtd.rs`,
  validation: `validity.rs` and `content_model.rs`, ADR 0020; encodings: `src/decode.rs` and
  `src/encodings/`, tables
  generated by `tools/unicode-gen`); external
  entities: `crates/nimloth-xml/src/resolver.rs` (ADR 0015); XInclude: `src/xinclude.rs` and
  `src/xinclude/pointer.rs` (ADR 0027)
- Version of XML that expressions follow (ADR 0026): `XmlVersion` in
  `crates/nimloth-xdm/src/chars.rs`; use `allows` of the one in the context instead of
  `is_xml_char` wherever strings come into being
- Built-in functions: `crates/nimloth-functions/src/builtins/` (register in `mod.rs`;
  list of all spec function names in `known.rs`)
- XPath grammar: `crates/nimloth-xpath/src/parser/`; IR/compiler: `src/compile/`;
  evaluator: `src/eval/` (small expressions without it: `short.rs`, which must take the same steps; first items without the rest: `stream.rs`, ADR 0021; positions
  that are the same for all items: `places.rs`; streamed documents:
  `reading.rs`, ADR 0031; indexes:
  `index.rs`, `order.rs`, `beside.rs` and `src/compile/keys.rs`, for template rules `src/requirement.rs` and `crates/nimloth-xslt/src/run/candidates.rs`, ADR 0029; functions that cannot see the focus are listed there)
- Regex engine: `crates/nimloth-functions/src/regex/`; Unicode tables:
  `crates/nimloth-functions/src/unicode/` (regenerate with `tools/unicode-gen`)
- Time zones: `crates/nimloth-functions/src/zones/` (also generated by
  `tools/unicode-gen`, ADR 0017); names and number words of languages:
  `crates/nimloth-functions/src/languages/` (likewise, ADR 0018)
- Collations: `crates/nimloth-functions/src/collation.rs`, `uca.rs` and `tailoring.rs`
  (languages; rules generated by `tools/unicode-gen`, ADR 0019); resources:
  `crates/nimloth-functions/src/resources.rs`; serializer:
  `crates/nimloth-xml/src/output.rs`
- XML Schema: `crates/nimloth-xsd/src/`: `loader.rs` (documents, include/import/
  redefine/override), `syntax.rs` (schema for schemas), `build/` (components and
  their constraints), `content.rs` (content models, UPA, restriction),
  `schemas.xsd` (built-in components for schema documents), `facets.rs`, `identity.rs`, `assertion.rs`, `validate.rs`. The data model only
  knows `SchemaType` and the `SchemaComponents` trait (`nimloth-xdm/src/schema.rs`)
- XSLT: `crates/nimloth-xslt/src/` (ADR 0022): `loader.rs` (modules, static
  expressions), `syntax.rs` (which elements and attributes there are), `compile/`
  (declarations, instructions, patterns, packages; `stream/`: streamability, ADR 0030) to `ir.rs`, `run/` (execution;
  `trees.rs`: what was computed for a tree, as long as the tree is there),
  `output.rs` (result documents), `transform.rs` (API), `function.rs`
  (`fn:transform`), `home.rs` (function items that leave a transformation)
- XQuery (ADR 0023): the expressions are in `crates/nimloth-xpath/src/` (`ast/query.rs`,
  `parser/{prolog,flwor,construct}.rs`, `compile/query.rs`, `eval/{query,construct}.rs`);
  modules and the API in `crates/nimloth-xquery/src/`: `query.rs` (API), `compile.rs`
  (modules, imports), `run.rs` (variables, functions), `options.rs` (serialization),
  `schemas.rs`, `function.rs` (`fn:load-xquery-module`), `home.rs`
- Schematron (ADR 0033): `crates/nimloth-schematron/src/`: `load.rs` (documents, inclusions, parameters), `model.rs` (what a
  schema says), `sheet.rs` (the stylesheet for a pattern), `schema.rs` (API), `report.rs` (findings, SVRL); together with XML Schema:
  `crates/nimloth/src/validator.rs`
- Profiles of stylesheets and rules: `crates/nimloth-xslt/src/profile.rs`; nodes by name: `ByName` in `crates/nimloth-xdm/src/node/document.rs`
- Streaming (ADR 0031): nodes `crates/nimloth-xdm/src/node/stream.rs`; one pass for several branches `crates/nimloth-xpath/src/eval/joint.rs` and `crates/nimloth-xslt/src/run/fork.rs`, going back for them `node/tape.rs`; validation `crates/nimloth-xsd/src/reading.rs`, with the validator of `validate.rs` and
  `identity/checker.rs`; reading `crates/nimloth-xml/src/feed.rs`
  and `src/parser/pull.rs`; paths `crates/nimloth-xpath/src/eval/reading.rs`; instructions and accumulators
  `crates/nimloth-xslt/src/run/stream.rs`; writing in parts `TreeSink` in `node/construct.rs`, `PartWriter` in
  `crates/nimloth-xml/src/output.rs`, with indentation in `output/layout.rs` and sequences and JSON in `output/items.rs`
  (values in parts: `crates/nimloth-xpath/src/eval/parts.rs`, `ItemFlow` in `crates/nimloth-xslt/src/output.rs`). Content can be read once: evaluate what looks at nodes twice with `Documents::together` or
  `without_reading`
- Maps: `crates/nimloth-xdm/src/map.rs` (ADR 0024); arrays: `src/array.rs` (ADR 0028); construction of trees for XSLT and
  XQuery: `crates/nimloth-xdm/src/node/construct.rs`
- WebAssembly (ADR 0025): `crates/nimloth-wasm/`: `src/session.rs` (requests), `src/convert.rs`
  (values), `src/host.rs` and `js/streams.js` (documents and results in pieces, ADR 0032), `src/functions.rs` and `js/host.js` (functions of scripts, ADR 0035), `src/wire.rs` and `js/wire.js` (format), `js/nimloth.js` and `js/nimloth.d.ts` (API),
  `js/wasi.js` (what the standard library needs), `test/{suite,streams,functions}.mjs`; a new option needs a place in
  the session, the types and the tests. One stack for nested programs:
  `nimloth_xdm::stack::on_this_stack`
- Language server (ADR 0037): `crates/nimloth-cli/src/lsp/`: `mod.rs` (protocol, when to check), `check.rs` (errors and their places), `scan.rs`
  (XML that is not complete), `project.rs` (documents and how they refer to each other), `names.rs`, `complete.rs`, `query.rs`, `scopes.rs` (variables of expressions,
  and what in a text is one). What it needs from the
  crates: `nimloth::editor`, not promised. Extension for VS Code: `editors/vscode/` (its README.md has the test; run it after changes of either)
- What hosts give to evaluations (ADR 0034, for other programs than expressions 0035): `crates/nimloth-functions/src/clock.rs` (time) and `src/host.rs` (functions that are only
  declared); analysis of expressions: `crates/nimloth-xpath/src/uses.rs`. The facade has features for XSD, XSLT, XQuery and Schematron: what
  needs them there has a `cfg`. `tests/integration/tests/step_counts.rs` is a promise: do not change its numbers in a patch version, and list every change in CHANGELOG.md (example, before, now, reason)
- Security review and limits: `docs/security.md`
- Next tasks: `docs/implementation-plan.md`
- Releases: `docs/releasing.md`, `.github/workflows/release.yml`; changes before 0.1.0: `docs/development-log.md`
