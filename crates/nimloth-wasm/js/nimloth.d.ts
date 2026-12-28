/**
 * Nimloth for JavaScript: XPath 3.1, XML Schema 1.1, Schematron, XSLT 3.0, XQuery 3.1.
 *
 * All calls but {@link Stylesheet.streamAsync} are synchronous. Errors are thrown as {@link NimlothError}.
 */

/**
 * Loads the module.
 * @param source the module or where it is, by default `nimloth.wasm` next to the script
 */
export function load(
  source?: WebAssembly.Module | BufferSource | Response | URL | string | Promise<Response | BufferSource | WebAssembly.Module>,
  options?: LoadOptions,
): Promise<Nimloth>;

export interface LoadOptions {
  /**
   * How many bytes of stack a call may use: 64 KiB to 14 MiB, 576 KiB by default.
   * More allows deeper recursion, but engines have a stack of their own for
   * WebAssembly, which must be larger as well (in Node.js `--stack-size`, or
   * `resourceLimits.stackSizeMb` of a worker).
   */
  stack?: number;
}

/** An instance of the module, with the documents and programs it holds. */
export class Nimloth {
  /** Compiling a module of this size at once is not allowed everywhere; use {@link load}. */
  constructor(module: WebAssembly.Module, options?: LoadOptions);

  readonly version: string;
  readonly unicodeVersion: string;

  /** Parses a document. The result is its document node. */
  parse(source: Source, options?: ParseOptions): Node;

  /** Parses a document and checks it against its document type definition. */
  validateDtd(source: string | Uint8Array | ArrayBuffer, options?: ParseOptions & { maxViolations?: number }): Validation;

  /** `fn:serialize`. An object becomes a map, an array a sequence. */
  serialize(value: Input, parameters?: SerializationParameters): string;

  /** Prepares files and collections for any number of calls. */
  resources(resources: ResourceOptions): Resources;

  /** Evaluates an XPath expression. */
  xpath(expression: string, options?: XPathOptions & Omit<EvaluateOptions, "functions"> & { context?: Input }): Item[];
  /** `variables` has the names of the variables that the expression may use. */
  compileXPath(expression: string, options?: XPathOptions & { variables?: string[] }): Expression;

  /** Compiles a schema from one document or several. */
  compileSchema(documents: Source | Source[], options?: SchemaOptions): Schema;

  /** Validates a document with a schema, with rules of Schematron, or with both, in one report. */
  validate(document: Source, options: DocumentOptions): DocumentReport;

  /** Compiles a schema of ISO Schematron. */
  compileSchematron(schema: Source, options?: SchematronOptions): Schematron;

  /** Compiles and runs a stylesheet. */
  transform(stylesheet: Source, source: Source | null, options?: StylesheetOptions & Omit<TransformOptions, "functions">): TransformResult;
  compileStylesheet(stylesheet: Source, options?: StylesheetOptions): Stylesheet;

  /** Compiles and runs a query. */
  query(query: string | Uint8Array, options?: QueryOptions & Omit<EvaluateOptions, "functions"> & { context?: Input }): Result;
  /** `variables` has the names of variables that the query uses without declaring them. */
  compileQuery(query: string | Uint8Array, options?: QueryOptions & { variables?: string[] }): Query;

  /** Gives all memory back. Nothing of this instance can be used any more. */
  close(): void;
}

/**
 * A document: text, bytes in any encoding that XML names, or a node. The
 * encoding that the XML declaration of a string names does not count.
 */
export type Source = string | Uint8Array | ArrayBuffer | Node;

/**
 * An item of a result. Strings, untyped values and URIs are strings; doubles,
 * floats and integers below 2⁵³ are numbers; larger integers are BigInts; maps
 * have sequences as values. The other atomic values are {@link Atomic}.
 */
export type Item = string | number | bigint | boolean | Atomic | Node | XdmArray | XdmFunction | Map<Item, Item[]>;

/**
 * A value for an expression. Arrays are sequences, also within each other,
 * and `null` and `undefined` are empty ones. Whole numbers below 2⁵³ become
 * `xs:integer`, other numbers `xs:double`, `Date` `xs:dateTime`, `Uint8Array`
 * `xs:base64Binary`, plain objects and `Map` maps.
 */
