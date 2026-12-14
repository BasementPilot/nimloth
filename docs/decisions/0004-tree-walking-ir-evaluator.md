# 0004 — Tree-walking evaluator over a resolved IR

**Status:** accepted (revisit with measurements)

**Decision.** Compile the AST into an immutable IR with resolved variable slots
and function references, fold constants, and evaluate by recursive tree walking
with an explicit focus. Bytecode or iterator pipelines are deferred until
benchmarks justify them.

**Consequences.** Easy to verify against the spec. Recursion depth is bounded by
parser/compiler nesting limits and `EvaluationLimits::max_depth`; the CLI runs on
a large-stack thread. Sequences are currently eager — huge ranges hit the
sequence-length limit (see implementation plan: lazy sequences).
