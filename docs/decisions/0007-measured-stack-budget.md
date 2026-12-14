# 0007 — Measured stack budget for recursive phases

**Status:** accepted

**Context.** Fuzzing and probes showed stack overflows (process aborts) for
nested expressions: in debug builds one level of parentheses cost about 30 KiB
of stack, so even 50 levels overflowed a 1 MiB thread. Level counters cannot
be calibrated because frame sizes differ by an order of magnitude between
debug and release builds and between platforms.

**Decision.** Recursive phases (parser, compiler, evaluator) check a
`StackGuard` that measures actual stack growth from the address of locals
against a configurable budget (default 512 KiB, safe on the smallest common
1 MiB stack). Frame sizes were reduced (precedence climbing; one helper
method per IR variant; boxed large AST payloads). Fixed nesting caps remain
to bound tree depth. Document walks are iterative.

**Alternatives.** Running on a dedicated large-stack thread (imposes threads
on library users); `stacker`-style segmented stacks (requires unsafe/FFI);
level counters only (either too strict in release or unsafe in debug).

**Consequences.** Deep input fails with `pgnx:PGNX0001` (compile) or
`err:XPDY0130` (evaluation), never with a crash. Supported depth scales with
build profile and budget; hosts with large stacks can raise the budget.
