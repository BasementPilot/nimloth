# 0030: Streamability is checked on request

Status: accepted (2026-12-16)

## Context

XSLT 3.0 §19 defines which constructs are guaranteed to be streamable. A processor with the streaming
feature must accept these, and raises `XTSE3430` for others, unless the user wants something else
(§19.10). Nimloth reads documents into memory. It can run every stylesheet, also one that
declares something to be streamable that is not.

## Decision

`StylesheetBuilder::check_streamability`, `--check-streamability` and `checkStreamability` turn the
check on. It is off by default, because without streaming the error only prevents stylesheets from
running that give the right result. It is for those who write stylesheets for other processors, and
the base for streaming later.

The analysis (`crates/nimloth-xslt/src/compile/stream/`) is a pass of its own over the declarations,
after everything else was compiled. It works on the syntax trees of expressions, as the rules
do, not on the IR, where paths have been rewritten. For every construct it finds the
posture, the sweep and the type as a set of kinds of items (§19.1). The reason in the
message is that of the innermost construct that breaks a rule.

It follows the letter of §19, with these exceptions. §19.10 permits to accept more, and the tests of
the W3C expect it:

- `a//b` counts as `a/descendant::b` if no predicate depends on the position.
- `.//a/b` is a scanning expression like `self::node()//a/b`.
- The content of `xsl:copy` with `select` is evaluated at most once.
- `xsl:for-each` can read each node of a union of paths of the same depth, such as `b | c`.
- `except` and `intersect` with striding operands are striding.
- One branch of `xsl:fork` can return streamed nodes if the others do not touch the document.
- Quantified expressions can go through streamed nodes if the condition only reads each once.
- `current-group()` is grounded if the population is, also within `xsl:source-document`.
- The value of an accumulator is converted by its type before it is judged.

It is stricter where the rules have a gap: a parameter with streamed nodes that is
referred to repeatedly is climbing, as the notes of §19.8.5 say, and the sort keys of
streamed groups in `xsl:fork` cannot read the groups.

## Consequences

- All but one of the 152 tests for `XTSE3430` pass, and no stylesheet of the suite is rejected that should
  run. The one left asks itself whether its case is an error.
- Paths and predicates are analysed once for each environment, so that nested ones do not
  add up. The pass takes steps from the budget for compiling and checks the stack.
- Independent of the option, overriding functions need the same `streamability`, and overriding
  attribute sets must be streamable if the original is (`XTSE3070`, §3.5.3.3).
