# 0023 — XQuery as a mode of the XPath engine

Status: accepted

## Context

XQuery 3.1 is XPath 3.1 with more expressions (FLWOR, constructors, `switch`,
`typeswitch`, `try`, `validate`) that can stand wherever an expression can, and with
modules around them. XSLT (ADR 0022) is the other way round: its instructions
contain expressions, and never the reverse.

## Decision

- **The expressions are in `nimloth-xpath`**: lexer, parser, tree, compiler and
  evaluator have them, and the parser accepts them only for XQuery. A crate of its own
  for them would need a second copy of the parser and evaluator, or hooks at every
  place. XPath is as strict as before; its part of the QT3 suite runs as well.
- **Modules are in `nimloth-xquery`**: imports, variables, functions, schemas,
  serialization options, `fn:load-xquery-module` and the API. It uses the host
  interface that XSLT uses.
- **Tokens on demand.** The text in constructors has other tokens than
  expressions. For XQuery the parser asks for a few tokens ahead and lets the lexer
  go on elsewhere after a tag or an enclosed expression.
- **Namespaces are resolved while parsing** (ADR 0003), also for XQuery, though
  the prolog and the attributes of a start tag declare them. The first part of the prolog
  comes before anything that has names, and start tags are read once for their
  declarations before their enclosed expressions are parsed.
- **Functions and variables of modules have numbers** in one program for all
  modules. So modules can import each other, and the order of declarations does not
  matter. Variables are computed when they are first used, and a cycle is
  `XQDY0054`. Errors in them cannot be caught, because `try` has no say in when they are
  computed.
- **Constructors build trees** with `nimloth-xdm/src/node/construct.rs`, which XSLT uses
  as well. The rules that differ (adjacent values, error codes, inherited
  namespaces) are parameters. A constructor directly in another one writes into the same tree,
  instead of being copied.
- **Own stack.** Compiling and running happen on a thread with 256 MiB, as for XSLT.
- **Function items that leave a query** keep the program, as in ADR 0022.

## Consequences

- `nimloth-xpath` is larger than XPath needs.
- XSLT, XPath and XQuery can be mixed: `fn:transform` and `fn:load-xquery-module` are
  traits in the function library that a host may set for all of them.
- FLWOR expressions hold their tuples in memory where a clause needs all of them
  (`order by`, `group by`); otherwise one tuple goes through all clauses.
