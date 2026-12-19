# 0014 — A budget of steps instead of a clock

Status: accepted

## Context

Expressions and schemas from others can stay within every size limit and
still run for days. A time limit would depend on the machine, give different
results from run to run, and needs a clock, which not every target has.

## Decision

Evaluations and validations take steps from a `WorkBudget`
(`nimloth-xdm/src/budget.rs`). A step is a small constant amount of work; text
costs a step per 32 bytes, large numbers more. Work is charged before it is
done where its size is known. Every call of a built-in function charges for
the size of its arguments and its result, unless the function is marked as
constant time; functions that do more than a pass over their arguments
charge the rest themselves.

Running out raises `err:XPDY0130`, and every later step fails too, so that
code that handles errors cannot go on by accident. The error has the category
`Limit`: `castable`, unions and assertions must not take it for "no". The
budget also polls a `CancellationToken` every few thousand steps
(`nmlt:NMLT0008`).

There is no limit by default, like for the total time before. Constant
folding has a small budget of its own and leaves longer computations to the
evaluation.

Since then, parsing documents, compiling expressions and loading schemas also
take steps. Their public functions exist twice: one takes the limit and the
token from its options, the other (`..._within`) a budget, which can be shared.
Parts with a fixed limit of their own (constant folding, values and content
models in schemas) run in a part of the budget (`WorkBudget::within`). If the
fixed limit stops them, the outcome is the same as without a budget; only
if the budget itself is used up is it `err:XPDY0130`.

## Consequences

The same expression, input and version need the same number of steps, but
the numbers may change between minor versions. Within one they are stable for XPath (since 0.2, see
the guide; `tests/integration/tests/step_counts.rs` has examples of them), except for corrections of security problems. New functions with more than linear
work have to charge for it. `nimloth-fuzz -- steps` finds operations that cost
more time than steps, and the fuzzer checks that a limit never changes a
result. Most benchmarks did not change measurably; a loop over integers
became about 13 % slower.
