# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 9 are done. The next large step is a language project (XSLT
or XQuery), which the maintainer has to start. The queue below improves what
exists.

## Queue

1. Exact UCA (DUCET) collation once `allkeys.txt` is available to
   `tools/unicode-gen` (replaces the fallback of ADR 0011).
2. IANA time zone data for the `$place` argument of `format-dateTime`.
3. External parsed entities through `ResourceResolver`, opt-in.
4. Fully lazy sequences, if measurements justify them.

## Dependencies between tasks

- DUCET tables reuse the generator of ADR 0009.