export type Input =
  | Item
  | Date
  | Uint8Array
  | null
  | undefined
  | Input[]
  | Map<Input, Input>
  | { [key: string]: Input };

/** Values by name: `local`, `prefix:local` or `Q{uri}local`. */
export type Values = { [name: string]: Input } | Map<string, Input>;

/** An atomic value that has no counterpart in JavaScript. */
export class Atomic {
  /**
   * @param type a built-in type, with or without `xs:`
   * @param value its text; for `QName` in the form `Q{uri}local`
   */
  constructor(type: string, value: string, prefix?: string | null);
  /** The type without prefix, such as `date`. */
  readonly type: string;
  readonly value: string;
  /** The prefix of a `QName`. */
  readonly prefix: string | null;
  toString(): string;
}

/** An array of the data model. Its members are sequences. */
export class XdmArray implements Iterable<Input[]> {
  /** A member that is not an array is a sequence of one item. */
  constructor(members?: Iterable<Input>);
  readonly members: Item[][];
  readonly length: number;
  [Symbol.iterator](): Iterator<Item[]>;
}

/** What an instance holds. The garbage collector frees it, `free` at once, or `using` at the end of the block. */
interface Held {
  free(): void;
  [Symbol.dispose](): void;
}

declare global {
  /** As in the library `esnext.disposable` of TypeScript, for programs that do not have it. */
  interface SymbolConstructor {
    readonly dispose: unique symbol;
  }
}

/** A node. All nodes of one result are freed together. */
export class Node implements Held {
  private constructor();
  readonly kind: "document-node" | "element" | "attribute" | "text" | "comment" | "processing-instruction" | "namespace-node";
  /** The name with its prefix. */
  readonly name: string | null;
  readonly localName: string | null;
  readonly namespace: string | null;
  readonly prefix: string | null;
  /** The string value. */
  readonly text: string;
  readonly children: Node[];
  readonly attributes: Node[];
  readonly parent: Node | null;
  readonly root: Node;
  readonly baseUri: string | null;
  readonly documentUri: string | null;
  /** The line in the document, for elements that `parse` has read. */
  readonly line: number | null;
  /**
   * The names of the entities that the document of the node lacks, after
   * `parse` with the option `skipUnknownEntities`.
   */
  readonly skippedEntities: string[];
  /** The typed value, which depends on the schema that validated the node. */
  readonly typedValue: Item[];
  attribute(localName: string, namespace?: string | null): string | null;
  isSameNode(other: unknown): boolean;
  /** Evaluates an XPath expression with this node as context. */
  xpath(expression: string, options?: XPathOptions & Omit<EvaluateOptions, "functions">): Item[];
  serialize(parameters?: SerializationParameters): string;
  toString(): string;
  free(): void;
  [Symbol.dispose](): void;
}

/** A function. It can be passed on as a variable. */
export class XdmFunction implements Held {
  private constructor();
  readonly name: string | null;
  readonly arity: number;
  free(): void;
  [Symbol.dispose](): void;
}

export class NimlothError extends Error {
  /** The code of the specification, such as `XPST0003`, or `NMLT…`. */
  readonly code: string | null;
  readonly namespace: string | null;
  /**
   * `limit`: a limit of the call or of the memory was reached, so that
   * nothing is known about the result. `internal`: Nimloth has a bug.
   */
  readonly category: "static" | "type" | "dynamic" | "input" | "limit" | "unsupported" | "internal";
  /** The message without code and place. */
  readonly reason: string;
  readonly line: number | null;
  readonly column: number | null;
  /** The URI of the stylesheet or the module. */
  readonly module: string | null;
  /** The value that `fn:error` was called with. */
  readonly value: Item[];
  /** What `xsl:message` said before the error. */
  readonly messages: Message[];
}

