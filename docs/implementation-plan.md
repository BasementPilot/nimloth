# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

**Milestone 5: function items.** Add `Item::Function` (named function
references `fn:abs#1`, inline functions with closures capturing variable
values, partial application with `?`), dynamic function calls, and make
`Item::string_value` fallible (FOTY0014 for function items; FOTY0013 for
atomization). Then maps and arrays (`map{}`, `[]`, `array{}`, lookup `?`,
unary lookup) and the `map:`/`array:` and higher-order `fn:` functions
(`for-each`, `filter`, `fold-left`, `fold-right`, `for-each-pair`, `sort`,
`apply`, `function-lookup`, `function-name`, `function-arity`).
About 2,000 QT3 tests are blocked on these features.

## Queue

1. Regular expression engine (`pegnix-functions/src/regex/`): W3C XSD regex
   dialect + XPath flags; matches/replace/tokenize/analyze-string.
5. Lazy sequences for ranges and paths (fixes QT3 tests over huge ranges).
6. `fn:doc`/`doc-available` through a `FunctionContext` document resolver
   implemented by the facade (keeps functions crate free of XML parsing).
7. `xml:base` (requires RFC 3986 reference resolution) and `resolve-uri`.
8. QT3 runner: `<resource>`, `<collation>`, `<decimal-format>` environments;
   exact `assert-xml`.
9. `xs:error`, `xs:NOTATION` in sequence types.

## Dependencies between tasks

- Picture-string formatting (format-date/time/dateTime/number/integer) shares
  one parser; needs decimal-format support in the static context.
- Function items → HOFs, `sort`, `function-lookup`, map/array functions.
- Maps → `parse-json`, serialization parameters.
