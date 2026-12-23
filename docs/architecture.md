# Architecture

## Crates and dependency direction

```
nimloth-xdm  ◄── nimloth-xml
    ▲   ▲
    │   └────── nimloth-functions
    │                 ▲
    └──────────── nimloth-xpath
                      ▲
                  nimloth-xsd
                      ▲
            nimloth-xslt, nimloth-xquery
                  ▲
          nimloth-schematron
                      ▲
nimloth (facade: xdm + xml + functions + xpath + xsd + xslt + xquery + schematron)
    ▲
nimloth-cli, nimloth-wasm, tools, tests/integration
```

No cycles. Lower crates never depend on language crates.

| Crate | Owns | Must not know about |
|---|---|---|
| `nimloth-xdm` | `Error`/`Span`/codes, `QName`, atomic types and operations, node arena, `Item`, `Sequence`, `SequenceType` | XML syntax, XPath syntax |
| `nimloth-xml` | Decoding, well-formedness, namespaces, DTDs (incl. validation), `Sink` events, serialization (all string methods) | XPath |
| `nimloth-functions` | `FunctionLibrary`, signatures, conversion rules, `FunctionContext`, `EvaluationLimits`, `Resources`, collations, regex engine, Unicode tables, JSON parser, picture formatting, built-ins | Any expression syntax |
| `nimloth-xpath` | Lexer, parser, AST, static context, compiler/IR, evaluator, also for the expressions of XQuery | File I/O, modules |
| `nimloth-xsd` | Schema documents, components, content models, validation | File I/O (asks a resolver) |
| `nimloth-xslt` | Stylesheets, packages, patterns, transformations, `fn:transform` | File I/O (reads through `Resources`, returns results as values) |
| `nimloth-xquery` | Modules, variables and functions of queries, schema imports, `fn:load-xquery-module` | File I/O (reads through `Resources`) |
| `nimloth-schematron` | Schemas of ISO Schematron, which become stylesheets, findings, SVRL | Patterns and expressions (leaves them to `nimloth-xslt`) |
| `nimloth` | Ergonomic API, file access for schemas, `Validator` (XML Schema and Schematron in one call) | — |
| `nimloth-cli` | The program `nimloth`, with the language server (`src/lsp/`) | — |
| `nimloth-wasm` | Requests, values and pieces of documents between JavaScript and the facade | — |

## Data model

**Documents** (`nimloth-xdm/src/node`) are immutable arenas behind an `Arc`. Each evaluation counts its handles of nodes on its
own, so that threads that share a document do not wait for each other (ADR 0038).
Nodes are stored in document order (pre-order, attributes right after their
element). Each `NodeData` holds kind, parent index, subtree end index, interned
name index, value index, attribute count and namespace-declaration range.
Consequences:

- identity = (document pointer, index); document order = (document id, index);
- `a` is an ancestor of `b` iff `a < b < a.end`;
- child/sibling traversal jumps via `end`; `preceding` needs no extra state;
- names are interned per document; the values of all nodes are in one string, one after the other
  (`Texts` in `node/texts.rs`), into which text is collected directly;
- namespace nodes are not materialized; in-scope namespaces are computed from
  declarations on ancestors (a namespace node is its element and the number of the declaration).

**Function items, maps and arrays** are `Item` variants. `FunctionItem` is
a trait defined in XDM (name, arity, signature, downcasting) and implemented
by the language crates: closures hold compiled IR plus captured values.
Maps keep insertion order, find keys through a hash trie consistent with `op:same-key`,
and share their entries with the maps they were made from (ADR 0024).
Nested values are torn down iteratively (`drop_items`), so depth is limited
only by memory.

**Sequences** have no item, one, or many behind an `Arc`: cloning is cheap,
singletons don't allocate a buffer. Parts of a sequence and joined ones share its memory (ADR 0028). They
are finished values, not lazy ones, but where the first items are enough, the rest is not computed (ADR 0021).

**Atomic values** carry their (possibly derived) type. `Integer` is an `i128`
with a fallback of any size, and `Decimal` an `Integer` plus scale — never `f64` (ADR 0005).

## XPath pipeline