export interface ParseOptions {
  /** The document URI, which is also the base URI. */
  uri?: string;
  baseUri?: string;
  resources?: Resources | ResourceOptions;
  /**
   * Whether references to entities that are not known are left out instead of
   * being an error: to external ones that `resources` do not provide, and to
   * those that a DTD may declare that they do not provide. Programs then do not
   * know that something is missing, but `Node.skippedEntities` tells it.
   */
  skipUnknownEntities?: boolean;
  /**
   * Whether white space is left out in elements that can only contain elements
   * by their DTD.
   */
  skipElementWhitespace?: boolean;
  /**
   * Whether `xi:include` elements are replaced by the documents, parts of
   * documents and texts that they refer to (XInclude 1.1). These are `files` of
   * `resources`, which need the option `entities`.
   */
  xinclude?: boolean;
  /**
   * Whether included elements get `xml:base` and `xml:lang` where these would
   * otherwise mean something else (true by default). Schemas may not know them.
   */
  xincludeFixup?: boolean;
  maxSteps?: number;
}

/** What documents and programs can read. There is nothing else. */
export interface ResourceOptions {
  /**
   * Documents, texts and modules by absolute URI: for `fn:doc`,
   * `fn:unparsed-text`, `xsl:import`, `import module`, `xs:include` and so on.
   */
  files?: { [uri: string]: Source } | Map<string, Source>;
  /** For `fn:collection`. The default collection has an empty URI. */
  collections?: { [uri: string]: Input } | Map<string, Input>;
  /** For `fn:environment-variable`. */
  environment?: { [name: string]: string };
  /**
   * Whether documents can refer to these files as external entities and
   * document type definitions. Others are errors then.
   */
  entities?: boolean;
  /**
   * What `fn:default-language` gives, such as "fr-CA", "en" by default. It is
   * also the language of number words, months and so on if programs name none.
   */
  defaultLanguage?: string;
  /** The option of `parse` for the documents that programs read, and for the source of a program if it is text. */
  skipUnknownEntities?: boolean;
  /** The option of `parse` for the documents that programs read, and for the source of a program if it is text. */
  skipElementWhitespace?: boolean;
  /** The option of `parse` for the documents that programs read, and for the source of a program if it is text. */
  xinclude?: boolean;
  /** The option of `parse` for the documents that programs read, and for the source of a program if it is text. */
  xincludeFixup?: boolean;
}

export class Resources implements Held {
  private constructor();
  free(): void;
  [Symbol.dispose](): void;
}

/** Settings for compiling. */
export interface CompileOptions {
  /** Namespaces by prefix. That of the empty prefix is for elements and types. */
  namespaces?: { [prefix: string]: string } | Map<string, string>;
  /**
   * Functions that JavaScript answers, with names such as `my:rate` or `Q{urn:my}rate`. They need a namespace, whose
   * prefix can be one of `namespaces`.
   */
  functions?: FunctionDeclarations;
  resources?: Resources | ResourceOptions;
  /** A limit for untrusted input: `XPDY0130` beyond. */
  maxSteps?: number;
  /**
   * The version of XML that the program follows, "1.0" by default. With "1.1"
   * strings can have the controls from U+0001 on, and constructors of XQuery
   * can undeclare prefixes. Documents have a version of their own, and so does
   * the output.
   */
  xmlVersion?: "1.0" | "1.1";
}

export interface XPathOptions extends Omit<CompileOptions, "resources"> {
  baseUri?: string;
  /** The URI of the default collation. */
  collation?: string;
  /** Its types and declarations are known to the expression. */
  schema?: Schema;
}

/**
 * A function that programs can call. It must give the same result for the same arguments
 * during a run: it may be called more or less often, and in another order, than the program suggests.
 */
export interface FunctionDeclaration {
  /**
   * The types of the parameters, such as `xs:string` or `xs:integer*`. Nodes and functions cannot be
   * arguments (`NMLT0002`): with an atomic type, the function gets the value of a node.
   */
  parameters?: string[];
  /** The type of the result; `item()*` by default. */
  result?: string;
  /** Answers the calls, unless the option `functions` of a run has another function. */
  call?: HostFunction;
}

/**
 * Answers the calls of a function. An argument is an array if the type ends with `*` or `+`. Otherwise it is one
 * item, or `null` if there is none.
 *
 * If the declared result is atomic, strings become that type (`"2026-12-19"` an `xs:date`), and numbers `xs:decimal`,
 * `xs:float` or `xs:double`. What the function throws ends the program, unless that catches it, and is the `cause` of the
 * error. The code of the error is `FOER0000`, or that of a {@link NimlothError}.
 *
 * Nothing can be done with the instance during the call. Only {@link Stylesheet.streamAsync} waits for promises.
 */
