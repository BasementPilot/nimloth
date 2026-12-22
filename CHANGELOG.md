# Changelog

All notable user-visible changes. Format: Keep a Changelog; versions follow SemVer.

## [Unreleased]

## [0.4.0] - 2026-12-22

Validation in practice: XML Schema and Schematron in one call with one report, violations while a document is read, profiles that show what takes
time, and a language server that shows errors in the editor. Rules for electronic invoices take 20 to 74% less time.

Threads that share a document no longer slow each other down, and a search for bugs in all parts corrected many results; they are listed below.

### Breaking changes

- `Violation` has a new field `line`, and its text ends with `(at /a/b, line 7)` where the line is known.
- Errors in schemas have their document and line in `Error::origin`, and no longer the URI in the message.
- In the inner crate `nimloth-xdm`, `Origin` has the new field `expression`: the text of the expression and the place in it.

### Added

- `nimloth lsp`, a language server: editors show errors in stylesheets, rules, schemas, queries and documents while one writes them,
  propose names, go to definitions and show signatures and an outline. See [docs/editors.md](docs/editors.md). An extension for VS Code is
  in `editors/vscode`.
- `StylesheetBuilder::check` and `SchemaBuilder::check` of Schematron give all errors at once, with the place in the expression.
- `Validator` checks a document against an XML Schema and rules of Schematron in one call. Its `ValidationReport` has one list of
  problems with code, message, place and line. JavaScript has the same as `Nimloth.validate`.
- `Schema::assess_reader` finds the violations in a document while it reads it, without having it in memory. In JavaScript:
  `Schema.validateStream` and `validateStreamAsync`, for pieces, files and web streams.
- Schematron: phases with a condition (`when`). With the phase `#ANY`, each document chooses its phase.
- Profiles: `Transformation::profile` and `schematron::Validation::profile` tell how often templates, patterns, functions, variables
  and expressions ran, and how many steps and how much time they took. On the command line and in JavaScript it is the option `profile`.
- Violations of XML Schema have the line also in JavaScript, and on the command line always.
- JavaScript: the report of `Schematron.validate` has the `phase`, the one that a document has chosen.
- `Resources::add_string`: a file whose text is already decoded, so that no encoding matters. `Resources::remove` forgets a document, text or reader.

### Changed

- Threads that use the same document no longer wait for each other. With 16 threads, expressions on a shared document run 2 to 13 times
  as often in a second as before, and validation against XML Schema twice as often.
- Predicates and conditions that ask for nodes stop at the first one: `b[following-sibling::b]`, `[../b]`, `xsl:if test="preceding::b"`, and
  patterns with them. With many nodes the time no longer grows with the square of the input, and expressions with such predicates take fewer steps.
- Documents keep a list of their nodes by name once many are looked for. Rules for electronic invoices (EN 16931) take 36 to 74% less
  time on large invoices and 20 to 37% less on small ones.
- Arithmetic and comparisons of single values no longer copy them: calculations over many numbers take up to 45% less time,
  predicates such as `[@price > 50]` up to 33%.
- The number of steps of these XPath expressions is smaller than in 0.3.0, so limits that were enough for them still are. The others that we
  compared take the same: 29,957 expressions of the test suites, and 370 more, most with values of five sizes. Long rows such as
  `$u + $u + …` with n operators still take 2n + 1 steps. For the document of `tests/integration/tests/step_counts.rs` with three `item`,
  and for one with 100 elements `e` that have a child `f`:

  | Expression | 0.3.0 | 0.4.0 | Reason |
  |---|---:|---:|---|
  | `//item[@id]` | 29 | 20 | a predicate that asks for nodes stops at the first one |
  | `//item[following-sibling::item]` | 26 | 20 | the same; with 100 elements `e` it is 5,254 and 202 |
  | `//item[../wanted]` | 44 | 35 | the same, now also for paths that go up or aside first |
  | `exists(../order)` | 3 | 1 | the same for conditions, `exists`, `empty`, `some` and `every` |
  | `//e` with 100 `e` | 204 | 103 | elements and attributes are found by their name in documents that are not small |
  | `//zz` in the same document | 204 | 3 | the same |
  | `distinct-values((1 to 100) ! (1 + . div 1000000000000000000))` | 5,954 | 1,004 | numbers that are almost equal are no longer compared with each other |
  | `distinct-values((1.2, 1.2000000000000001))`, compiling it | 32 | 31 | the same |

