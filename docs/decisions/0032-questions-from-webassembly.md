# 0032 — WebAssembly asks its host in the middle of a call

Status: accepted (2026-12-19)

## Context

Stylesheets can process documents that are larger than the memory (ADR 0031), but not in JavaScript: a request
to the WebAssembly module had to contain the whole document, and the response the whole result (ADR 0025).
What was missing is a way for the module to ask for the next piece, and to pass a piece on, while it
answers a request. The usual way is imported functions, which need `unsafe`.

Besides, sources in JavaScript are mostly asynchronous (`fetch`, files, `ReadableStream`), and a call of WebAssembly is not.

## Decision

- **Standard input and output are the channel, also in the middle of a request.** The module reads the request until
  its end. If it needs something, it writes a message to standard output and reads standard input once more. `js/wasi.js`
  sees that a program reads after the end of its input and has written something: that is a message, and the answer becomes the new
  input. What is written when `main` returns is the response, as before. Messages have the format of requests.
- **`src/host.rs` makes readers and writers of it**, which `Resources::add_reader` and
  `Transformation::write_results` take. The engine knows nothing of JavaScript. `open`, `read` and `leave` are for sources,
  `create`, `write` and `close` for results. Pieces of sources have 1 MiB at most, those of results about 64 KiB.
- **Two methods.** `Stylesheet.stream` takes iterables and functions that return at once, and works in every engine.
  `Stylesheet.streamAsync` also takes promises and web streams.
- **`streamAsync` suspends the module** with JavaScript Promise Integration (`WebAssembly.Suspending` and
  `promising`). Every import that may suspend has to be wrapped, and must not be used in calls that are not `promising`. So only one
  is: the module waits for a nanosecond (`std::thread::sleep`) between its message and reading the answer, which calls
  `pollable.block`. Nothing else in the module does.
- **An engine without it raises `NMLT0002`** (`canStreamAsync` tells before). Collecting the source first would work, but
  would take the memory that the caller wants to save, without saying so.
- **An instance does one thing at a time.** Its session and its stack belong to the call that is suspended. Other calls in the
  meantime are the error `NMLT0005`; several instances can share one compiled module. What is freed in the meantime is
  freed with the next call.
- **Errors of JavaScript** become errors of reading (`FODC0002`) or writing (`NMLT0004`), with the original one as `cause`. After a
  failure, results that are not complete are aborted, and sources that were begun are left.

## Alternatives

- **A worker with `SharedArrayBuffer` and `Atomics.wait`** for engines without Promise Integration: needs a page that is isolated
  from other origins, and a second script. Users can build that with `stream`.
- **Asyncify**, which rewrites the module to make it suspendable: a third-party tool, and a larger and slower module.
- **Turning the control around**, so that JavaScript pushes pieces: the evaluator would have to stop anywhere, which
  needs threads or coroutines in Rust.

## Consequences

- A copy of a document of 198 MB takes 20 MB of memory in the module, as much as one of 20 MB, which takes 604 MB without streaming.
  It takes 60 seconds in Node.js, with both methods. For 20 MB, streaming took 6.1 seconds instead of 4.5.
- `system-property('xsl:supports-streaming')` is `yes` with the option `checkStreamability`, as it is for Rust.
- Queries, expressions, and `Schema.validate` still get their documents as a whole. A stylesheet can validate what it streams
  (`validation` of `xsl:source-document`).
- The tests run in Node.js 26 and a browser with Chromium, which have Promise Integration, and in Deno 2.0 and Bun 1.3, which do not.