export type HostFunction = (...args: any[]) => Input | Promise<Input>;

/** Functions by name; several with the same name differ in the number of parameters. */
export type FunctionDeclarations =
  | { [name: string]: FunctionDeclaration | FunctionDeclaration[] }
  | Map<string, FunctionDeclaration | FunctionDeclaration[]>;

/** Settings for running a program. */
export interface RunOptions {
  /** What answers the calls of functions in this run, by the names that they were declared with. */
  functions?: { [name: string]: HostFunction } | Map<string, HostFunction>;
  resources?: Resources | ResourceOptions;
  maxSteps?: number;
  /** The implicit timezone in minutes east of UTC, which is the default. */
  timezone?: number;
  /** What `fn:current-dateTime` says, by default the current time. */
  now?: Date | string;
  /** Receives the calls of `fn:trace` once the program has ended. */
  onTrace?: (value: Item[], label: string | null) => void;
}

export interface EvaluateOptions extends RunOptions {
  variables?: Values;
}

export class Expression implements Held {
  private constructor();
  evaluate(context?: Input, options?: EvaluateOptions): Item[];
  free(): void;
  [Symbol.dispose](): void;
}

export interface SchemaOptions {
  /** The URI of the documents, for `xs:include` and `xs:import`. */
  uri?: string;
  resources?: Resources | ResourceOptions;
  maxSteps?: number;
  /**
   * Accepts restrictions that declare an element or attribute which the base type
   * allows only through a strict wildcard, without a global declaration. XSD 1.0
   * permits them, XSD 1.1 does not. `warnings` names them.
   */
  allowUndeclared?: boolean;
}

export class Schema implements Held {
  private constructor();
  /** What `allowUndeclared` permitted, and simple types that are not in the schema because of a facet that is not known. */
  readonly warnings: string[];
  validate(document: Source, options?: ValidateOptions): Validation;
  /**
   * Validates a document that comes in pieces and does not stay in memory. `path` does not say which of several
   * elements with the same name is meant, but `line` does; and identity constraints are only checked until there is
   * another violation.
   */
  validateStream(source: StreamSource, options?: ValidateOptions): StreamValidation;
  /** The same, where the source may take its time (see {@link canStreamAsync}). */
  validateStreamAsync(source: AsyncStreamSource, options?: ValidateOptions): Promise<StreamValidation>;
  free(): void;
  [Symbol.dispose](): void;
}

export interface StreamValidation {
  valid: boolean;
  violations: Violation[];
}

/** Options for {@link Nimloth.validate}. */
export interface DocumentOptions {
  schema?: Schema | null;
  rules?: Schematron | Schematron[];
  /**
   * Findings whose role, severity or one of whose flags is one of these words are only hints: a document with them
   * is still valid.
   */
  hints?: string | string[];
  /**
   * Whether the rules are also applied to documents that do not conform to the schema; false by default, as an error in
   * one of their expressions would hide what is wrong with the structure.
   */
  rulesAlways?: boolean;
  schemaOptions?: ValidateOptions;
  /** For all schemas of Schematron. */
  rulesOptions?: SchematronValidateOptions;
}

export interface DocumentReport {
  /** Whether there are no problems but hints. */
  valid: boolean;
  /** Whether the document conforms to the schema, which is also so if there is none. */
  conforms: boolean;
  /** Those of the schema, and then those of the rules. */
  problems: Problem[];
  /** The reports for `rules` in their order; empty if the rules were left out. */
  reports: SchematronReport[];
}

export interface Problem {
  source: "schema" | "rules";
  /** The rule of the specification of XML Schema, or the ID of the assertion. */
  code: string | null;
  message: string;
  /** A path such as `/order/item[2]` for the schema, and an XPath expression for rules. */
  location: string;
  line: number | null;
  isHint: boolean;
  /** The number of the schema of Schematron, from 0. */
  rules: number | null;
  /** All that is known about what a rule has found. */
  finding: Finding | null;
}

