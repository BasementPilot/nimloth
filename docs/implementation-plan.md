# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

**Milestone 6: regular expressions.** Implement a native engine for the
XSD/XPath regex dialect (F&O §5.6: character class subtraction, `\p{..}`
categories and blocks, multi-character escapes, flags `s m i x q`) in
`pegnix-functions/src/regex/`, then `matches`, `replace`, `tokenize`
(1- and 2-argument forms) and `analyze-string`. About 1,500 QT3 tests wait
on these four functions. Unicode category data must come from the official
Unicode data files (licensing permits) and be generated into Rust tables by
a small in-repo tool, not a third-party crate.

## Queue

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
