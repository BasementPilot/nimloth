# 35. Functions of the host in stylesheets, queries and JavaScript

## Context

ADR 0034 gave XPath functions that the host answers for each evaluation, with borrowed data. Stylesheets and queries run on a stack of their
own, in another thread where the system has threads, and their state can be kept by function items that leave them. They cannot borrow
from the caller without `unsafe`. JavaScript had no functions of its own at all, and the module is busy while it runs a program.

## Decision

- `StylesheetBuilder`, `QueryBuilder` and the builder of Schematron have `function` and `declare_function` as well, with a `QName`: there are no
  prefixes before there is a program. A name needs a namespace that is not reserved (`nmlt:NMLT0005`).
- What answers the calls is a `SharedFunctionHost`, an `Arc` of a `FunctionHost` that is `Send` and `Sync`. A function item that leaves a program keeps
  it. The programs that `fn:transform` and `fn:load-xquery-module` start get it too, but not the declarations: a library module has to declare
  the functions as `external`, and a stylesheet that `fn:transform` starts does not know them.
- In XSLT these are extension functions (§24.1). They are visible in all packages and in static expressions, where declared
  ones have no host yet (`XPDY0002`). A function of the stylesheet with the same name and number of parameters wins,
  unless it says `override-extension-function="no"` (§10.3.1). `xsl:evaluate` sees them, but not where
  the package has a function of its own that is hidden.
- In XQuery, a module may declare them as `external`, but need not. One with a body for the same function is `XQST0034`.
- For streamability they have the rules of functions that are not declared streamable: atomic parameters absorb, nodes are the error `XTSE3430` on request.
- JavaScript answers through the import that also transports pieces of documents (ADR 0032), with a new operation. The declaration says
  the types and can have a function as the default; each run can have another one. `streamAsync` waits for promises.
- Arguments for JavaScript cannot be nodes or function items: a script would have to ask the module about them, which is busy. That is
  `nmlt:NMLT0002`. With an atomic type, nodes arrive as their values. Results can be nodes that the script already has.
- JavaScript has only strings and numbers for many atomic types. Where the declared result is atomic, they become that type.
  Nothing is rounded: 1.5 for `xs:integer` is `XPTY0004`.
- What a JavaScript function throws is kept outside of the module. The error carries its number, so that `cause` is the very same value.

## Consequences

Hosts of stylesheets and queries cannot borrow; they share data with `Arc`, or with a `Mutex` if it changes. Expressions keep the cheaper, borrowed host.

A function item that leaves a program in JavaScript cannot call its functions any more (`XPDY0002`): keeping the closures would need a count of
references across the border.