export interface ValidateOptions {
  /** Whether the document element can be unknown to the schema. */
  lax?: boolean;
  /** The type of the document element, as `local` or `Q{uri}local`. */
  rootType?: string;
  /** Whether IDs must be unique and references to them have a target; true by default. */
  checkIds?: boolean;
  /** Whether `xml:id` is an ID without declaration as well. */
  xmlIds?: boolean;
  /** 100 by default. */
  maxViolations?: number;
  maxSteps?: number;
}

export interface Validation {
  valid: boolean;
  violations: Violation[];
  /**
   * The document with types and default values. `null` if it does not conform
   * to the schema; one that does not conform to its DTD is there.
   */
  document: Node | null;
}

export interface Violation {
  /** The rule of the specification, such as `cvc-type.3.1.3` or `Element Valid`. */
  rule: string;
  message: string;
  /** Where it is, for schemas. */
  path?: string;
  /** The line, for schemas if the document was given as text or parsed with `parse`. */
  line?: number | null;
  column?: number | null;
}

export interface SchematronOptions {
  /** Functions for the expressions of the schema, as in {@link CompileOptions}. */
  functions?: FunctionDeclarations;
  /** Prefixes for the names of `functions`. */
  namespaces?: { [prefix: string]: string } | Map<string, string>;
  /** The URI of the schema, for what it includes. */
  uri?: string;
  /**
   * The phase to validate: a name, `#ALL` for all patterns, or `#DEFAULT` for the one
   * that the schema names, which is the default. With `#ANY` the first one counts whose condition (`when`)
   * holds for the document.
   */
  phase?: string;
  /** With the documents that the schema includes and the modules that it imports. */
  resources?: Resources | ResourceOptions;
  maxSteps?: number;
}

/** A schema of ISO Schematron, compiled for one phase. */
export class Schematron implements Held {
  private constructor();
  readonly title: string | null;
  /** `#ALL` for all patterns, and `#ANY` if it depends on the document. */
  readonly phase: string;
  /** The names of all phases of the schema. */
  readonly phases: string[];
  /** What is suspicious about the schema. */
  readonly warnings: string[];
  validate(document: Source, options?: SchematronValidateOptions): SchematronReport;
  free(): void;
  [Symbol.dispose](): void;
}

export interface SchematronValidateOptions {
  /** What answers the calls of functions, as in {@link RunOptions}. */
  functions?: { [name: string]: HostFunction } | Map<string, HostFunction>;
  /** With the documents that rules refer to. */
  resources?: Resources | ResourceOptions;
  /** For all patterns together. */
  maxSteps?: number;
  /** Whether the result has the report in SVRL as well. */
  svrl?: boolean;
  /** Whether the result says what took how long, which makes the validation slower. */
  profile?: boolean;
}

export interface SchematronReport {
  /** Whether nothing was found. Schemas can use findings for hints; see `role`, `flags` and `severity`. */
  valid: boolean;
  findings: Finding[];
  /**
   * Errors in the contexts of rules, one for each context: such a rule does not apply to the node, which can hide what
   * it would have found.
   */
  warnings: string[];
  /** How many times a rule was applied. With 0 the schema may be for other documents. */
  firedRules: number;
  /** The phase, also the one that the document has chosen. */
  phase: string;
  /** The report in SVRL, if the option `svrl` is set. */
  svrl: Node | null;
  /** What took how long, if the option `profile` is set. */
  profile: ProfileEntry[] | null;
}

/** An assertion that failed, or a report that is there. */
export interface Finding {
  kind: "assert" | "report";
  id: string | null;
  message: string;
  /** The place as an XPath expression. */
  location: string;
  /** The line, if the document was given as text or parsed with `parse`. */
  line: number | null;
  test: string;
  role: string | null;
  flags: string[];
  severity: string | null;
  /** The ID of the pattern. */
  pattern: string | null;
  rule: { id: string | null; context: string; role: string | null; flags: string[] };
  diagnostics: FindingNote[];
  properties: FindingNote[];
  node: Node;
}

export interface FindingNote {
  id: string;
  language: string | null;
  text: string;
}

