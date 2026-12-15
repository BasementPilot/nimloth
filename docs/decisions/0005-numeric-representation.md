# 0005 — Numeric representation

**Status:** accepted (revised in milestone 4)

**Decision.** `xs:integer` is an `Integer` with an inline `i128` fast path and
an arbitrary-precision `BigInt` fallback (base 2^32 limbs, Knuth division),
normalized so equality and hashing are structural. `xs:decimal` is an
`Integer` mantissa with a scale; addition, subtraction and multiplication are
exact, division rounds half-to-even to `max(18, operand scales)` fractional
digits. `f64`/`f32` are used only for xs:double/xs:float. A size limit of
2^20 bits per integer bounds memory and time (FOAR0002 beyond).

**History.** The first version used plain `i128` with checked operations;
it was replaced without API changes because `Integer` hid the representation.

**Consequences.** Exact results for big values; the common small case stays
allocation-free (measured: no benchmark regression).
