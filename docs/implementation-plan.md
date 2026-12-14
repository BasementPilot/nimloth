# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

**Date/time and duration types (milestone 4).** Add to `pegnix-xdm/src/atomic/`:
`xs:date`, `xs:time`, `xs:dateTime`, `xs:dateTimeStamp`, `xs:duration`,
`xs:yearMonthDuration`, `xs:dayTimeDuration`, `xs:g*` types — lexical parsing,
canonical forms, timezones, comparison (with implicit timezone from the
dynamic context), arithmetic (F&O §8–9), casting table entries. Then the
component-extraction functions and `current-dateTime()` (stable per
evaluation, stored in `DynamicContext`). This unlocks ~1,500 QT3 tests
currently reported as unsupported.

## Queue

1. hexBinary/base64Binary (small; ~190 unsupported tests).
2. Arbitrary-precision `Integer` (replace i128 inside `atomic/integer.rs`),
   then widen `Decimal`.
3. Milestone 5: function items, named function references
   (`fn#2`, ~480 unsupported tests), inline functions with closures (capture
   slots), dynamic calls, partial application, maps and arrays, lookups.
   Make `Item::string_value` fallible.
4. Regular expression engine (`pegnix-functions/src/regex/`): W3C XSD regex
   dialect + XPath flags; matches/replace/tokenize/analyze-string.
5. Lazy sequences for ranges and paths (fixes QT3 tests over huge ranges).
6. `fn:doc`/`doc-available` through a `FunctionContext` document resolver
   implemented by the facade (keeps functions crate free of XML parsing).
7. `xml:base` (requires RFC 3986 reference resolution) and `resolve-uri`.
8. QT3 runner: `<resource>`, `<collation>`, `<decimal-format>` environments;
   exact `assert-xml`.
9. `xs:error`, `xs:NOTATION` in sequence types.

## Dependencies between tasks

- Date/time → current-dateTime, format-date, avg/sum over durations.
- Function items → HOFs, `sort`, `function-lookup`, map/array functions.
- Maps → `parse-json`, serialization parameters.
