# 0031: Nodes that are read when they are needed

Status: accepted (2026-12-16)

## Context

Stylesheets for documents larger than the memory declare modes and instructions to be streamable
(XSLT 3.0 §18, §19). The analysis of ADR 0030 says whether they are. What was missing is an
execution that never has the whole document, and results that do not stay in memory either.

A second engine for streamed constructs would have to repeat every rule of the first one. The
aim is the same evaluator and the same results, with only the nodes being different.

## Decision

**Lazy nodes** (`pegnix-xdm/src/node/stream.rs`). Every open element of a streamed document is the top
of a small tree of its own, with its attributes and a link to its parent. Its content is not there
yet. Two things can be done with it:

- `Node::read_children` passes the children one by one. When the next one is wanted, the one before
  is skipped if nobody has it any more, and completed in memory if somebody does.
- Any other access, such as `children()` or the string value, reads the content into memory first. Code
  that knows nothing about streaming gets the right result and only uses more memory.

The content can be started once. A second start is the error `PGNX0002`, which sticks to the document
so that nothing computed from it counts. It is a safety net: no test and no
stylesheet of the fuzzer gets there.

**Reading** (`pegnix-xml/src/feed.rs`, `parser/pull.rs`). `DocumentReader` runs the parser over a window of the
text, item by item. UTF-8, UTF-16 and encodings with one byte for each character are decoded in pieces.

**Expressions** (`pegnix-xpath/src/eval/reading.rs`). Steps down from a node that is unread become a set of
paths that are followed at the same time, so one pass finds what `b/c | .//d` selects. The items are
passed on one by one. Where other nodes are looked for inside of one that was selected
(`//section`), what is done with it finds its content in memory. `E[2]` ends the search after the second
node, `head`, `exists` and `=` at the first item that decides. Predicates never read ahead of the content.
`PathReader` is the same with control the other way round, to read several documents alternately.

**Instructions** (`pegnix-xslt/src/run/stream.rs`). `xsl:for-each`, `xsl:iterate`, `xsl:apply-templates`,
`xsl:copy-of`, grouping by adjacent items and by patterns, and `xsl:merge` take items as they come. Accumulators
are computed when nodes are entered and left, also for those that nobody asks for.

**Results**. `Transformation::write_results` gives a place to write to. Trees pass on what is complete
(`TreeSink`), and `PartWriter` serializes it with the same code as a whole document.

**When**. A document is streamed if the stylesheet asks for it, everything that it declares to be streamable is
so by the analysis, the document comes from a reader or a file (`Resources::add_reader`,
`allow_file_access`), and no option needs all of it (XInclude, leaving out entities, validation). Otherwise it is
read into memory as before. `Outcome::streamed_documents` tells which it was. The principal source is
streamed with `Transformation::source_uri`; there is no global context item then.

## What stays in memory

- The content that several branches of `xsl:fork`, or several entries of a map constructor or `xsl:map`, go
  through. Running them alternately needs a thread or a coroutine for each branch, and Pegnix has
  neither without changing the evaluator or giving up WebAssembly without threads.
- The ancestors of the current node with their attributes, one group of `xsl:for-each-group` or `xsl:merge`, and
  what copies and variables have.
- All groups if the stylesheet uses `last()` anywhere.
- Results that have to be complete: other methods than `xml` and `text`, with indentation, a document
  type declaration, `standalone`, an item separator or validation, and everything within `xsl:try`.

As §19.10 asks for streaming in every guaranteed-streamable construct, and the branches of `xsl:fork` are
not, `system-property('xsl:supports-streaming')` stays `no`.

## Consequences

- A copy of a document without some elements takes 9 MB of memory for an input of 137 MB and for one of 697 MB. In
  memory, the first takes 1.1 GB. The time is 1.5 to 3.5 times that of the execution in
  memory, as nodes are created one by one.
- Errors later in a document are not found if nothing more of it is needed, for example after `xsl:break`.
- After an error, parts of the results may have been written.
- `xslt-runner -- --streaming` streams the documents of the suite. Both runs of the suite also write every
  result in the smallest parts and compare the bytes. The fuzzer (`-- streaming`) makes stylesheets that are
  streamable and compares them with the execution in memory.
