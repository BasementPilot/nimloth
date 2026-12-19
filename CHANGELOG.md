# Changelog

All notable user-visible changes. Format: Keep a Changelog; versions follow SemVer.

## [Unreleased]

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

### Changed

- Parsing takes about 30 % less time, streamed transformations about 25 %. `fn:key` no longer takes time for each node that it
  finds, if it looks for one value in a whole document.
- JavaScript: the module is compiled for speed. It needs 40 to 50 % less time and is larger (7.8 MB, 3.0 MB with gzip).
- JavaScript: `system-property('xsl:supports-streaming')` is `yes` with the option `checkStreamability`.
- JavaScript: calls during a transformation of the same instance, from a function that it calls, are the error `NMLT0005`.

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

[Unreleased]: https://github.com/BasementPilot/nimloth/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/BasementPilot/nimloth/releases/tag/v0.1.0