export interface StylesheetOptions extends CompileOptions {
  /** The URI of the stylesheet, for `xsl:import` and the like. */
  uri?: string;
  /** Parameters with `static="yes"`. */
  staticParameters?: Values;
  /** Packages for `xsl:use-package`. */
  packages?: Source[];
  /** Schemas for `xsl:import-schema`. */
  schemas?: Source | Source[];
  /**
   * Whether `disable-output-escaping` has an effect. By default it is ignored,
   * with a warning, so that results are well-formed.
   */
  unescapedOutput?: boolean;
  /**
   * Whether it is the error `XTSE3430` if something is not streamable that the
   * stylesheet declares to be. Without it, documents are read into memory then.
   * With it, `system-property('xsl:supports-streaming')` is `yes`.
   */
  checkStreamability?: boolean;
  /** Whether `xsl:use-package` gets the lowest version it permits, not the highest. */
  lowestPackageVersions?: boolean;
  onWarning?: (warning: string) => void;
}

export class Stylesheet implements Held {
  private constructor();
  readonly warnings: string[];
  transform(source?: Source | null, options?: TransformOptions): TransformResult;
  /**
   * Transforms a document while it is read, and passes the results on while they are
   * made, so that both can be larger than the memory. For that, the initial mode must be declared
   * with `streamable="yes"`. Otherwise the document is read into memory, and
   * `streamedDocuments` of the result is 0.
   *
   * If the transformation fails, parts of the results may have been passed on.
   * Nothing else can be done with this instance in the meantime.
   */
  stream(source: StreamSource | null | undefined, options: StreamOptions): StreamResult;
  /**
   * The same with sources and places for results that take their time, such as
   * web streams. This needs an engine that can suspend WebAssembly, see
   * {@link canStreamAsync}; otherwise it is the error `NMLT0002`.
   */
  streamAsync(source: AsyncStreamSource | null | undefined, options: AsyncStreamOptions): Promise<StreamResult>;
  free(): void;
  [Symbol.dispose](): void;
}

/** Whether {@link Stylesheet.streamAsync} works in this engine (JavaScript Promise Integration). */
export const canStreamAsync: boolean;

/** A piece of a document. It can end anywhere, also within a character. */
export type Piece = ArrayBuffer | ArrayBufferView;

/**
 * A document in pieces: an array, another iterable, or a function that gives one. An array and
 * a function can be read several times, which saves memory if a stylesheet needs
 * that (some uses of `xsl:fork`). Others can be read once.
 */
export type StreamSource = Source | Iterable<Piece> | (() => Piece | Iterable<Piece>);

export type AsyncPieces = Piece | Iterable<Piece> | AsyncIterable<Piece> | ReadableStream<Piece>;
export type AsyncStreamSource = StreamSource | Blob | AsyncPieces | (() => AsyncPieces | Promise<AsyncPieces>);

/** Where the pieces of a result go: a function, or an object. */
export type Sink =
  | ((piece: Uint8Array) => void)
  | {
      write(piece: Uint8Array): void;
      /** The result is complete. */
      close?(): void;
      /** It will not be completed, as the transformation has failed. */
      abort?(error: unknown): void;
    };

export type AsyncSink =
  | ((piece: Uint8Array) => void | Promise<void>)
  | {
      write(piece: Uint8Array): void | Promise<void>;
      close?(): void | Promise<void>;
      abort?(error: unknown): void | Promise<void>;
    }
  | WritableStream<Uint8Array>;

export interface StreamSettings<S> extends TransformOptions {
  /** Documents by absolute URI, for `xsl:source-document`, `fn:doc` and the like. */
  streams?: { [uri: string]: Exclude<S, Node> } | Map<string, Exclude<S, Node>>;
  /** The absolute URI of the source; `urn:nimloth:source` by default. */
  sourceUri?: string;
}

export interface StreamOptions extends StreamSettings<StreamSource> {
  /**
   * Says where a result goes. `uri` is that of `xsl:result-document`, or for the
   * principal result `outputUri`, or `null`.
   */
  output: (uri: string | null) => Sink;
}

export interface AsyncStreamOptions extends StreamSettings<AsyncStreamSource> {
  /** See {@link StreamOptions.output}. The transformation waits for promises. */
  output: (uri: string | null) => AsyncSink | Promise<AsyncSink>;
}

