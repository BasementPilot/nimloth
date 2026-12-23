# Architecture decision records

| # | Decision |
|---|---|
| [0001](0001-zero-dependencies.md) | Zero third-party dependencies |
| [0002](0002-arena-node-store.md) | Arena-based immutable node store |
| [0003](0003-names-resolved-at-parse-time.md) | Resolve QNames while parsing XPath |
| [0004](0004-tree-walking-ir-evaluator.md) | Tree-walking evaluator over a resolved IR |
| [0005](0005-numeric-representation.md) | Numeric representation: `i128` with a fallback of any size |
| [0006](0006-unsupported-features-error.md) | Explicit NMLT0002 for unsupported features |
| [0007](0007-measured-stack-budget.md) | Measured stack budget for recursive phases |
| [0008](0008-static-type-errors-by-sampling.md) | Static type errors by sampling the runtime |
| [0009](0009-unicode-tables-from-ucd.md) | Unicode property tables generated from UCD files |
| [0010](0010-backtracking-regex-engine.md) | A memoizing backtracking regex engine |
| [0011](0011-uca-fallback-collation.md) | UCA collation URIs through the permitted fallback (replaced by 0016) |
| [0012](0012-opt-in-resources.md) | External resources are opt-in |
| [0013](0013-schemas-behind-a-trait.md) | Schemas behind a trait in the data model |
| [0014](0014-work-budget.md) | A budget of steps instead of a clock |
| [0015](0015-external-entities.md) | External entities through a resolver of the host |
| [0016](0016-uca-with-the-ducet.md) | The Unicode Collation Algorithm with the DUCET |
| [0017](0017-iana-time-zones.md) | IANA time zones for formatting |
| [0018](0018-language-data-from-cldr.md) | Names and number words from the Unicode CLDR |
| [0019](0019-orders-of-languages.md) | Orders of languages from the rules of the CLDR |
| [0020](0020-validation-against-dtds.md) | Validation against DTDs while parsing |
| [0021](0021-first-items-without-the-rest.md) | First items without the rest, but no lazy sequences |
| [0022](0022-xslt-as-a-tree-of-instructions.md) | XSLT as a tree of instructions around the XPath engine |
| [0023](0023-xquery-as-a-mode-of-the-xpath-engine.md) | XQuery as a mode of the XPath engine |
| [0024](0024-persistent-maps.md) | Maps share their entries |
| [0025](0025-webassembly-without-unsafe.md) | WebAssembly as a program that is called again and again |
| [0026](0026-version-of-xml.md) | The host chooses the version of XML for expressions |
| [0027](0027-xinclude.md) | XInclude as a second step after parsing |
| [0028](0028-sequences-and-arrays-share-memory.md) | Parts of sequences and versions of arrays share memory |
| [0029](0029-indexes-for-comparisons.md) | Indexes for comparisons and steps |
| [0030](0030-streamability-on-request.md) | Streamability is checked on request |
| [0031](0031-streaming.md) | Nodes that are read when they are needed |
| [0032](0032-questions-from-webassembly.md) | WebAssembly asks its host in the middle of a call |
| [0033](0033-schematron-as-stylesheets.md) | A schema of Schematron becomes stylesheets |
| [0034](0034-what-a-host-answers.md) | Functions, time and errors of the host |
| [0035](0035-functions-of-the-host-in-programs.md) | Functions of the host in stylesheets, queries and JavaScript |
| [0036](0036-expressions-stay-a-tree.md) | Expressions stay a tree |
| [0037](0037-language-server.md) | A language server in the program |
| [0038](0038-a-counter-for-each-evaluation.md) | A counter for each evaluation |
