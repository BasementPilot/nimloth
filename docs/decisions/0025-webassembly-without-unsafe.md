# 0025 — WebAssembly as a program that is called again and again

Status: accepted

## Context

Nimloth shall run in browsers and other JavaScript engines. The usual way is a
library for `wasm32-unknown-unknown` with exported functions, for which
`wasm-bindgen` writes the glue. That needs a third-party crate, or
`#[unsafe(no_mangle)]` exports with raw pointers: both contradict ADR 0001 and
`#![forbid(unsafe_code)]`.

## Decision

- **`nimloth-wasm` is a program, not a library with exports.** It is compiled for
  `wasm32-wasip2`, whose standard library has standard input and output, a clock
  and random numbers. `main` reads a request from standard input and writes the
  response to standard output.
- **The linker makes a core module of it** (`--skip-wit-component`, see `build.rs`),
  as JavaScript engines do not load components. `js/wasi.js` implements what the
  standard library imports from WASI: byte arrays for input and output, no files,
  no environment, no network.
- **`main` is called for every request.** The first call goes to the export
  `wasi:cli/run`, which sets up the runtime and works only once; the others
  go to `__main_void`, the `main` of the C runtime. The memory stays as it is, so
  that documents and compiled programs in a `thread_local!` are still there.
  JavaScript knows them by numbers.
- **Own message format.** Requests and responses are values with a tag and a
  length (`src/wire.rs`, `js/wire.js`), not JSON, which has no bytes, no
  distinction of `-0`, and no `NaN`.
- **A response brings its results with it.** Atomic values, maps and arrays are
  copied to JavaScript; nodes and functions stay in the module. All nodes of one
  response share one number, which the garbage collector frees
  (`FinalizationRegistry`), or `free`.
- **The call stack is shared** (`nimloth_xdm::stack::on_this_stack`). WebAssembly has
  no threads here, so stylesheets and queries cannot have a stack of their own
  (ADR 0022). All guards (ADR 0007) within a call measure against the same end.
- **A trap ends the instance.** Panics and exhausted memory abort, which leaves
  the memory in an unknown state. The next call starts a new instance; objects
  of the old one raise an error that says so.

## The two stacks

The guards measure the stack in linear memory, where Rust keeps values whose
address is taken. Engines keep the other values and the return addresses on a stack of their own,
which WebAssembly cannot see. Probes with about 30 kinds of nesting (recursive functions,
templates, parentheses, patterns, regular expressions, schemas) in Node.js 26,
whose stack has 984 KiB, show how both grow:

| Budget of the guards | Result |
|---|---|
| 576 KiB (default) | errors of Nimloth only, also with 700 KiB of native stack, and in Deno and Bun |
| 900 KiB | nested instructions of a stylesheet overflow the stack of the engine |
| 1.4 MB | most recursive programs do |

576 KiB is enough for 200 to 350 nested calls of functions or templates. Frames in linear
memory were made smaller for this: large values (trees under construction, copies of
the dynamic context, arguments being converted) are handled in functions of their own, which have returned
before the next level begins (`#[inline(never)]`). That helps until the stack of the
engine is the one that is full. Recursion at the end of a function or template does not
take any: the runtimes of XQuery and XSLT get such calls back and go on with them in a
loop (`CompiledExpression::evaluate_until_call`, `Flow::Call`). If the
engine's stack is full before, it throws a `RangeError`, which becomes
`NMLT0001` like a crash. Hosts with more stack can raise the budget (option `stack`).

Other programs that use the crates under WebAssembly have the 1 MiB that the linker
gives them by default, so the crates use 512 KiB there.

## Alternatives

- **Exports with `unsafe`**: smaller glue, and calls that take less than the
  10 µs of a request. But the rule against `unsafe` is worth more than that.
- **Components** and `jco`: third-party tools, and larger glue.
- **Callbacks** for resources: calls are synchronous, and JavaScript cannot wait in the
  middle of one. Files are handed over beforehand. (Since ADR 0032, transformations can ask for documents in
  pieces.)

## Consequences

- The module has 5.3 MB (2.2 MB with gzip), of which tables of Unicode, languages
  and time zones are a large part.
- `__main_void` is a detail of wasi-libc, not a promise. The tests would show a
  change; `js/wasi.js` is the only place that knows it.
- A call cannot be cancelled. Hosts limit the steps, or run Nimloth in a worker
  that they can end.
- Tests and the W3C suites run as WebAssembly as well (tools/wasm/README.md).
