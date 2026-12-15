# Changelog

All notable user-visible changes. Format: Keep a Changelog; versions follow SemVer.

## [Unreleased]

### Added (milestone 5)
- Function items: named function references, inline functions with
  closures (capture by value), dynamic function calls, partial application
  with `?`, function coercion, dynamic arrow targets.
- Maps and arrays: constructors (`map{}`, `[]`, `array{}`), lookups (`?key`,
  `?*`, `?(expr)`, unary `?`), `op:same-key` semantics, function, map and
  array sequence types with subtyping.
- Functions: `for-each`, `filter`, `fold-left`, `fold-right`,
  `for-each-pair`, `sort`, `apply`, `function-lookup`, `function-name`,
  `function-arity`, and all `map:` and `array:` functions.
- Adaptive serialization (`serialize_adaptive`), used by the CLI for maps,
  arrays and functions.

### Changed (milestone 5)
- `Item::string_value` and atomization are fallible (FOTY0013/FOTY0014 for
  function items); arrays atomize to their members.
- Casting doubles/floats to decimals yields the exact binary value.

### Fixed (milestone 5)
- Deeply nested arrays, maps and closures are created, compared, printed
  and dropped without recursion; nested function-item calls are bounded by
  the evaluation limits.
- References to clock/timezone-dependent functions are created at run time
  and never constant-folded.

### Added (milestone 3 completion)
- Static type inference for every subexpression; `--explain` shows the types.
- Compile-time reporting of necessarily failing type errors (XPTY0004,
  XPTY0019, XPTY0020), checked by running the real operation on sample values.
- The `//T[P]` → `descendant::T[P]` rewrite now applies to every predicate
  whose static type can never be numeric (e.g. `//book[@price]`).

### Added (milestone 4)
- Arbitrary-precision `xs:integer` and `xs:decimal` (exact `+ - *`).
- All date/time types (dateTime, dateTimeStamp, date, time, gYearMonth, gYear,
  gMonthDay, gDay, gMonth), durations (duration, yearMonthDuration,
  dayTimeDuration), hexBinary and base64Binary: lexical forms, canonical
  forms, complete casting table, comparison and arithmetic.
- Casts to `xs:NMTOKENS`, `xs:IDREFS`, `xs:ENTITIES`.
- Date/time functions: component extraction, `adjust-*-to-timezone`,
  `dateTime`, `parse-ietf-date`, `current-dateTime`/`-date`/`-time`,
  `implicit-timezone`; `sum`/`avg`/`max`/`min` over durations and dates.
- Implicit timezone and fixed current date/time in the dynamic context
  (`Evaluation::implicit_timezone`, `Evaluation::current_date_time`).

### Fixed
- General comparisons cast untyped operands to the other operand's dynamic
  type (not its primitive type).
- `distinct-values` treats equal date/time instants in different timezones
  as equal.
- Casts of integers beyond 128 bits to bounded integer types are range-checked
  correctly; ranges with huge bounds raise XPDY0130 instead of being empty;
  integer position arguments saturate.
- Invalid date/time lexical forms with huge years report FORG0001, not FODT0001.
- QT3 runner: `any-of` with an unevaluable alternative counts as unsupported.
- Stack overflows on deeply nested expressions and long operator chains:
  the parser uses precedence climbing, recursive phases check a measured
  stack budget, and tree walks (serialization, `deep-equal`, `base-uri`) are iterative.
- Implementation limits during evaluation now raise `err:XPDY0130`.
- `xs:numeric`, `xs:error` and `xs:NOTATION` in casts, constructors and sequence types.
- `fn:sum`, `fn:max`, `fn:min` keep (derived) result types correctly.
- Over-long decimal literals are rounded instead of rejected.
- Relative collation URIs are resolved against the static base URI.
- `cast as xs:anyType`/`xs:untyped` raise XPST0051 (was XPST0080);
  `document(...)` in a sequence type raises XPST0003; EQNames in the `xmlns`
  namespace raise XQST0070.
- Entities from an unread external DTD are reported as unsupported, not malformed.
- The CLI accepts expressions starting with `-`.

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
- `xml:base` support in `fn:base-uri`; RFC 3986 reference resolution;
  `fn:resolve-uri`; absolute `file:` document URIs.
- HTML ASCII case-insensitive collation; `math:` functions.
- Lazy handling of range expressions in `count`, `empty`, `exists`,
  `subsequence`, `for` and general comparisons.
- `XPathBuilder::stack_budget`, `EvaluationLimits::max_stack_bytes`, `pegnix::Axis`.
- Mutation fuzzer (`tools/fuzz`).

### Changed
- `E//T[P]` is evaluated as `E/descendant::T[P]` when no predicate depends on
  position (up to 7× faster); hashed `distinct-values`; linear
  `innermost`/`outermost`; leading constant positional predicates on axis
  steps no longer materialize the axis.