### Fixed

- `nimloth validate` with a schema and rules prints the violations of the schema even if a rule raises an error because of them.
- Errors in documents that a schema of Schematron includes have the right line.
- JavaScript: an error in an expression of a stylesheet has the line in the stylesheet, not that in the expression.
- XQuery: the declared type of a result counts also if a function without one ends with the call (`local:f` calls `local:g` as
  its last step). Before, the value came out unconverted and unchecked.
- References such as `compare#2` and calls with `?` keep the default collation, base URI and namespaces of the place where they are written,
  also when another module calls them. Functions passed as an argument have the signature that the parameter asks for.
- Dates and times: fractions of a second just before a full minute, times plus whole days, many digits in `fn:parse-ietf-date`. A
  current time without a time zone gets the implicit one.
- Numbers: decimals become `xs:float` in one step, `fn:round` and `fn:subsequence` just below a half, comparisons of ranges with one
  number, grouping of numbers that are almost equal. Decimals have at most the documented number of fractional digits; results
  that are smaller become 0.
- Regular expressions: empty groups before others in `fn:analyze-string`. JSON: escaped keys in `fn:xml-to-json`, white space that only
  Unicode knows.
- Serialization: white space with `indent`, carriage returns in CDATA sections, separators between items, namespace nodes.
- XSLT: `xsl:break` and `xsl:next-iteration` beside `xsl:on-empty`, errors of global variables in `xsl:try`, patterns with
  `descendant-or-self::` for attributes, `xsl:merge` and `xsl:evaluate` in packages, `new-each-time` together with `cache`,
  positions in filtered patterns, arrays with the built-in rules. Patterns with `intersect`, `except`, positions or paths from the root in
  parentheses match what the same expression selects, also below elements without a document node, and if a path in the middle of them starts at the root: `y/(//c) except z`.
  Package versions such as `2.0-beta.*` are valid in ranges.
- XSLT: two attributes with the same prefix and different namespaces could come out as one namespace or as XML that is not well-formed.
- XSLT: `current-grouping-key()` and `current-merge-key()` of untyped values are strings. Static expressions have neither the default collation
  nor the backwards compatibility of the stylesheet. Sort keys are in the unnamed mode, and attribute sets do not see a merge group.
  `xsl:accept` leaves parameters alone, and overriding parameters need not be required.
- Results in parts with `doctype-system` or `standalone` raise `SEPM0004` for text beside the element, instead of writing it.
- Positions beyond 2^53 and, in WebAssembly, beyond 2^32: `(1 to 5000000000)[5000000000]`.
- XML Schema: identity constraints with `xsi:nil`, fixed and default values of empty elements, an empty `xsi:schemaLocation`. Restrictions of
  `xs:all` groups with more than about 12 elements are no longer "too complex". Schemas with `vc:` attributes keep lines and base URIs.
  Documents from a resolver that have no URI can include each other in a circle, come twice, and have `xml:base`.
- Schematron: variables that hide others. Which one a name means is decided where it is written.
- XML: `fn:parse-xml-fragment` checks the text declaration. Collections of a directory have valid URIs, and
  `fn:uri-collection` knows directories. Collections that are replaced do not bring back documents that were removed.
- XML Schema: elements with `xsi:nil` whose type is abstract are not valid. `xs:override` replaces what is in an `xs:redefine`, and does not reach
  the document that is redefined. Schematron: a variable that is declared twice with two prefixes for one namespace is an error.
- Type tests of functions such as `concat#2000000000` and of partial applications in many levels ended the program.
- Memory: functions that programs pass to each other no longer keep them in memory for good. Rules of Schematron do not start
  a thread for each pattern.
- Input of a host that has no end is given up when the steps are used up or the work is cancelled. A panic of a host function that the host
  catches does not leave the thread with less stack.
- The program `nimloth`: files that cannot be read are the exit code 3 everywhere. On Windows, a copy of the input with the same
  times is not taken for the input.
