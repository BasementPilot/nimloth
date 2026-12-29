# Security notes

What Nimloth does with untrusted input, which limits apply and what stays the
responsibility of the host. Reviewed for milestone 8 and, for XML
Schema, XSLT and XQuery, milestones 9 to 11 on 2026-12-16.

## Threat model

The XML documents, the XPath expressions, the queries, the schemas and the
stylesheets may come from an attacker.
Nimloth must then neither crash, nor overflow the stack, nor run or allocate
without bound, nor reach files, the network or the environment unless the
host allowed it. The total time is bounded only if the host sets a step limit
(see "Time").

All crates forbid `unsafe` and have no third-party dependencies.

## External access

| Capability | Default | Enabled by |
|---|---|---|
| Reading files (`fn:doc`, `fn:unparsed-text`, `fn:json-doc`, directory collections) | off | `Resources::allow_file_access(true)`, or `allow_files_below` for one directory |
| Network access | does not exist | – |
| Reading schema documents, rules of Schematron | off | `Schema::from_file` of each, `SchemaBuilder::allow_file_access`, or a resolver |
| Locations in documents (`xsi:schemaLocation`) | ignored | `SchemaBuilder::located_by`, `nimloth validate --use-locations` |
| Environment variables | hidden | `Resources::set_environment_variables`, `expose_process_environment` |
| External XML entities, external DTD subsets | never loaded (`NMLT0002`) | `ParseOptions::resolver`, `Resources::set_entity_resolver`, `--entities DIR` |
| Documents and texts of `xi:include` | elements stay as they are | `ParseOptions::xinclude`, `Resources::set_xinclude`, `--xinclude`; they come from the resolver for entities |
| `fn:transform` | `FOXT0004` | `Resources::set_transformer` |
| Modules, schemas and packages of stylesheets | nothing can be read | `Stylesheet::from_file`, `StylesheetBuilder::resources`, `package`, `schema` |
| Writing result documents | never: results are values | the host; `Transformation::write_results`; `nimloth xslt --output` and `--stream`, only below the directory of the principal result |
| `fn:load-xquery-module` | `FOQM0006` | `Resources::set_module_loader` |
| Modules, schemas and parameter documents of queries | nothing can be read | `QueryBuilder::resources`, `module`, `schema` |

File access is all or nothing: it covers every file the process can read, not
a directory. Do not enable it for untrusted expressions; register documents
and texts with `Resources` instead. `file:` URIs with a host name and paths
that Windows would treat as a network share or device (`//server/share`,
also percent-encoded) are rejected, so a file access cannot become a network
access.

With `SchemaBuilder::located_by` a document chooses the schema documents that
are asked for, and what it is validated against: that it is valid then says
nothing about who wrote it. For documents from others, use it only with a
resolver that knows a fixed set of schemas, not with `allow_file_access`.

External entities are separate from file access. Documents choose their
identifiers, so for documents from others use `FileResolver` with a directory
that holds nothing else: whoever sees the parsed document sees the text of
the entities. It refuses files outside of the directory, also through `..` or
symbolic links, without telling whether they exist, and reads at most 16 MiB
per file. It checks the path before it opens the file, so nobody untrusted
should be able to change the directory. A resolver of your own must do its
own checks, and should not access the network for documents from others.

With XInclude, documents ask for texts of any kind, not only for XML, and their
content becomes part of the document. The same holds for them: the resolver decides.

The command line tool enables file access and exposes the environment: it is
meant for expressions written by its user.

The language server (`nimloth lsp`) checks whatever is opened in an editor. Static expressions of stylesheets can read files while they are
checked, but nothing leaves the program except messages for the editor: it writes no files and has no network, and each check has a limit of
steps. The extension for VS Code does not take the path of the program from the settings of a folder.

A stylesheet can read what the `Resources` of its transformation allow, and those of
its builder while it is compiled. It chooses the URIs of result documents: a host that writes
them must check these. The command line tool only writes them to the directory of
the principal result and below, and replaces files there. Function items in raw
results keep the stylesheet and its resources.

