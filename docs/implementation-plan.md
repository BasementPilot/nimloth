# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 8 are done. The next large step is a language or schema
project (XML Schema would unlock the 142 schema-aware QT3 tests); it needs a
decision by the maintainer. The queue below improves what exists.

## Queue

1. Cancellation or a step budget for whole evaluations (docs/security.md,
   "Left to the host").
2. Exact UCA (DUCET) collation once `allkeys.txt` is available to
   `tools/unicode-gen` (replaces the fallback of ADR 0011).
3. IANA time zone data for the `$place` argument of `format-dateTime`.
4. External parsed entities through `ResourceResolver`, opt-in.
5. Fully lazy sequences, if measurements justify them.

## Dependencies between tasks

- DUCET tables reuse the generator of ADR 0009.
