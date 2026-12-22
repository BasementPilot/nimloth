# 0038 — A counter for each evaluation

Status: accepted (2026-12-22)

## Context

A `Node` holds its document with a reference count (ADR 0002), and an axis makes such a handle for every node it
visits. All threads that used the same document changed the same counter, so they waited for each other: with 16 threads,
`count(/orders/order)` ran less often in a second than with one. With a document for each thread it ran about eight times as often.
No benchmark used more than one thread, so nobody saw it.

## Decision

- **Two counters.** A `Document` is `Arc<Counted>`, and `Counted` holds the `Arc` of the data. Handles of nodes only change the
  outer counter. `Document::detached` gives the same tree with a new outer one, which is alone in its cache lines.
- **Programs start with it.** The context item, the source, variables and parameters that are a single node, documents of
  `Resources`, and what is validated are detached when an evaluation starts, wherever the host has them from.
- **Longer sequences are not detached,** as they would have to be copied each time.
- **Parts of streamed documents are not detached.** There, the number of handles decides what is kept (ADR 0031).

Handles without a count, as references with a lifetime, would save the counting altogether, but results, maps and functions
hold nodes, so all of the data model would have the lifetime.

## Consequences

- Threads with the same document are as fast as threads with one each ([performance.md](../performance.md)).
- Every access to a node goes through one more pointer. No benchmark became measurably slower.
- Each evaluation needs one small allocation for each document that it starts with.
- Identity and order come from the number of the document, not from its address, and `WeakDocument` watches the data.
- `Node::holders` no longer counts the handles of evaluations. `tests/integration/tests/threads.rs` uses that as a
  test that does not depend on time; `nimloth-bench threads` measures it.