- XSLT: `start-at="+5"` is an error.
- When a budget ends at a variable that an inline function uses from outside, the error names the body of the function. Its place was empty.
- JavaScript: the option `htmlVersion` of `transform`, dates beyond the year 9999, files given as strings that name another encoding, views of
  any type as one piece of a stream. Results are freed if a handler such as `onMessage` throws.

These took time with the square of the input, or steps that nobody counted: names of attributes, `fn:remove` and `array:remove` at the ends,
`map:merge` with `combine`, groups of near numbers, long pictures, `xsl:number` with many names, constructors with many namespaces, string
constructors with many parts, queries with many functions or variables (whose memory grew in the same way), many static variables, packages
that are used again and again, patterns with several `//`, and values with a type that grow by one item at a time. Steps that were not
counted before count now, so that very large input of these kinds can reach a limit earlier.

## [0.3.0] - 2026-12-20

Functions of the host program in stylesheets, queries, Schematron and JavaScript, and much more speed: stylesheets are 1.3 to 2.7 times as
fast, parsing takes 45% less time, and several kinds of expressions no longer take time with the square of the input.

### Breaking changes

None for the crate `nimloth`, the program and the JavaScript API. In the inner crates, whose interfaces are not promised:

- `nimloth-functions`: `FunctionContext::decimal_format` returns a reference.
- `nimloth-xml`: `PartWriter` collects its output. Instead of `write` and `finish` it has `part`, `end`, `take_text` and `take_bytes`.

### Added

- XSLT, XQuery and Schematron: functions of the host program. `function` of their builders takes a closure, `declare_function` a
  signature whose calls every run answers with a `SharedFunctionHost` (`Transformation::functions`, `Execution::functions`,
  `Validation::functions`). Errors come out unchanged, and programs can catch them.
- JavaScript: the option `functions` makes functions callable from XPath, XSLT, XQuery and Schematron. `streamAsync` waits for
  promises. What a function throws is the `cause` of the error.
- JavaScript: `compileSchematron` has the option `namespaces`, for the names of functions.
- XSLT: `Transformation::text_results` keeps results only as text. They are serialized while they are made, without a tree. The
  program `nimloth` uses it.
- `Error::limit_kind` tells which limit was exceeded: the steps of the budget, the depth or another one.
- `Expression::external_variables`: the external variables that an expression reads.
- `FunctionCall::index`: which of the declared functions is called, without comparing names.

### Changed

- Rows of `+`, `-`, `*`, `div`, `idiv` and `mod`, of `and`, `or`, `||` and `|` can have any length. More than 200 operators were
  the error `nmlt:NMLT0001`, in debug builds sometimes 60. The steps for such rows with more than 32 operators can be fewer.
- Parsing to a tree takes 45% less time, and the tree of a document a third less memory
  ([performance.md](docs/performance.md)).
- `fn:replace`, `fn:tokenize` and `fn:matches` are faster with expressions of plain characters, such as `', '` or `[0-9]`, and
  `fn:format-number` with the same picture again.
- Stylesheets are 1.3 to 2.7 times as fast, depending on what they do: copies, tables and rules most, groups least. The results are
  the same ([performance.md](docs/performance.md)).
- The time for these no longer grows with the square of the input: comparisons with `preceding-sibling::a/@b` and the other axes beside a
  node, `count(preceding::a)`, `a[$i]` in a loop, `fn:index-of` with the same sequence, `fn:path`, and sequences that get one more item again and
  again. With 4,000 rows that is 20 to 1,000 times as fast ([performance.md](docs/performance.md)). Except for growing sequences, the
  steps are fewer as well.
- Stylesheets with many template rules for the same elements that differ in a condition, such as `field[@type = 'date']`, find the
  right one without trying all of them.
- The programs of releases are optimized over the borders of crates.

### Fixed

- XSLT: the pattern `document-node()` in parentheses, such as `(document-node())`, matched nothing.
- The guide said that the crate has no features.

## [0.2.0] - 2026-12-19

Functions, time and errors of the host program for XPath, ISO Schematron, streaming in JavaScript, and more speed. The packages for Rust
and JavaScript have the same version again.

### Breaking changes

In the crate `nimloth`:

