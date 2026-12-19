# 0031: Nodes that are read when they are needed

Status: accepted (2026-12-16)

## Context

Stylesheets for documents larger than the memory declare modes and instructions to be streamable
(XSLT 3.0 §18, §19). The analysis of ADR 0030 says whether they are. What was missing is an
execution that never has the whole document, and results that do not stay in memory either.

A second engine for streamed constructs would have to repeat every rule of the first one. The
aim is the same evaluator and the same results, with only the nodes being different.

## Decision

**Lazy nodes** (`nimloth-xdm/src/node/stream.rs`). Every open element of a streamed document is the top
of a small tree of its own, with its attributes and a link to its parent. Its content is not there
yet. Two things can be done with it:

- `Node::read_children` passes the children one by one. When the next one is wanted, the one before
  is skipped if nobody has it any more, and completed in memory if somebody does.
- Any other access, such as `children()` or the string value, reads the content into memory first. Code
  that knows nothing about streaming gets the right result and only uses more memory.

The content can be started once, or once for each of several branches (see below). Another start is the error `NMLT0002`, which sticks to the document
so that nothing computed from it counts. It is a safety net: no test and no
stylesheet of the fuzzer gets there.

**Reading** (`nimloth-xml/src/feed.rs`, `parser/pull.rs`). `DocumentReader` runs the parser over a window of the
text, item by item. Every encoding is decoded in pieces. Those with several bytes for a character are cut after a
byte that never continues one; ISO-2022-JP, which has states, after a character in ASCII.

**Expressions** (`nimloth-xpath/src/eval/reading.rs`). Steps down from a node that is unread become a set of
paths that are followed at the same time, so one pass finds what `b/c | .//d` selects. The items are
passed on one by one. Where other nodes are looked for inside of one that was selected
(`//section`), what is done with it finds its content in memory. `E[2]` ends the search after the second
node, `head`, `exists` and `=` at the first item that decides. Predicates never read ahead of the content.
`PathReader` is the same with control the other way round, to read several documents alternately.

**Branches** (`nimloth-xpath/src/eval/joint.rs`, `nimloth-xslt/src/run/fork.rs`). Where the branches of `xsl:fork`, or the entries
of `xsl:map` or a map constructor, need the same content, it is read once for all of them. A branch runs up to the place
where it reads. There it says what it looks for (`Listener`), and the next branch starts on top of it on the stack. The last one
reads, and gives every node to those who want it. Then the branches end in the opposite order. If several want the content of the
same node, such as a template rule and `xsl:for-each` for the same element, this happens again there. No thread and no coroutine is needed for it: each branch
waits in one place only, the one where it reads.

The first branch writes its result where it belongs. Those of the others wait in memory until it is their turn, unless they are
written elsewhere, as with `xsl:result-document`. If such a result becomes larger than 131,072 nodes (a 64th of
`Transformation::remembered_part_size`), its branch gives up and is executed alone afterwards, when it can write. That only happens if
the results are written while they are made and the document can be read again, and not after the branch did something that cannot be repeated (a
message, a result document).

**Going back** (`nimloth-xdm/src/node/tape.rs`). There are branches for which this is not enough: those that gave up, those that use
the content in a way that is not a path, branches within a branch, whose content is read for themselves first, and more than 64 of them, or
fewer if the stack is small. For them the reader gets a mark, and goes back there. What is read after a mark
is remembered. After 8 MiB (`remembered_part_size`) the parser gives a checkpoint, which is its state and
the number of bytes it took, and nothing more is remembered: for the next branch the input is opened again at that
byte. So small content is not parsed twice, and large content is not in memory. Branches that do not need
the content cost nothing. Accumulators go back as well. The parts of a document are numbered as the nodes of one
tree, so that a node has the same identity each time. A file that was changed in the meantime is an error
(`FODC0002`). Input that can be read once only, such as standard input, is remembered as a whole, but only as long as a branch may
still need it.

**Instructions** (`nimloth-xslt/src/run/stream.rs`). `xsl:for-each`, `xsl:iterate`, `xsl:apply-templates`,
`xsl:copy-of`, grouping by adjacent items and by patterns, and `xsl:merge` take items as they come. Accumulators
are computed when nodes are entered and left, also for those that nobody asks for.

**Validation** (`nimloth-xsd/src/reading.rs`). `Validating` is a source of the parts of a document that takes them from another one
and adds types, default values and normalized white space. It runs the same validator as for documents in
memory, which passes its typed copy on to an `Output`: a tree, or parts. The type of an element is known at its start
tag, so it is passed on then (§2.12). It looks ahead to the next start or end tag, because elements with
nothing but text are validated as a whole. Identity constraints are checked by one pass that follows the paths of selectors and
fields (`identity/checker.rs`), also for documents in memory; only the keys are kept. An element whose type has assertions is also collected
in a tree for them. White space is stripped afterwards. The state of the validator is part of a checkpoint.

A document that is not valid, or not well-formed, is an error of the instruction that reads it: an `xsl:try` within
`xsl:source-document` does not catch it (§2.12, §18.1).

