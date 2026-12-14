# Changelog

All notable user-visible changes. Format: Keep a Changelog; versions follow SemVer.

## [Unreleased]

### Added
- Cargo workspace with zero third-party dependencies and `forbid(unsafe_code)`.
- `pegnix-xdm`: XDM items and sequences, arena node store with all axes,
  atomic types (string family, boolean, integer family, decimal, float, double,
  anyURI, QName, untypedAtomic), casting, comparison, arithmetic, sequence types,
  structured errors with W3C codes and locations.
- `pegnix-xml`: XML 1.0 + Namespaces parser (UTF-8/16, Latin-1, ASCII; internal
  DTD entities and attribute defaults; security limits) and a basic serializer.
- `pegnix-functions`: function registry, conversion rules and 87 built-in
  `fn:`/`math:` functions (117 arity signatures); HTML ASCII case-insensitive collation.
- `pegnix-xpath`: XPath 3.1 lexer, parser, compiler with constant folding,
  evaluator; `--explain` rendering.
- `pegnix` facade: `Document`, `XPath`, `XPath::builder()`, `Expression::context()`.
- `pegnix` CLI: `pegnix xpath` with files, stdin, namespaces, variables, `--explain`.
- QT3 conformance runner and benchmark harness.
