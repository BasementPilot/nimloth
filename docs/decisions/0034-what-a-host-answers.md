# 34. Functions, time and errors of the host

## Context

`XPathBuilder::function` binds a closure when an expression is compiled. Programs that evaluate one expression for many records
need functions that answer for the record at hand, with borrowed data. The evaluator already has a `Host`, but that trait is
made for XSLT and XQuery: it changes with them and is of no use to others. The system clock was read for every evaluation, which is a
hidden input, and a panic on `wasm32-unknown-unknown`.

## Decision

- A function can be *declared* (`XPathBuilder::declare_function`). Its definition asks the `FunctionHost` of the dynamic context, a trait
  with one method that closures implement. The host is borrowed for one evaluation and needs neither `Send` nor `'static`.
  `FunctionCall` can get more methods without breaking implementations.
- The contract is that of other functions: the same arguments give the same result during an evaluation. Otherwise joins could not use
  indexes, and loops could not keep values. Without a host a call is `err:XPDY0002`: a part of the dynamic context is absent.
- `Error::with_source` carries any error of the host through the evaluation. Only the place is added to the error.
- The `Clock` of the dynamic context is the system clock, a fixed time or absent. The system clock is read when something needs the time, once,
  and clones share what was read, so that function items that leave a program keep its time. On targets without a clock it is absent.
- `fn:random-number-generator` without a seed uses the time as the seed, and without a clock a constant: the specification leaves the seed to the
  implementation, so that this is no error.
- Blocked functions are taken out of the function library, which remembers their names: they are unknown (`XPST0017`) and not merely
  missing in Nimloth (`nmlt:NMLT0002`).
- `Expression::function_uses` looks at the syntax tree, because constant calls are gone in the compiled form. It parses the source again, so
  that compiling does not get slower for those who do not need it.

## Consequences

An `Evaluation` is bound to its thread, as the host need not be `Sync`; expressions are not.

Stylesheets and queries got functions of this kind later, with a shared host (ADR 0035). A function item of a declared function asks the host of the evaluation that
calls it, not of the one that made it.