- An `Evaluation` (what `Expression::context` returns) cannot be moved to or shared with another thread any more, because it can borrow data of
  the caller. Send the `Expression` or a reference to it instead, and call `context` in the thread that evaluates.

None for the program and the JavaScript API. In the inner crates, whose interfaces are not promised:

- `nimloth-functions`: `FunctionContext::current_date_time` is now `clock().now()?`.
- `nimloth-xpath`: `ProgramContext::now` is now `clock`.

### Added

- The package for JavaScript is on npm: `npm install nimloth`. Its first version there is 0.1.1, with the code of
  Nimloth 0.1.0.
- JavaScript: `Stylesheet.stream` and `Stylesheet.streamAsync` transform documents while they are read and pass results on while
  they are made, so that both can be larger than the memory. `streamAsync` takes web streams and needs an engine with
  Promise Integration for WebAssembly (`canStreamAsync`).
- ISO Schematron: `nimloth::schematron` validates documents with phases, abstract patterns and rules, diagnostics, and functions
  and keys of XSLT, and writes reports in SVRL. On the command line it is `nimloth validate --schematron rules.sch`, in JavaScript
  `compileSchematron`. For all 1,203 tests and examples of the European rules for electronic invoices (EN 16931) it finds the same as
  the published stylesheets.
- XPath: functions that every evaluation answers itself, with borrowed data (`XPathBuilder::declare_function`, `Evaluation::functions`,
  `FunctionHost`). Errors of other libraries go through an evaluation unchanged (`Error::with_source`, `Error::source_as`).
- XPath: `XPathBuilder::block_function` takes functions away, `Expression::function_uses` lists the functions that an expression names with
  the literals among their arguments, and `Expression::static_type` gives the type of the result as a `SequenceType`.
- `without_clock` for expressions, queries and stylesheets: then what needs the current time is the error `XPDY0002`.
- The features `xsd`, `xslt`, `xquery` and `schematron` of the crate `nimloth`. All are on by default; without them there are XML and XPath.
- The number of steps that XPath expressions take is stable within a minor version, from 0.2 on (see the guide).

### Changed

- Parsing takes about 30 % less time, streamed transformations about 25 %. `fn:key` no longer takes time for each node that it
  finds, if it looks for one value in a whole document.
- JavaScript: the module is compiled for speed. It needs 40 to 50 % less time and is larger (7.8 MB, 3.0 MB with gzip).
- JavaScript: `system-property('xsl:supports-streaming')` is `yes` with the option `checkStreamability`.
- JavaScript: calls during a transformation of the same instance, from a function that it calls, are the error `NMLT0005`.

### Fixed

- The system clock is only read if an expression needs the time. On `wasm32-unknown-unknown`, which has none, every evaluation without a fixed time
  panicked; now only what needs the time is an error (`XPDY0002`).

## [0.1.0] - 2026-12-18

The first release. It has no dependencies and no `unsafe` code, and needs Rust 1.85.

- **XPath 3.1** with the whole function library, types of schemas, and functions written in Rust. Every applicable test of
  the W3C suite QT3 passes.
- **XQuery 3.1** with all optional features except static typing. Every applicable test of QT3 passes.
- **XSLT 3.0** with packages, schemas and streaming: documents and results can be larger than the memory. 99.3 % of the
  applicable tests of the W3C suite pass.
- **XML Schema 1.1**: validation of documents, also while they are streamed, and typed data for all three languages. 99.4 %
  of the applicable tests of the W3C suite pass.
- **XML** 1.0 and 1.1 with namespaces, DTD validation, XInclude, and serialization as XML, HTML, XHTML, JSON and text.
- **Limits** for depth, size and work, and cancellation, for input that is not trusted. Files and the network are closed
  unless the host opens them.
- The program `nimloth` for the command line, and a package for JavaScript (WebAssembly) for browsers, Node.js, Deno and Bun.

[CONFORMANCE.md](CONFORMANCE.md) lists the known limitations. How Nimloth got here is in the
[development log](docs/development-log.md).

[Unreleased]: https://github.com/BasementPilot/nimloth/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/BasementPilot/nimloth/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/BasementPilot/nimloth/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/BasementPilot/nimloth/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/BasementPilot/nimloth/releases/tag/v0.1.0
