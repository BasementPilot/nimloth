# 0036 — Expressions stay a tree

Status: accepted (2026-12-20)

## Context

Processors in Java that compile stylesheets to machine code are still faster than Nimloth after warming up. Machine code cannot be
made here: that needs `unsafe`. The usual way without it is to compile expressions to closures that call each other, instead of walking
a tree. Would that be worth a rewrite of the evaluator?

## Measurement

A prototype, thrown away since, evaluated two expressions with the values and operators of Nimloth, with the same limits: as a tree, as closures, and
as a tree in which operators pass single values directly instead of in sequences. Best times in ms:

| | Tree | Closures | Single values | Nimloth 0.3.0 |
|---|---|---|---|---|
| `$i * $i mod 7 + 1`, 100,000 times | 31 | 33 | 21 | 48 |
| `@price > 50`, 100,000 times | 41 | 39 | 25 | 42 |

## Decision

- **No closures.** They gain nothing: finding the method for a kind of expression is cheap, and the time goes to the values.
- **Operators take single values without sequences.** Constants and variables with one value are used where they are (`at_hand`), results of
  operands are moved instead of copied, and comparisons of a node with a number or a string do not copy the text
  (`single_pair`). All of it takes the same steps, in the same order.

## Consequences

- The evaluator, its limits and its errors stay as they are.
- What is left of the distance to compiling processors is in the values themselves: 64 bytes each, with counted references.