1. `lexer::tokenize` — flat tokens with spans; keywords are names.
2. `parser::parse` — recursive descent per grammar production; QNames are
   resolved immediately against the `StaticContext` (XPath has no prolog);
   nesting is bounded.
3. `compile::compile` — AST → IR: variables to slots (lexical scopes),
   external variables to indices, function calls to `Arc<FunctionDefinition>`,
   `xs:T(...)` to casts, XPST0008/XPST0017 checks, unimplemented spec
   functions to NMLT0002, constant folding (`compile/fold.rs`) that keeps the
   subexpression if folding raises an error.
4. `compile::infer` — static type inference (focus, from the declared
   type of the context item, and variable types),
   static reporting of necessarily failing type errors (sample values run
   through the real operators), and the `E//T[P]` → `E/descendant::T[P]`
   rewrite for predicates whose type can never be numeric.
5. `CompiledExpression` — immutable, `Send + Sync`, reusable. Variables
   live in frames: the main expression and each inline function body have
   their own slots; outer variables used by a function body are captured by
   value when the closure is created.
6. `eval::Evaluator` — explicit `Focus` parameter, slot vector for locals,
   depth and size limits; functions receive a `FunctionContext` view. All
   work is charged to a `WorkBudget` (ADR 0014), which can stop it.

Axis steps collect nodes in axis order, apply predicates (so reverse-axis
positions count from the context node), then return document order. `E1/E2`
sorts and deduplicates node results and rejects mixed node/atomic results.

## XML Schema

The data model knows types only as `SchemaType` (name, base, variety, and a
trait object for parsing and facets) and schemas only as the trait
`SchemaComponents`; XPath and the function library depend on nothing else
(ADR 0013). `nimloth-xsd` implements both in four stages:

1. `loader` — collects schema documents through a resolver, applies `vc:`
   attributes, chameleon inclusion, `redefine` and `override`, and indexes the
   global definitions.
2. `syntax` — checks each document against the grammar of schema documents.
3. `build` — turns definitions into components on demand, then checks the
   constraints that involve finished components (`build/check.rs`).
4. `validate` — walks the document iteratively, builds the typed copy, then
   checks identity constraints and assertions on it.

`content` compiles a particle to a small program. The state of a match is a
set of positions with counter values, so occurrence bounds are never
unrolled; models without counters use precomputed position sets. Unique
Particle Attribution and Content Type Restricts explore the same states under
a work budget.

`schemas.xsd` and `functions.xsd` are the built-in schema documents, read
when a schema imports their namespaces and no other document defines them.

## XSLT

`nimloth-xslt` (ADR 0022) compiles a stylesheet in three stages and executes the last
one:

1. `loader` — reads modules through `Resources`, evaluates static variables and
   parameters, applies `use-when` and shadow attributes, and joins the modules in the
   order of their import precedence.
2. `compile` — checks elements against the table in `syntax.rs`, finds the winning
   declarations, applies packages (`packages.rs`), and compiles instructions,
   patterns and the expressions in them to the `Program` in `ir.rs`. Components are
   numbered symbols, so that overriding one changes all uses.
3. `run` — executes instructions with a `Cx` (focus, current rule, group, tunnel
   parameters and so on) and writes to an `Out`, which builds a tree or a
   sequence. Global variables, keys and accumulators are computed when needed.

Expressions run in the XPath evaluator with a `Host`, through which the functions of
XSLT (`current-group()`, `key()`, functions of the stylesheet) reach the `Runtime`.
Compiling and running happen on a thread with a stack of 256 MiB.

Documents of streamable constructs are read while instructions run (ADR 0031): their nodes are
those of the data model, with content that a `DocumentReader` provides when somebody wants it.
Results can be written in the same way, part by part.

## XQuery

The expressions of XQuery are part of the pipeline above (ADR 0023): the parser in its
XQuery mode reads a whole module, with tokens on demand, and FLWOR expressions,
constructors and the rest have nodes in the tree and the IR of their own. A FLWOR
expression is a chain of clauses through which each tuple goes; `order by` and
`group by` collect them.

`nimloth-xquery` compiles modules to one program:

1. `compile` finds the imported modules, also in cycles, gives numbers to
   their functions and variables, imports schemas, checks what is visible where, and
   compiles the bodies.
2. `run` has the `Runtime`, the `Host` of the evaluator: it calls functions by number
   and computes variables and the context item when they are first needed.