**Results**. `Transformation::write_results` gives a place to write to. Trees pass on what is complete
(`TreeSink`), and `PartWriter` serializes it with the same code as a whole document, for every method.

After the first part there are no nodes any more: each start tag, text and end goes to the serializer by itself
(`TreeSink::markup`), which costs less than a tree that is thrown away. The serializer has one code for both, which works with these
events; for a tree it makes them from the nodes. Small results are still trees until they end. `Transformation::text_results`
does the same for results that stay in memory as text.

*Indentation* depends on all children of an element: white space must not get next to text (Serialization
§5.1.4). `output/layout.rs` looks at what follows a start tag, up to 256 KiB of text and nodes. Until it is known, what is
already serialized waits, with marks at the places for white space. If there is no
text until then, the children are indented, and no longer once text comes after all. Documents in memory follow the same
rule, so that the result does not depend on how it is written.

Results with `build-tree="no"` (the default of `json` and `adaptive`) or an item separator are sequences. Their
items go to an `ItemFlow`, which writes each of them with `ItemWriter`. JSON has only one item, so maps and arrays also
come in parts there: the entries of `xsl:map`, and the constructors in an expression where its value is the result
(`PartSink` in `nimloth-xpath`, `src/eval/parts.rs`), such as `map { 'rows': array { r ! map { … } } }`. They are not
made as values. The keys of a map are kept, because none may come twice.

**When**. A document is streamed if the stylesheet asks for it, everything that it declares to be streamable is
so by the analysis, the document comes from a reader or a file (`Resources::add_reader`,
`allow_file_access`), and no option needs all of it (XInclude, leaving out entities). Otherwise it is
read into memory as before. `Outcome::streamed_documents` tells which it was. The principal source is
streamed with `Transformation::source_uri`; there is no global context item then.

## What stays in memory

- The ancestors of the current node with their attributes, one group of `xsl:for-each-group` or `xsl:merge`, and
  what copies and variables have.
- The items of `group-by`, and all items of an instruction in which `last()` is used.
- Of documents that are validated: elements whose type has assertions, one at a time, the key sequences of identity constraints
  that are in scope, and IDs with the references to them.
- Documents of which a reference with a fragment identifier selects a part.
- The results of branches of `xsl:fork` and of entries of maps until their turn comes, as described above.
- What branches need again of input that can be read once only, if reading once is not enough for them.
- Results with validation, and everything within `xsl:try`, which must be able to take it back.
- In results that are sequences, each item: one node, or a map or array that is not made as described above, for example
  by a function or in a variable. The keys of maps in JSON. All items, if no method is given and there are
  only atomic values, because the first element decides about the method. JSON with `build-tree="yes"` and a
  normalization form, because it is one string.

## The streaming feature

§27.5 asks for two things: constructs that are guaranteed to be streamable are processed with streaming (§19.10), and others that are
declared to be streamable are an error unless the user wants something else. The second is the option
`StylesheetBuilder::check_streamability`. So with it, `system-property('xsl:supports-streaming')` is `yes`, and without
it `no`, although documents are streamed in both cases. `claim_streaming` is for hosts that only have documents in memory.

What the list above keeps in memory is either what §2.12 and §18 allow, or concerns results and not the input. Branches that
need input that can be read once only share one pass; only if that is not possible for them, it is remembered, unless
the host gives a way to open it again (`Resources::add_reader`).

## Consequences

- A copy of a document without some elements takes 9 MB of memory for an input of 137 MB and for one of 697 MB. In
  memory, the first takes 1.1 GB. The time is 1.5 to 3.5 times that of the execution in
  memory, as nodes are created one by one.
- `xsl:fork` with three branches that need all of a document of 213 MB takes 20 MB, and 13 to 18 seconds. Three passes took 24 to 26, and
  one branch alone takes 5. From standard input it takes 9 MB; remembering the document took 2.3 GB. `group-by`
  and `last()` take what their items do.
- If several branches fail, the error is not always that of the first one.
- Results with the method `html`, with indentation and a document type declaration, as an array in JSON and with
  `adaptive` take 9 MB for the document of 249 MB (results of 91 to 288 MB), and a JSON map with 1.6 million keys 140 MB.
- With validation, 10 MB are used for documents of 49 and 249 MB, also with assertions on each of their records, and 48 and 316 MB with a key of 0.5 and 2.5 million
  values. It takes 2.7 times as long as reading without validation.
- Errors later in a document, also against its schema, are not found if nothing more of it is needed, for example after `xsl:break`.
- After an error, parts of the results may have been written.
- `xslt-runner -- --streaming` streams the documents of the suite. Both runs of the suite also write every
  result in the smallest parts and compare the bytes. The fuzzer (`-- streaming`) makes stylesheets that are
  streamable and compares them with the execution in memory, some with a schema. `xsd-runner -- --streaming` validates every document of
  the XSD suite also while it is read, with pauses, and compares all nodes, types and values.