A schema of Schematron is a program like a stylesheet: its rules can call `fn:doc` and `fn:document`, and the attribute
`documents` of patterns can take URIs from the document that is validated. Both only find what is in the `Resources` of the
validation, which are empty by default. `nimloth validate --schematron` opens files for them.

## Limits

| Resource | Limit | Error |
|---|---|---|
| Stack use of parsing, compiling, evaluating | 512 KiB, measured (configurable) | `NMLT0001`, `XPDY0130` |
| Evaluation depth, sequence length, string length | 512; 50,000,000; 1 GiB (configurable) | `XPDY0130` |
| XML nesting, entity expansions, expanded text with external entities and DTDs | 4096; 100,000; 16 MiB (configurable) | `NMLT0001` |
| Inclusions (XInclude) of a document, what they load and add, documents that include each other | 100,000; 16 MiB; 32 levels (the same options) | `NMLT0001` |
| Default values of attributes added to a document | 16 MiB (configurable) + 64 times its length | `NMLT0001` |
| Regular expression nesting, program size | 200; 2^20 instructions | `XPDY0130` |
| Regular expression matching | 300 million steps per input string, summed over all matches | `XPDY0130` |
| Integer and decimal size | 2^20 bits | `FOAR0002`, `FOCA0003` |
| Schema size after expansion | 100,000 particles per group, 10,000 union members, 1,000,000 substitutions, 1,000 derivations (about 350 if each type comes before its base type), 200 nested documents | `NMLT0001` |
| Schema documents that are read again with other overrides or namespaces | 2,000,000 nodes, and 400 for each document | `NMLT0001` |
| Modules of a stylesheet that are included or imported again | 1,000,000 nodes, and 200 for each module | `NMLT0001` |
| Packages that are compiled again, as several others use them | the same | `NMLT0001` |
| Values of parameters in abstract patterns of Schematron | 10,000,000 bytes in a schema | `NMLT0001` |
| Static checks of content models | 20 million steps per check, 50 million per schema | `NMLT0001` |
| Counter states while validating | 20,000 beyond the size of the model | `NMLT0001` |
| Width modifiers in date pictures | 1,000,000 | `XPDY0130` |
| Stack of compiling and executing stylesheets | 256 MiB on a thread of their own, measured (`Transformation::max_stack_bytes`) | `NMLT0001`, `XPDY0130` |
| Stack of compiling and running queries | 256 MiB on a thread of their own, measured (`Execution::max_stack_bytes`) | `NMLT0001`, `XPDY0130` |
| Stack without threads (WebAssembly) | 512 KiB, in `nimloth-wasm` 576 KiB (option `stack`), for all programs of a call together | `NMLT0001`, `XPDY0130` |
| Calls at the end of templates and functions of queries, which take no stack | 10 million in a row | `XPDY0130` |
| Sequence and string length with 32-bit addresses | 10,000,000; 256 MiB | `XPDY0130` |
| `fn:transform` within `fn:transform` | 16 | `NMLT0001` |
| Serialized output, indented JSON | string length limit, checked while writing; for results that are written in parts, it applies to each part | `XPDY0130` |

Walks over documents, JSON, nested maps and arrays, serialization and regex
matching use explicit work lists, so nesting depth cannot overflow the stack.

Operations that were checked for super-linear cost with hostile input:
attributes and attribute declarations of one element, namespace
declarations, JSON keys, number and date pictures, decimals with long runs
of zeros, substring search under collations, repeated `//` steps over nested
elements, regular expressions with nested quantifiers and back-references,
schema groups that refer to each other repeatedly, nested occurrence bounds,
large choices, unions of unions, chains of substitution groups, and keys. For XSLT:
all instructions that loop, sort, group, merge, number or copy, `key()`,
accumulators and patterns (`tools/fuzz/src/xslt.rs`). For XQuery: constructors, all clauses
of FLWOR expressions, recursion and validation (`tools/fuzz/src/xquery.rs`).

Assertions and type alternatives in a schema are XPath expressions: they
cannot reach files or other documents, but they can take time like any other
expression.

## Time

Expressions such as `for $x in 1 to 1000000, $y in 1 to 1000000 return 1` stay
within every size limit for a long time. Two means stop this and any other
work on input from others, and neither is active by default:

- A step limit: `EvaluationLimits::max_steps` for evaluations,
  `ValidationOptions::max_steps` for validations (including their assertions
  and patterns), `ParseOptions::max_steps`, `XPathBuilder::max_steps` and
  `SchemaBuilder::max_steps` for parsing, compiling and loading schemas;
  `--max-steps` on the command line for each of these. Exceeding it raises
  `err:XPDY0130`. A million steps take up to about two seconds in a release
  build, usually far less. Steps do not depend on the machine (ADR 0014).
  For XSLT: `StylesheetBuilder::max_steps` and `Transformation::limits`; steps of
  `fn:transform` count for the caller.
  For XQuery: `QueryBuilder::max_steps` and `Execution::limits`.
  For Schematron: `SchemaBuilder::max_steps` and `Validation::limits`, whose steps count for all patterns together.
- Cancellation from another thread: all of them take a `CancellationToken`
  as `cancellation`. It raises `nmlt:NMLT0008`.

`Document::parse_within`, `XPathBuilder::compile_within`,
`SchemaBuilder::build_within` and `Evaluation::evaluate_within` let all of
them share one `WorkBudget`. `fn:doc`, `fn:collection`, `fn:parse-xml` and
`fn:parse-xml-fragment` parse with the steps of their evaluation.
Schema documents that a schema includes are parsed with the `ParseOptions`
given to `allow_file_access_with`, whose limit applies to each document.
A single operation on a very large value (a string of many megabytes, say)
finishes before either takes effect.

Without them the limits above bound parsing, compiling and loading schemas,
and their time grows with the size of the input. Expressions evaluated while
compiling, and default and enumerated values checked while building a schema,
also have fixed step budgets (100,000 per constant expression; 50 million per
schema).

## WebAssembly

`nimloth-wasm` runs in the sandbox of the engine and imports only clocks, random
numbers and byte arrays for input and output: no files, no network, no environment.
Programs see the files of the option `resources`, and documents can refer to them as
external entities, or include them, only with `entities: true`.

- Calls cannot be cancelled. Set `maxSteps`, or run it in a worker that the host can end. `stream` and
  `streamAsync` end with an error if the source or the place for a result throws one.
- `streamAsync` waits as long as a source does: a host that reads from others needs a time limit for that.
- A result for JavaScript has 10,000,000 items and 256 MiB of text at most, and arrays
  and maps of about 80 levels.
- Memory ends at 4 GiB, often before. A program that needs more is interrupted, as after a bug in
  Nimloth: the call throws an error, and the next one starts a new instance without the
  old documents and programs.
- The stack of the engine is not visible. If it ends before the budget of Nimloth, the
  same happens; the default leaves a margin (ADR 0025).
- Documents, expressions and their results share one memory. Input of users who must not see
  each other's data needs an instance for each of them, as anywhere in one process.

## Left to the host

- **Functions.** `XPathBuilder::block_function` takes away functions that expressions of others must not call, and
  `Evaluation::without_clock` the current time.
- **Time.** Set a step limit or use cancellation for untrusted documents,
  expressions and schemas (see above).
- **Memory.** The limits apply per value, not to the total. Lower
  `max_sequence_length` and `max_string_length` for untrusted expressions,
  and bound the size of input documents before parsing.
- **Output.** `fn:serialize` escapes for its output method. Character maps
  and the `text` method write their strings unescaped, as specified.
- **Randomness.** `fn:random-number-generator` is not cryptographic.

## Testing

`tools/fuzz` mutates documents and expressions and reports panics,
timeouts, and results that a step limit changes; with `-- steps` it looks for
operations that take more time than steps;
`tests/integration/tests/steps.rs` covers the step limit and cancellation; `tests/integration/tests/limits.rs` covers the limits above on
threads with 2 MiB of stack; `crates/nimloth-xsd/tests/hostile.rs` covers
schemas, `crates/nimloth-wasm/test` the JavaScript API, `crates/nimloth-xslt/tests/limits.rs` stylesheets and
`crates/nimloth-xquery/tests/limits.rs` queries.
