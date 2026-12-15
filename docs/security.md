# Security notes

What Pegnix does with untrusted input, which limits apply and what stays the
responsibility of the host. Reviewed for milestone 8 and, for XML
Schema, milestone 9 on 2026-12-15.

## Threat model

The XML documents, the XPath expressions and the schemas may come from an
attacker.
Pegnix must then neither crash, nor overflow the stack, nor run or allocate
without bound, nor reach files, the network or the environment unless the
host allowed it. A host that evaluates untrusted expressions still has to
bound the total time (see "Left to the host").

All crates forbid `unsafe` and have no third-party dependencies.

## External access

| Capability | Default | Enabled by |
|---|---|---|
| Reading files (`fn:doc`, `fn:unparsed-text`, `fn:json-doc`, directory collections) | off | `Resources::allow_file_access(true)` |
| Network access | does not exist | – |
| Reading schema documents | off | `Schema::from_file`, `SchemaBuilder::allow_file_access`, or a resolver |
| Locations in documents (`xsi:schemaLocation`) | never followed | – |
| Environment variables | hidden | `Resources::set_environment_variables`, `expose_process_environment` |
| External XML entities, external DTD subsets | never loaded (`PGNX0002`) | – |
| `fn:transform`, `fn:load-xquery-module` | not available | – |

File access is all or nothing: it covers every file the process can read, not
a directory. Do not enable it for untrusted expressions; register documents
and texts with `Resources` instead. `file:` URIs with a host name and paths
that Windows would treat as a network share or device (`//server/share`,
also percent-encoded) are rejected, so a file access cannot become a network
access.

The command line tool enables file access and exposes the environment: it is
meant for expressions written by its user.

## Limits

| Resource | Limit | Error |
|---|---|---|
| Stack use of parsing, compiling, evaluating | 512 KiB, measured (configurable) | `PGNX0001`, `XPDY0130` |
| Evaluation depth, sequence length, string length | 512; 50,000,000; 1 GiB (configurable) | `XPDY0130` |
| XML nesting, entity expansions, expanded text | 4096; 100,000; 16 MiB (configurable) | `PGNX0001` |
| Regular expression nesting, program size | 200; 2^20 instructions | `XPDY0130` |
| Regular expression matching | 300 million steps per input string, summed over all matches | `XPDY0130` |
| Integer and decimal size | 2^20 bits | `FOAR0002`, `FOCA0003` |
| Schema size after expansion | 100,000 particles per group, 10,000 union members, 1,000,000 substitutions, 1,000 derivations, 200 nested documents | `PGNX0001` |
| Static checks of content models | 2 million steps per check, 50 million per schema | `PGNX0001` |
| Counter states while validating | 20,000 beyond the size of the model | `PGNX0001` |
| Width modifiers in date pictures | 1,000,000 | `XPDY0130` |
| Serialized output, indented JSON | string length limit, checked while writing | `XPDY0130` |

Walks over documents, JSON, nested maps and arrays, serialization and regex
matching use explicit work lists, so nesting depth cannot overflow the stack.

Operations that were checked for super-linear cost with hostile input:
attributes and attribute declarations of one element, namespace
declarations, JSON keys, number and date pictures, decimals with long runs
of zeros, substring search under collations, repeated `//` steps over nested
elements, regular expressions with nested quantifiers and back-references,
schema groups that refer to each other repeatedly, nested occurrence bounds,
large choices, unions of unions, chains of substitution groups, and keys.

Assertions and type alternatives in a schema are XPath expressions: they
cannot reach files or other documents, but they can take time like any other
expression (see below).

## Left to the host

- **Time.** There is no wall-clock limit and no cancellation. Expressions
  such as `for $x in 1 to 1000000, $y in 1 to 1000000 return 1` stay within
  every limit for a long time. Run untrusted expressions on a thread or
  process that can be abandoned, and lower `EvaluationLimits`.
- **Memory.** The limits apply per value, not to the total. Lower
  `max_sequence_length` and `max_string_length` for untrusted expressions,
  and bound the size of input documents before parsing.
- **Output.** `fn:serialize` escapes for its output method. Character maps
  and the `text` method write their strings unescaped, as specified.
- **Randomness.** `fn:random-number-generator` is not cryptographic.

## Testing

`tools/fuzz` mutates documents and expressions and reports panics and
timeouts; `tests/integration/tests/limits.rs` covers the limits above on
threads with 2 MiB of stack; `crates/pegnix-xsd/tests/hostile.rs` covers
schemas.