3. `options` makes the serialization parameters from the prolog.

## Schematron

`nimloth-schematron` (ADR 0033): `load` reads the documents of a schema with inclusions in place, `model` resolves
abstract patterns and rules, phases and references, `sheet` makes a stylesheet for each pattern, and `schema` runs
them. They yield arrays with nodes, which `report` turns into findings and, on request, SVRL.

## WebAssembly

`nimloth-wasm` is a program for `wasm32-wasip2` that JavaScript calls once per request
(ADR 0025): `main` reads a request, `Session` executes it and keeps documents and
compiled programs by number, and the response has the values. `js/nimloth.js` wraps
the numbers in objects, frees what the garbage collector finds, and starts a new
instance after a crash. While a stylesheet runs, the module can ask JavaScript for the next piece of a
document and pass on pieces of results (`src/host.rs`, `js/streams.js`, ADR 0032) and
call functions of the script (`src/functions.rs`, `js/host.js`, ADR 0035). The other crates know nothing of JavaScript.

## Language server

`nimloth lsp` (ADR 0037) is a part of `nimloth-cli`: it keeps the documents of the open folders and how they refer to each
other, checks them with the same crates that run them, and finds names in documents that are not complete.

## Stack safety

Parsing, compiling and evaluating nested expressions is recursive. Each
phase creates a `nimloth_xdm::stack::StackGuard` that measures stack growth by
comparing addresses of locals (safe Rust) and fails cleanly when the budget
(default 512 KiB) is exceeded; fixed nesting caps bound the AST depth so that
dropping trees stays safe. Rows of operators do not nest from 33 on: the parser groups those of `and`, `or`, `||`
and `|` as a balanced tree and makes a list of calculations (`Run` in `parser/expr.rs`, `Calculation`). The parser uses precedence climbing so a nesting
level costs few frames. Walks over documents (serialization, `deep-equal`,
`base-uri`, string values, axes), JSON parsing and conversion, regex
matching and nested values are iterative and unbounded by stack; regex
parsing is recursive with a nesting cap of 200.

Stylesheets and queries run on threads with a stack of their own (`with_stack`). Without
threads, or within `on_this_stack`, all programs of a call share one stack and its
budget.

## Diagnostics

One `Error` type everywhere: code QName (`err:` or `nmlt:`), category, message,
span, line/column, optional cause. Compilation and evaluation attach the span
of the innermost failing expression and compute line/column from the source.

## Extensibility

- Functions: `FunctionLibrary::register` with a `FunctionSignature` and a
  `fn(&mut dyn FunctionContext, &[Sequence]) -> Result<Sequence>`; install via
  `StaticContext::set_functions`. `nimloth-xslt` adds its functions and those of the
  stylesheet like this; `FunctionDefinition::of_host` gives them the state of the
  language around the expression.
- Parsing: `nimloth_xml::parse_events` with a custom `Sink`.
- Resources: `Resources` (nimloth-functions) carries host-registered
  documents, text resources, collections, file access and environment
  variables into the dynamic context (ADR 0012). External
  entities and DTDs of documents come from a `ResourceResolver` in
  `ParseOptions`, or from that of the `Resources` (ADR 0015).

## Function library internals (nimloth-functions)

- `unicode/`: generated Unicode 18.0 tables (ADR 0009), category/block
  lookup, normalization forms.
- `regex/`: parser → tree → program → backtracking machine (ADR 0010).
- `collation.rs`: codepoint, HTML ASCII and UCA collations; `uca.rs`: the
  Unicode Collation Algorithm with the table `unicode/ducet.rs` (ADR 0016);
  `tailoring.rs`: the rules of languages in `unicode/tailorings.rs` and the order
  of scripts (ADR 0019).
- `zones/`: IANA time zones for `fn:format-dateTime` (ADR 0017).
- `languages/`: names of months and days, rules for number words (ADR 0018).
- `json.rs`: event-based JSON parser with an explicit stack.
- `format/`: numbering sequences, `format-number`, date/time pictures.
- `resources.rs`: `Resources` and text decoding.
- Function items returned by built-ins (`random-number-generator`) are
  `NativeClosure`s, which the evaluator calls with captured arguments.
