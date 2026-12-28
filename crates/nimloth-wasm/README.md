# Nimloth for JavaScript

XPath 3.1, XML Schema 1.1, ISO Schematron, XSLT 3.0 and XQuery 3.1 in browsers,
Node.js, Deno and Bun. One WebAssembly module and five scripts, no dependencies.

## Installation

```sh
npm install nimloth
```

The package consists of `nimloth.js`, `host.js`, `streams.js`, `wasi.js`, `wire.js`, the types for TypeScript in `nimloth.d.ts`, and
`nimloth.wasm` (8 MB), which must be next to them. Without npm, take them from a
[release](https://github.com/BasementPilot/nimloth/releases).

## Use

```js
import { load } from "nimloth";

const nimloth = await load();      // or load(url), load(response), load(bytes)

const books = nimloth.parse("<books><book price='42'>Rust</book></books>");
nimloth.xpath("//book[@price > $min]/string()", { context: books, variables: { min: 20 } });
// [ "Rust" ]
```

Expressions, schemas, stylesheets and queries can be compiled once and used often:

```js
const schema = nimloth.compileSchema(xsd);
const { valid, violations, document } = schema.validate(xml);

const rules = nimloth.compileSchematron(sch, { phase: "#ALL" });
rules.validate(xml).findings;     // [ { id: "BR-01", message: "…", location: "/Q{}invoice[1]", line: 1, … } ]

// Both in one call, with one list of problems:
nimloth.validate(xml, { schema, rules, hints: "warning" }).problems;

const sheet = nimloth.compileStylesheet(xsl, { uri: "https://example.org/main.xsl" });
const result = sheet.transform(xml, { parameters: { title: "Books" } });
result.text;                      // the principal result
result.secondary;                 // those of xsl:result-document

const query = nimloth.compileQuery("declare variable $n external; (1 to $n) ! <i>{.}</i>");
query.execute(null, { variables: { n: 3 } }).text;
```

`nimloth.transform(…)` and `nimloth.query(…)` do both at once. `nimloth.d.ts` describes
every option; unknown ones are errors. (The parameters of `serialize` are those of `fn:serialize`, which
ignores what it does not know.)

`schema.validateStream(pieces)` and, for web streams and files, `await schema.validateStreamAsync(file.stream())` validate documents
that do not fit the memory. With the option `profile`, transformations and rules also tell which part of the program took how long.

### Your own functions

Programs can call functions of yours. Their names need a namespace, and the declared types say what they get and give:

```js
const options = {
  namespaces: { my: "urn:example:my" },
  functions: {
    "my:rate": { parameters: ["xs:string"], result: "xs:decimal", call: (currency) => rates[currency] },
  },
};
nimloth.xpath("my:rate('EUR') * 100", options);

const sheet = nimloth.compileStylesheet(xsl, options);
sheet.transform(xml, { functions: { "my:rate": (currency) => todaysRates[currency] } });   // for this run
```

- A parameter whose type ends with `*` or `+` is an array, any other one item or `null`.
- Nodes cannot be arguments. With a type such as `xs:string`, the function gets their value. It can return nodes that you have.
- What a function throws is the `cause` of the `NimlothError`, unless the program catches it.
- The same arguments must give the same result during a run. The instance can do nothing else in the meantime.
- `streamAsync` waits for functions that return promises.
- A stylesheet that `fn:transform` starts does not know them. A module that `fn:load-xquery-module` loads declares them as `external`.

### Values

| Data model | JavaScript |
|---|---|
| sequence | array; `null` and `undefined` are empty sequences |
| `xs:string`, `xs:untypedAtomic`, `xs:anyURI` | string |
| `xs:boolean` | boolean |
| `xs:double`, `xs:float`, `xs:integer` below 2⁵³ | number |
| larger `xs:integer` | BigInt |
| other atomic values | `Atomic` with `type` and `value` |
| node | `Node` |
| map | `Map`, whose values are sequences; plain objects as input |
| array | `XdmArray`, whose members are sequences |
| function | `XdmFunction`, which can only be passed on |

Whole numbers become `xs:integer`, others `xs:double`. `Date` becomes `xs:dateTime`, and
`Uint8Array` becomes `xs:base64Binary`. For any other type use `new Atomic("date", "2026-12-16")`.

Strings that expressions make have the characters of XML 1.0. With the option
`xmlVersion: "1.1"` they can also have control characters.

A string as a *document* is XML; a string as `context` of an expression is a string.

### Files

Programs cannot read anything by themselves. What `fn:doc`, `xsl:import`, `import module`
or `xs:include` shall find must be there before the call, by its absolute URI:

```js
const resources = nimloth.resources({
  files: { "https://example.org/lib.xsl": await (await fetch("lib.xsl")).text() },
});
nimloth.compileStylesheet(xsl, { uri: "https://example.org/main.xsl", resources });
```

With `entities: true`, documents can refer to the same files as external entities and DTDs.
With `xinclude: true`, `xi:include` elements are replaced by what they refer to there (XInclude 1.1): in the options of
`parse` for that document, and in `resources` for those that programs read and the source of a program, if it is text.

### Documents larger than the memory

Stylesheets can transform a document while it is read, if its initial mode is declared with `<xsl:mode streamable="yes"/>`
and follows the rules for it (XSLT 3.0 §19; `checkStreamability: true` reports what does not). In the meantime,
results are passed on:

```js
const sheet = nimloth.compileStylesheet(xsl, { checkStreamability: true });
const { body } = await fetch("large.xml");
const { streamedDocuments } = await sheet.streamAsync(body, {
  output: (uri) => openWritableStream(uri),    // for each result; null is the principal one without `outputUri`
});
```

- Sources are web streams, `Blob` and `File`, iterables of `Uint8Array`, also asynchronous ones, or functions that return one of
  them. A function can be called again if a stylesheet needs a document twice. Further documents for
  `xsl:source-document` are in the option `streams`, by absolute URI.
- `output` returns a `WritableStream`, a function that gets each piece, or an object with `write`, `close` and `abort`. The
  transformation waits for their promises. If it fails, parts of the results may have been written.
- `streamedDocuments` is 0 if the document had to be read into memory.
- While it runs, the instance can do nothing else. `new Nimloth(module)` with a compiled module makes further ones.

`streamAsync` needs an engine that can suspend WebAssembly (JavaScript Promise Integration), such as Node.js 26 and
current browsers with Chromium; `canStreamAsync` says whether this one can. `sheet.stream` is the same without promises and works everywhere, for
example with files in Node.js, Deno and Bun:

```js
import { openSync, readSync, writeSync } from "node:fs";

function* pieces(path) {
  const file = openSync(path);
  for (;;) {
    const piece = new Uint8Array(65536);
    const length = readSync(file, piece);
    if (length === 0) return;
    yield piece.subarray(0, length);
  }
}
const target = openSync("result.xml", "w");
sheet.stream(() => pieces("large.xml"), { output: () => (piece) => { writeSync(target, piece); } });
```

### Errors

All are `NimlothError` with `code` (such as `XPST0003`), `category`, `reason`, `line` and
`column`. The category `limit` means that nothing is known about the result.

### Untrusted input

Give `maxSteps` to every call. Calls other than `streamAsync` are synchronous: to keep a page responsive or to end
a call from outside, run Nimloth in a worker and end that with `terminate()`.
See [docs/security.md](https://github.com/BasementPilot/nimloth/blob/main/docs/security.md).

### Memory

The module keeps documents, results and programs until the garbage collector finds that
nobody has them any more. It does not know how large they are, and it has no chance to
run during a long loop: call `free()` there, or declare them with `using`, which does so at
the end of the block. WebAssembly never gives memory back to the system; `nimloth.close()`
lets go of all of it.

### Stack

The option `stack` of `load` says how deeply programs can recurse. The default of 576 KiB is
enough for 170 to 400 nested calls of functions or templates, and safe with the stacks
that engines have by default. For more, the stack of the engine must be larger too:

```js
new Worker("worker.mjs", { resourceLimits: { stackSizeMb: 8 } });   // Node.js
const nimloth = await load(undefined, { stack: 5 * 2 ** 20 });       // in the worker, 2,000 to 3,000 calls
```

## In a browser

The content security policy of a page needs `'wasm-unsafe-eval'` in `script-src`.

## Building

In a clone of the [repository](https://github.com/BasementPilot/nimloth), with Rust, the target `wasm32-wasip2`
(`rustup target add wasm32-wasip2`) and Node.js, in `crates/nimloth-wasm`:

```sh
node build.mjs            # writes js/nimloth.wasm
node --expose-gc test/run.mjs
node test/serve.mjs       # the tests in a browser: http://localhost:8017/test/index.html
```

How it works, and why there is no `unsafe`: [ADR 0025](https://github.com/BasementPilot/nimloth/blob/main/docs/decisions/0025-webassembly-without-unsafe.md).

## License

MIT or Apache-2.0, at your option. The module has tables that are generated from data of Unicode, Inc. (Unicode License V3)
and the WHATWG (BSD 3-Clause), and definitions from documents of the W3C. The notices are in `THIRD-PARTY.md` and
`LICENSES`, which are part of the package.
