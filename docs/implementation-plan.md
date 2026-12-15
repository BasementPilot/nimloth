# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

Milestones 0 to 9 are done, except for measuring XML Schema with the W3C XSD
test suite (https://github.com/w3c/xsdtests): the maintainer has to approve
the download; then write `tools/xsd-runner` like the QT3 runner and resolve
what it finds. The next large step after that is a language project (XSLT or
XQuery). The queue below improves what exists.

## Queue

1. Cancellation or a step budget for whole evaluations (docs/security.md,
   "Left to the host").
2. Exact UCA (DUCET) collation once `allkeys.txt` is available to
   `tools/unicode-gen` (replaces the fallback of ADR 0011).
3. IANA time zone data for the `$place` argument of `format-dateTime`.
4. External parsed entities through `ResourceResolver`, opt-in.
5. Components of the schema for schemas, so that schemas can refer to
   elements and types of the XSD namespace.
6. Fully lazy sequences, if measurements justify them.

## Dependencies between tasks

- DUCET tables reuse the generator of ADR 0009.
