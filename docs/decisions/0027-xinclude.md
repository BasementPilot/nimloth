# 0027: XInclude as a second step after parsing

Status: accepted (2026-12-16)

## Context

Documents that consist of several files use external entities or XInclude 1.1. Entities
work (ADR 0015); XInclude works in documents without a DTD, includes parts and
texts, and has fallbacks. The specification describes it as a transformation of
one infoset to another, and leaves open when that happens.

## Decision

- `ParseOptions::xinclude` asks for it, and everything that is included comes from the
  `ResourceResolver` of the same options: whoever decides about entities decides about
  inclusions. The default is to leave `xi:include` elements as they are.
- The parser builds the document first. If it has elements of the XInclude namespace,
  a second one is built from it (`crates/nimloth-xml/src/xinclude.rs`). Validation against a
  DTD comes before that, and events are those of the document itself. Documents without such
  elements cost one look at their names.
- An included document is processed on its own before it is copied, because pointers refer
  to the result of its inclusions (§4.2). It is kept for further inclusions. A
  document that is asked for again while it is in progress includes itself, whatever the
  pointers are: that is the error of §4.2.7.
- References within the same document refer to its source, so the order of inclusions does not
  matter. Here the pointers that led to a place are recorded, and the same one again is the
  error.
- Copying uses a list of open places instead of recursion, as fallbacks can be as deep as a
  document. Nested documents are recursive and limited.
- The limits for entities apply: the number of inclusions, the size of what they load and add,
  and the levels of documents that include each other.
- Expressions: `Resources::set_xinclude` applies to the documents that `fn:doc`,
  `fn:document` and `fn:collection` read. Stylesheets, schemas and modules are programs, and
  `xi:include` in them can be meant for the result, so they stay as they are. So does
  what `fn:parse-xml` gets, which the program has itself.
- Wrong inclusions have a code of their own, `nmlt:NMLT0009`: the documents can be
  well-formed.
- `xinclude_fixup: false` leaves out `xml:base` and `xml:lang`, which many schemas do not
  permit. The specification allows this (§4.7). Base URIs stay right, as the data model
  can record them without attributes; the language is lost.

## Consequences

- Both documents are in memory for a moment.
- Pointers are IDs and `element()`, which the specification requires. A scheme with XPath would
  need the XPath engine, which depends on the parser.
- `parse` with another media type than XML or text has no support and uses the fallback.