export interface StreamResult {
  /** How many documents were processed without having all of them in memory. */
  readonly streamedDocuments: number;
  readonly messages: Message[];
  readonly warnings: string[];
  readonly steps: number;
  /** What took how long, if the option `profile` is set. */
  readonly profile: ProfileEntry[] | null;
}

export interface TransformOptions extends RunOptions {
  /** Stylesheet parameters. */
  parameters?: Values;
  /** Prefixes for the names in these options. */
  namespaces?: { [prefix: string]: string } | Map<string, string>;
  /** What the stylesheet begins with instead of the source. */
  selection?: Input;
  /** The context item of global variables instead of the source. */
  globalContext?: Input;
  initialMode?: string;
  initialTemplate?: string;
  templateParameters?: Values;
  tunnelParameters?: Values;
  initialFunction?: string;
  /** The arguments of the initial function. */
  arguments?: Input[];
  /** The URI of the principal result, for `xsl:result-document`. */
  outputUri?: string;
  /** The version of HTML if the stylesheet does not say it: "5" by default. */
  htmlVersion?: string;
  /** Whether results are documents. By default the stylesheet says it. */
  buildTree?: boolean;
  /** Whether `xsl:assert` counts; false by default. */
  assertions?: boolean;
  /** Whether the result says what took how long, which makes the transformation slower. */
  profile?: boolean;
  /** Whether `xsl:evaluate` is allowed; true by default. */
  allowEvaluate?: boolean;
  onMessage?: (message: Message) => void;
  onWarning?: (warning: string) => void;
}

/** A message of `xsl:message` or `xsl:assert`. */
export interface Message {
  content: Node;
  text: string;
  /** The code as an expanded name, such as `Q{http://www.w3.org/2005/xqt-errors}XTMM9000`. */
  code: string | null;
  terminate: boolean;
}

export class TransformResult implements Held {
  private constructor();
  /** `null` if there are only others. */
  readonly principal: Result | null;
  /** Those of `xsl:result-document`. */
  readonly secondary: Result[];
  readonly messages: Message[];
  readonly warnings: string[];
  readonly steps: number;
  /** What took how long, if the option `profile` is set. */
  readonly profile: ProfileEntry[] | null;
  /** The text of the principal result. */
  readonly text: string;
  toString(): string;
  free(): void;
  [Symbol.dispose](): void;
}

/** What one part of a stylesheet or a schema of Schematron took. What took most by itself is the first in a list. */
export interface ProfileEntry {
  /** Rules of Schematron are templates, and their tests expressions. */
  kind: "template" | "pattern" | "function" | "variable" | "expression";
  text: string;
  module: string | null;
  line: number | null;
  calls: number;
  /** With everything that it called. The steps are always the same for the same input. */
  steps: number;
  ownSteps: number;
  /** In milliseconds, with everything that it called. */
  time: number;
  ownTime: number;
}

export interface QueryOptions extends CompileOptions {
  baseUri?: string;
  collation?: string;
  /** Library modules for `import module`. */
  modules?: { namespace: string; uri?: string; text: string | Uint8Array }[];
  /** Schemas for `import schema`. */
  schemas?: Source | Source[];
  /** Its types and declarations are known without `import schema`. */
  schema?: Schema;
}

export class Query implements Held {
  private constructor();
  /** What is suspicious about the schemas that it imports. */
  readonly warnings: string[];
  execute(context?: Input, options?: EvaluateOptions): Result;
  free(): void;
  [Symbol.dispose](): void;
}

/** A result of a stylesheet or a query. */
export class Result implements Held {
  private constructor();
  readonly uri: string | null;
  /** The steps that a query took. */
  readonly steps: number | null;
  readonly value: Item[];
  /** The text, as the serialization parameters of the program say. */
  readonly text: string;
  /** The same in the encoding that the program wants. */
  readonly bytes: Uint8Array;
  toString(): string;
  free(): void;
  [Symbol.dispose](): void;
}

/** The parameters of XSLT and XQuery Serialization 3.1, for example `omitXmlDeclaration`. */
export interface SerializationParameters {
  method?: "xml" | "xhtml" | "html" | "text" | "json" | "adaptive" | Atomic;
  indent?: boolean;
  omitXmlDeclaration?: boolean;
  itemSeparator?: string;
  standalone?: boolean;
  [parameter: string]: Input;
}
