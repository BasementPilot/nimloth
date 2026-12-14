# 0003 — Resolve QNames while parsing XPath

**Status:** accepted

**Context.** XPath (unlike XQuery) has no prolog: the static context is fully
known before parsing, and the default namespace for an unprefixed name depends
on the syntactic position (element test, attribute test, function, variable, type).

**Decision.** The parser receives the `StaticContext` and produces an AST of
expanded QNames, raising XPST0081 immediately.

**Consequences.** Simpler AST and compiler. XQuery will need a separate
resolution pass because its prolog declares namespaces; its parser can reuse
the lexer and grammar pieces but must defer resolution.
