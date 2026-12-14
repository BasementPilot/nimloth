# 0005 — Interim numeric representation

**Status:** accepted as interim; arbitrary precision is milestone 4

**Decision.** `xs:integer` is an `Integer` newtype over `i128` with checked
operations only; `xs:decimal` is an `i128` mantissa with a scale (≤36 fractional
digits). Overflows raise FOAR0002 (arithmetic), FOCA0003 (casts to integer) or
FOCA0006 (too many decimal digits). `f64`/`f32` are used only for xs:double/xs:float.

**Consequences.** Never silently wrong; limits documented in CONFORMANCE.md.
The `Integer` API hides the representation so a big-integer implementation can
replace it.
