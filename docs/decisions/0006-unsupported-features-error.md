# 0006 — Explicit error for unsupported features

**Status:** accepted

**Decision.** Anything Nimloth does not implement yet raises `nmlt:NMLT0002`
(category `Unsupported`) with a message naming the feature: unsupported syntax
(inline functions, maps, ...), types (xs:date, ...), and every F&O function
that is specified but not implemented (`nimloth-functions/src/known.rs`), instead
of the misleading XPST0017.

**Consequences.** The QT3 runner classifies these outcomes as "unsupported",
so the "failed" count reflects genuine defects.
