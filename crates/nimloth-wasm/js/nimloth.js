// Nimloth for JavaScript: XPath 3.1, XML Schema 1.1, Schematron, XSLT 3.0
// and XQuery 3.1 on a WebAssembly module. nimloth.d.ts describes the API.

import { Calls, Functions, Host } from "./host.js";
import { Streams } from "./streams.js";
import { Program, suspends } from "./wasi.js";
import { MAX_DEPTH, decode, encode } from "./wire.js";

const NIMLOTH_ERRORS = "urn:nimloth:errors";
/** The URI of a source that has no other. */
const SOURCE = "urn:nimloth:source";

/** Whether `Stylesheet.streamAsync` works in this engine. */
export const canStreamAsync = suspends;

/** An error of a specification, or one of Nimloth itself (`NMLT…`). */
export class NimlothError extends Error {
  constructor(message, details = {}) {
    super(message, details.cause === undefined ? undefined : { cause: details.cause });
    this.name = "NimlothError";
    this.code = details.code ?? null;
    this.namespace = details.namespace ?? null;
    this.category = details.category ?? "dynamic";
    this.reason = details.reason ?? message;
    this.line = details.line ?? null;
    this.column = details.column ?? null;
    this.module = details.module ?? null;
    this.value = details.value ?? [];
    this.messages = details.messages ?? [];
  }
}

function wrong(reason) {
  return new NimlothError(`[NMLT0005] ${reason}`, { code: "NMLT0005", namespace: NIMLOTH_ERRORS, reason });
}

/** An atomic value that has no counterpart in JavaScript, such as a date. */
export class Atomic {
  constructor(type, value, prefix = null) {
    this.type = String(type).replace(/^xs:/, "");
    this.value = String(value);
    this.prefix = prefix;
    Object.freeze(this);
  }

  toString() {
    return this.value;
  }
}

/** An array of the data model. Its members are sequences. */
export class XdmArray {
  constructor(members = []) {
    this.members = Array.from(members, (member) => (Array.isArray(member) ? member : [member]));
  }

  get length() {
    return this.members.length;
  }

  [Symbol.iterator]() {
    return this.members[Symbol.iterator]();
  }
}

const LOST = "the object is lost, as the instance had to start again after a crash";

/** Something that the module knows by a number, until it is freed. */
class Handle {
  constructor(instance, number) {
    this.instance = instance;
    this.epoch = instance.epoch;
    this.number = number;
    instance.watch(this);
  }

  check(instance) {
    if (this.instance !== instance) throw wrong("the object belongs to another instance of Nimloth");
    if (this.number === null) throw wrong("the object has been freed");
    if (this.epoch !== instance.epoch) {
      throw wrong(LOST);
    }
    return this.number;
  }

  free() {
    if (this.number === null) return;
    const number = this.number;
    this.number = null;
    this.instance.free(this, number);
  }
}

const SECRET = Symbol("nimloth");

/** `using` frees objects of this class, where the language has it. */
function disposable(type) {
  if (!Symbol.dispose) return;
  Object.defineProperty(type.prototype, Symbol.dispose, {
    value() {
      this.free();
    },
  });
}

/** The base of what the module holds for JavaScript. */
class Held {
  #handle;
  /** The functions that a program declares. */
  #functions = null;

  constructor(secret, handle) {
    if (secret !== SECRET) throw new TypeError("an instance of Nimloth creates these objects");
    this.#handle = handle;
  }

  /** @internal */
  static numberOf(object, instance) {
    return object.#handle.check(instance);
  }

  /** @internal */
  static instanceOf(object) {
    return object.#handle.instance;
  }

  /** @internal */
  static functionsOf(object) {
    return object.#functions;
  }

  /** @internal */
  static declare(object, functions) {
    object.#functions = functions;
    return object;
  }

  /** Gives the memory back. Without this, the garbage collector does. */
  free() {
    this.#handle.free();
  }
}
disposable(Held);

/** A node. All nodes of one result are freed together. */
export class Node extends Held {
  #place;
  #identity;

  constructor(secret, handle, wire) {
    super(secret, handle);
    this.#place = wire.n[1];
    this.#identity = wire.o;
    this.kind = wire.k;
    this.localName = wire.l;
    this.namespace = wire.u;
    this.prefix = wire.p;
  }

  /** @internal */
  static placeOf(node) {
    return node.#place;
  }

  get name() {
    return this.prefix ? `${this.prefix}:${this.localName}` : this.localName;
  }

  #ask(what) {
    const instance = Held.instanceOf(this);
    const node = { n: [Held.numberOf(this, instance), this.#place] };
    return instance.value(instance.call({ do: "node", node, what }));
  }

  get text() {
    return this.#ask("text");
  }

  get children() {
    return this.#ask("children");
  }

  get attributes() {
    return this.#ask("attributes");
  }

  get parent() {
    return this.#ask("parent");
  }

  get root() {
    return this.#ask("root");
  }

  get baseUri() {
    return this.#ask("baseUri");
  }

  get documentUri() {
    return this.#ask("documentUri");
  }

  get line() {
    return this.#ask("line");
  }

  get skippedEntities() {
    return this.#ask("skippedEntities");
  }

  get typedValue() {
    return this.#ask("value");
  }

  /** The value of an attribute in no namespace, or in the given one. */
  attribute(localName, namespace = null) {
    const found = this.attributes.find((a) => a.localName === localName && a.namespace === namespace);
    return found === undefined ? null : found.text;
  }

  isSameNode(other) {
    if (!(other instanceof Node)) return false;
    return Held.instanceOf(this) === Held.instanceOf(other) && this.#identity === other.#identity;
  }

  /** Evaluates an XPath expression with this node as context. */
  xpath(expression, options = {}) {
    return Held.instanceOf(this).api.xpath(expression, { ...options, context: this });
  }

  serialize(parameters = {}) {
    return Held.instanceOf(this).api.serialize(this, parameters);
  }

  /** As XML, also where `serialize` has an error because there is none. */
  toString() {
    return this.#ask("xml");
  }
}

/** A function of XPath. It can only be passed on. */
export class XdmFunction extends Held {
  #place;

  constructor(secret, handle, wire) {
    super(secret, handle);
    this.#place = wire.f[1];
    this.name = wire.l;
    this.arity = wire.c;
  }

  /** @internal */
  static placeOf(object) {
    return object.#place;
  }
}

/** Files, collections and environment variables for any number of calls. */
export class Resources extends Held {}

/** An XPath expression. */
export class Expression extends Held {
  /** The result as an array of items. */
  evaluate(context, options = {}) {
    const instance = Held.instanceOf(this);
    const { request, report, host } = instance.run(this, options);
    request.context = instance.context(context);
    request.variables = instance.named(options.variables, "variables");
    return instance.value(instance.call({ do: "evaluate", ...request }, report, host));
  }
}

/** A schema. */
export class Schema extends Held {
  constructor(secret, handle, warnings) {
    super(secret, handle);
    /** What `allowUndeclared` permitted, and types that are left out. */
    this.warnings = warnings;
  }

  /** Whether a document is valid, and what is wrong with it. */
  validate(document, options = {}) {
    const instance = Held.instanceOf(this);
    const request = { ...options, schema: Held.numberOf(this, instance), document: instance.source(document) };
    return instance.validation(instance.call({ do: "validate", ...request }));
  }

  /** The same for a document that comes in pieces and does not stay in memory. */
  validateStream(source, options = {}) {
    const instance = Held.instanceOf(this);
    if (source instanceof Node) return this.#inMemory(source, options);
    const { request, streams } = this.#streamed(instance, source, options, false);
    return streamValidation(instance.call(request, undefined, streams));
  }

  /** The same, where the source may take its time. */
  async validateStreamAsync(source, options = {}) {
    const instance = Held.instanceOf(this);
    needSuspension("validateStream");
    if (source instanceof Node) return this.#inMemory(source, options);
    const { request, streams } = this.#streamed(instance, source, options, true);
    return streamValidation(await instance.callLater(streams, request));
  }

  #streamed(instance, source, options, wait) {
    const streams = new Streams(() => null, wait, wrong);
    const pieces = source instanceof ArrayBuffer ? new Uint8Array(source) : source;
    const given = typeof pieces === "string" || pieces instanceof Uint8Array;
    const request = { ...options, schema: Held.numberOf(this, instance), wait };
    request.pieces = given ? pieces : streams.add(pieces)[0];
    return { request: { do: "validate", ...request }, streams };
  }

  #inMemory(node, options) {
    const { valid, violations, document } = this.validate(node, options);
    document?.free();
    return { valid, violations };
  }
}

/** A schema of ISO Schematron. */
export class Schematron extends Held {
  constructor(secret, handle, details, warnings) {
    super(secret, handle);
    this.title = details.title;
    this.phase = details.phase;
    this.phases = details.phases;
    this.warnings = warnings;
  }

  /** What the rules find in a document, or in an element with its content. */
  validate(document, options = {}) {
    const instance = Held.instanceOf(this);
    const { request, report, host } = instance.run(this, options);
    request.document = instance.source(document);
    const { ok, scope, warnings, profile = null } = instance.call({ do: "check", ...request }, report, host);
    const findings = ok.findings.map((finding) => ({ ...finding, node: instance.item(finding.node, scope) }));
    return { ...ok, findings, warnings, svrl: instance.item(ok.svrl, scope), profile: entriesOf(profile) };
  }
}

/** A result of a stylesheet or a query. */
export class Result extends Held {
  #value;

  constructor(secret, handle, details) {
    super(secret, handle);
    this.uri = details.uri ?? null;
    this.steps = details.steps ?? null;
  }

  #ask(what) {
    const instance = Held.instanceOf(this);
    return instance.call({ do: "result", number: Held.numberOf(this, instance), what });
  }

  /** The items. */
  get value() {
    this.#value ??= Held.instanceOf(this).value(this.#ask("value"));
    return this.#value;
  }

  /** The text, as the serialization parameters of the program say. */
  get text() {
    return this.#ask("text").ok;
  }

  /** The same in the encoding that the program wants. */
  get bytes() {
    return this.#ask("bytes").ok;
  }

  toString() {
    return this.text;
  }
}

/** The results of a transformation. */
export class TransformResult {
  constructor(secret, details) {
    if (secret !== SECRET) throw new TypeError("an instance of Nimloth creates these objects");
    Object.assign(this, details);
  }

  /** The text of the principal result. */
  get text() {
    return this.principal === null ? "" : this.principal.text;
  }

  toString() {
    return this.text;
  }

  free() {
    for (const result of [this.principal, ...this.secondary]) result?.free();
    for (const { content } of this.messages) freeAll(content);
  }
}
disposable(TransformResult);

/** A stylesheet. */
export class Stylesheet extends Held {
  constructor(secret, handle, warnings) {
    super(secret, handle);
    this.warnings = warnings;
  }

  transform(source, options = {}) {
    const instance = Held.instanceOf(this);
    const { request, report, host } = this.#request(instance, options);
    request.source = source === undefined || source === null ? null : instance.source(source);
    const response = instance.call({ do: "transform", ...request }, report, host);
    const { principal, secondary } = response.ok;
    const result = (tree) => tree && new Result(SECRET, new Handle(instance, tree.number), tree);
    return new TransformResult(SECRET, {
      principal: result(principal),
      secondary: secondary.map(result),
      messages: response.messages,
      warnings: response.warnings,
      steps: response.steps,
      profile: entriesOf(response.profile),
    });
  }

  /** Transforms a document while it is read, and passes the results on while they are made. */
  stream(source, options = {}) {
    const instance = Held.instanceOf(this);
    const { request, report, streams } = this.#streamed(instance, source, options, false);
    return streamResult(instance.call({ do: "transform", ...request }, report, streams));
  }

  /** The same, where sources and places for results may take their time. */
  async streamAsync(source, options = {}) {
    needSuspension("stream");
    const instance = Held.instanceOf(this);
    const { request, report, streams } = this.#streamed(instance, source, options, true);
    return streamResult(await instance.callLater(streams, { do: "transform", ...request }, report));
  }

  #streamed(instance, source, options, wait) {
    const { output, streams: others, sourceUri = SOURCE, ...rest } = options;
    const { request, report, calls } = this.#request(instance, rest);
    const streams = new Streams(output, wait, wrong, calls);
    const given = (source) => {
      if (typeof source === "string" || source instanceof Uint8Array) return source;
      return source instanceof ArrayBuffer ? new Uint8Array(source) : streams.add(source);
    };
    request.streams = object(others ?? {}, "streams", given);
    if (source instanceof Node) {
      request.source = instance.source(source);
    } else if (source !== undefined && source !== null) {
      if (Object.hasOwn(request.streams, sourceUri)) throw wrong(`there are two sources with the URI ${sourceUri}`);
      request.streams[sourceUri] = given(source);
      request.sourceUri = sourceUri;
    }
    return { request: { ...request, write: true, wait }, report, streams };
  }

  #request(instance, options) {
    const { request, ...others } = instance.run(this, options);
    for (const key of ["parameters", "templateParameters", "tunnelParameters"]) {
      request[key] = instance.named(options[key], key);
    }
    if (options.selection !== undefined) request.selection = instance.sequence(options.selection);
    if (options.globalContext !== undefined) request.globalContext = instance.context(options.globalContext);
    if (options.arguments !== undefined) {
      if (!Array.isArray(options.arguments)) throw wrong("the option 'arguments' must be an array");
      request.arguments = options.arguments.map((argument) => instance.sequence(argument));
    }
    return { request, ...others };
  }
}

function streamValidation({ ok }) {
  return { valid: ok.valid, violations: ok.violations.map((violation) => ({ ...violation })) };
}

/** Whether the module can wait for promises in the middle of a request. */
function needSuspension(other) {
  if (suspends) return;
  const reason = `this JavaScript engine cannot suspend WebAssembly, use '${other}' instead`;
  const details = { code: "NMLT0002", namespace: NIMLOTH_ERRORS, category: "unsupported", reason };
  throw new NimlothError(`[NMLT0002] ${reason}`, details);
}

function streamResult({ ok, messages, warnings, steps, profile }) {
  return { streamedDocuments: ok, messages, warnings, steps, profile: entriesOf(profile) };
}

/** What took how long, if the option `profile` asked for it. */
function entriesOf(profile) {
  return profile?.map((entry) => ({ ...entry })) ?? null;
}

/** A query. */
export class Query extends Held {
  constructor(secret, handle, warnings) {
    super(secret, handle);
    this.warnings = warnings;
  }

  execute(context, options = {}) {
    const instance = Held.instanceOf(this);
    const { request, report, host } = instance.run(this, options);
    request.context = instance.context(context);
    request.variables = instance.named(options.variables, "variables");
    const response = instance.call({ do: "execute", ...request }, report, host);
    return new Result(SECRET, new Handle(instance, response.ok), { steps: response.steps });
  }
}

/** The connection to the module, which is not part of the API. */
class Instance {
  epoch = 0;
  #module;
  #program;
  #options;
  #garbage = [];
  /** Whether the program is answering a request. */
  #busy = false;
  #registry = new FinalizationRegistry((held) => this.#garbage.push(held));
  #handlers = { onTrace: null, onMessage: null, onWarning: null };

  constructor(api, module, program, options) {
    this.api = api;
    this.#module = module;
    this.#program = program;
    this.#options = options;
  }

  start() {
    return this.call({ do: "start", ...this.#options }).ok;
  }

  close() {
    this.epoch += 1;
    this.#garbage = [];
    this.#program = null;
    this.#module = null;
  }

  /** Lets go of what belongs to a handle once nobody has it any more. */
  watch(handle) {
    this.#registry.register(handle, { number: handle.number, epoch: handle.epoch }, handle);
  }

  free(handle, number) {
    this.#registry.unregister(handle);
    if (handle.epoch !== this.epoch) return;
    if (this.#busy) this.#garbage.push({ number, epoch: handle.epoch });
    else this.call({ do: "free", numbers: [number] });
  }

  /**
   * A request and its response, with handlers for what comes with it, and what
   * answers the questions in the meantime.
   */
  call(request, report = this.#handlers, host = null) {
    try {
      this.#begin();
      const response = this.#send(request, host && ((message) => host.answer(message)));
      return this.#finish(response, report, host, request.do);
    } catch (error) {
      if (host === null) throw error;
      const cause = explained(error, host);
      host.abandon(cause);
      throw cause;
    }
  }

  async callLater(host, request, report = this.#handlers) {
    try {
      this.#begin();
      const response = await this.#sendLater(request, (message) => host.answerLater(message));
      return this.#finish(response, report, host, request.do);
    } catch (error) {
      const cause = explained(error, host);
      await Promise.all(host.abandon(cause));
      throw cause;
    }
  }

  #begin() {
    if (this.#busy) throw wrong("this instance of Nimloth is busy with a transformation; use another one");
    if (this.#module === null) throw wrong("this instance of Nimloth has been closed");
    if (this.#garbage.length > 0) {
      const numbers = this.#garbage.filter(({ epoch }) => epoch === this.epoch).map(({ number }) => number);
      this.#garbage = [];
      if (numbers.length > 0) this.#send({ do: "free", numbers });
    }
  }

  #finish(response, report, host, what) {
    const scope = response.scope === undefined ? null : new Handle(this, response.scope);
    response.scope = scope;
    response.messages = (response.messages ?? []).map((message) => ({
      content: this.item(message.content, scope),
      text: message.text,
      code: message.code,
      terminate: message.terminate,
    }));
    response.warnings ??= [];
    // Handlers can use the instance, also so that it has to start again.
    const { epoch } = this;
    try {
      for (const { value, label } of response.trace ?? []) report.onTrace?.(this.items(value, scope), label);
      for (const message of response.messages) report.onMessage?.(message);
      for (const warning of response.warnings) report.onWarning?.(warning);
    } catch (error) {
      // Nobody gets the results.
      this.#garbage.push(...numbersOf(what, response.ok).map((number) => ({ number, epoch })));
      throw error;
    }
    if (response.error !== undefined) throw this.#error(response.error, response, host?.failures);
    if (epoch !== this.epoch) throw wrong(LOST);
    return response;
  }

  #error(wire, { scope, messages }, failures) {
    const thrown = wire.failure === null ? undefined : failures?.[wire.failure];
    return new NimlothError(wire.text, {
      ...wire,
      value: wire.value === null ? [] : this.items(wire.value, scope),
      cause: wire.cause === null ? thrown : this.#error(wire.cause, { scope, messages: [] }, failures),
      messages,
    });
  }

  #send(request, host = null) {
    const bytes = this.#ready(request);
    this.#busy = true;
    try {
      return this.#read(this.#program.run(bytes, host));
    } catch (error) {
      throw this.#crash(error);
    } finally {
      this.#busy = false;
    }
  }

  async #sendLater(request, host) {
    const bytes = this.#ready(request);
    this.#busy = true;
    try {
      return this.#read(await this.#program.runLater(bytes, host));
    } catch (error) {
      throw this.#crash(error);
    } finally {
      this.#busy = false;
    }
  }

  #read({ status, output }) {
    if (status !== 0) throw new Error("the module could not read the request or write the response");
    return decode(output);
  }

  #ready(request) {
    let bytes;
    try {
      bytes = encode(request);
    } catch (error) {
      if (!(error instanceof RangeError) && !(error instanceof TypeError)) throw error;
      throw wrong(error.message);
    }
    if (this.#program === null) {
      this.#program = new Program(this.#module);
      this.start();
    }
    return bytes;
  }

  /**
   * The program was interrupted somewhere, so its memory cannot be trusted any
   * more: the next call starts another one.
   */
  #crash(error) {
    this.#program = null;
    this.epoch += 1;
    const said = (error.messages ?? "").trim();
    const stack = error instanceof RangeError || error.name === "InternalError";
    const memory = /memory allocation of|capacity overflow/.test(said);
    if (stack || memory) {
      const reason = stack ? "the stack of the JavaScript engine is full" : "there is not enough memory";
      return new NimlothError(`[NMLT0001] ${reason}`, {
        code: "NMLT0001",
        namespace: NIMLOTH_ERRORS,
        category: "limit",
        reason,
        cause: error,
      });
    }
    const reason = `Nimloth has crashed: ${said || error.message}`;
    return new NimlothError(reason, { category: "internal", cause: error });
  }

  /** The value of a response. */
  value({ ok, scope }) {
    return Array.isArray(ok) ? this.items(ok, scope) : this.item(ok, scope);
  }

  items(wire, scope) {
    return wire.map((item) => this.item(item, scope));
  }

  item(wire, scope) {
    if (wire === null || typeof wire !== "object") return wire;
    if (wire.i !== undefined) return BigInt(wire.i);
    if (wire.t !== undefined) return new Atomic(wire.t, wire.v, wire.p);
    if (wire.n !== undefined) return new Node(SECRET, scope, wire);
    if (wire.f !== undefined) return new XdmFunction(SECRET, scope, wire);
    if (wire.a !== undefined) return new XdmArray(wire.a.map((member) => this.items(member, scope)));
    const map = new Map();
    for (let i = 0; i < wire.m.length; i += 2) {
      map.set(this.item(wire.m[i], scope), this.items(wire.m[i + 1], scope));
    }
    return map;
  }

  /** A sequence for a request. */
  sequence(value) {
    const items = [];
    const add = (value, depth) => {
      if (Array.isArray(value)) {
        tooDeep(depth);
        for (const member of value) add(member, depth + 1);
      } else if (value !== undefined && value !== null) {
        items.push(this.#single(value, depth));
      }
    };
    add(value, 0);
    return items;
  }

  /** The context item. */
  context(value) {
    if (value === undefined || value === null) return null;
    const items = this.sequence(value);
    if (items.length > 1) throw wrong("the context must be one item");
    return items[0] ?? null;
  }

  #single(value, depth) {
    tooDeep(depth);
    const nested = (value) => {
      const items = [];
      for (const member of Array.isArray(value) ? value.flat(MAX_DEPTH) : [value]) {
        if (member !== undefined && member !== null) items.push(this.#single(member, depth + 1));
      }
      return items;
    };
    switch (typeof value) {
      case "string":
      case "boolean":
      case "number":
        return value;
      case "bigint":
        return { i: String(value) };
      case "object":
        break;
      default:
        throw wrong(`a ${typeof value} is no value of the data model`);
    }
    if (value instanceof Node) return { n: [Held.numberOf(value, this), Node.placeOf(value)] };
    if (value instanceof XdmFunction) return { f: [Held.numberOf(value, this), XdmFunction.placeOf(value)] };
    if (value instanceof Atomic) return { t: value.type, v: value.value, p: value.prefix };
    if (value instanceof XdmArray) return { a: value.members.map(nested) };
    if (value instanceof Uint8Array) return { t: "base64Binary", v: base64(value) };
    if (value instanceof Date) return { t: "dateTime", v: dateTime(value) };
    if (value instanceof Map || isPlain(value)) {
      const entries = value instanceof Map ? value : Object.entries(value);
      const list = [];
      for (const [key, member] of entries) list.push(this.#single(key, depth + 1), nested(member));
      return { m: list };
    }
    const kind = value === null ? "null" : `an object of the class ${value.constructor?.name}`;
    throw wrong(`${kind} is no value of the data model`);
  }

  /** A document for a request: text, bytes or a node. */
  source(value) {
    if (typeof value === "string" || value instanceof Uint8Array) return value;
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    if (value instanceof Node) return this.#single(value, 0);
    throw wrong("a document must be a string, a Uint8Array or a Node");
  }

  sources(value) {
    if (value === undefined || value === null) return null;
    return (Array.isArray(value) ? value : [value]).map((source) => this.source(source));
  }

  /** Values by name. */
  named(values, key) {
    if (values === undefined || values === null) return null;
    return object(values, key, (value) => this.sequence(value));
  }

  resources(value) {
    if (value === undefined || value === null) return null;
    if (value instanceof Resources) return Held.numberOf(value, this);
    if (!isPlain(value)) throw wrong("the option 'resources' must be an object");
    const request = { ...value };
    if (isGiven(value.files)) request.files = object(value.files, "files", (file) => this.source(file));
    if (isGiven(value.collections)) {
      request.collections = object(value.collections, "collections", (items) => this.sequence(items));
    }
    if (isGiven(value.environment)) request.environment = object(value.environment, "environment", String);
    return request;
  }

  /** What programs can call: the names have the prefixes of the option `namespaces`. */
  functions({ functions, namespaces }) {
    if (functions === undefined || functions === null) return null;
    const prefixes = new Map(entries(namespaces ?? {}, "namespaces"));
    const expanded = (name) => {
      const [, prefix, local] = /^([^{:]+):([^:]+)$/.exec(name) ?? [];
      return prefixes.has(prefix) ? `Q{${prefixes.get(prefix)}}${local}` : name;
    };
    return new Functions(entries(functions, "functions"), expanded, wrong);
  }

  /** What all compilers have in common. */
  compilation(options, functions) {
    const request = { ...options, resources: this.resources(options.resources) };
    request.functions = functions?.declarations;
    if (isGiven(options.namespaces)) request.namespaces = object(options.namespaces, "namespaces", String);
    if (options.schemas) request.schemas = this.sources(options.schemas);
    if (options.schema) request.schema = held(options.schema, Schema, "schema", this);
    return request;
  }

  /** What all programs have in common. */
  run(program, options) {
    const { onTrace, onMessage, onWarning, functions, ...request } = options;
    handlers({ onTrace, onMessage, onWarning });
    request.program = Held.numberOf(program, this);
    request.resources = this.resources(options.resources);
    if (isGiven(options.namespaces)) request.namespaces = object(options.namespaces, "namespaces", String);
    if (options.now instanceof Date) request.now = dateTime(options.now, options.timezone);
    if (onTrace) request.trace = true;
    const calls = this.#calls(Held.functionsOf(program), functions);
    if (calls !== null) request.functions = true;
    const host = calls && new Host(calls, false, wrong);
    return { request, report: { onTrace, onMessage, onWarning }, calls, host };
  }

  #calls(declared, functions) {
    const given = entries(functions ?? {}, "functions");
    if (declared === null) {
      if (given.length > 0) throw wrong("the program was compiled without the option 'functions'");
      return null;
    }
    const absent = (name) => {
      const reason = `nothing answers the calls of the function ${name}`;
      const details = { code: "XPDY0002", namespace: "http://www.w3.org/2005/xqt-errors", reason };
      return new NimlothError(`[XPDY0002] ${reason}`, details);
    };
    const items = (wire) => this.items(wire, null);
    return new Calls(declared.answers(given), items, (value) => this.sequence(value), absent);
  }

  validation({ ok, scope }) {
    return {
      valid: ok.valid,
      violations: ok.violations.map((violation) => ({ ...violation })),
      document: this.item(ok.document, scope),
    };
  }
}

/** The error of a transformation, with what a source or a place for results has thrown. */
function explained(error, { broken }) {
  if (!(error instanceof NimlothError)) return error;
  // The program can have caught an earlier one.
  const found = broken.find(({ text }) => error.reason?.endsWith(`: ${text}`));
  if (found === undefined) return error;
  if (found.error instanceof NimlothError) return found.error;
  if (error.cause === undefined) {
    Object.defineProperty(error, "cause", { value: found.error, configurable: true, writable: true });
  }
  return error;
}

/** Checks that what is to be called later can be called. */
function handlers(given) {
  for (const [key, handler] of Object.entries(given)) {
    if (handler !== undefined && handler !== null && typeof handler !== "function") {
      throw wrong(`the option '${key}' must be a function`);
    }
  }
}

function tooDeep(depth) {
  if (depth > MAX_DEPTH) throw wrong(`values are nested deeper than ${MAX_DEPTH} levels`);
}

function held(value, type, key, instance) {
  if (!(value instanceof type)) throw wrong(`the option '${key}' must be a ${type.name}`);
  return Held.numberOf(value, instance);
}

/** What a response to a request with handlers says the module has to keep. */
function numbersOf(what, ok) {
  if (ok === undefined || ok === null) return [];
  if (what === "execute" || what === "stylesheet") return [ok];
  if (what !== "transform") return [];
  return [ok.principal, ...(ok.secondary ?? [])].map((tree) => tree?.number).filter(Number.isInteger);
}

function isPlain(value) {
  if (value === null || typeof value !== "object") return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === null || Object.getPrototypeOf(prototype) === null;
}

function entries(values, key) {
  if (values instanceof Map) return [...values];
  if (!isPlain(values)) throw wrong(`the option '${key}' must be an object or a Map`);
  return Object.entries(values);
}

const isGiven = (value) => value !== undefined && value !== null;

/** The entries of an object or a Map, with other values. */
function object(values, option, change) {
  const result = Object.create(null);
  for (const [key, value] of entries(values, option)) result[key] = change(value);
  return result;
}

/** Frees the nodes and functions among items. */
function freeAll(items) {
  for (const item of Array.isArray(items) ? items : [items]) if (item instanceof Held) item.free();
}

/** A Date as `xs:dateTime` in a timezone, which is UTC by default. */
function dateTime(date, timezone = 0) {
  let minutes = Number.isInteger(timezone) ? timezone : 0;
  let local = new Date(date.getTime() + minutes * 60000);
  if (Number.isNaN(local.getTime())) {
    // At the ends of what a Date can be, the local time can be out of range.
    [local, minutes] = [date, 0];
  }
  if (Number.isNaN(local.getTime())) throw wrong("a date is not valid");
  // Other years than those of four digits have a sign and six.
  const text = local.toISOString().replace(/^([+-])0{0,2}(?=\d{4,6}-)/, (_, sign) => (sign === "-" ? "-" : ""));
  if (minutes === 0) return text;
  const two = (number) => String(Math.floor(number)).padStart(2, "0");
  return text.replace("Z", `${minutes < 0 ? "-" : "+"}${two(Math.abs(minutes) / 60)}:${two(Math.abs(minutes) % 60)}`);
}

function base64(bytes) {
  let text = "";
  for (let at = 0; at < bytes.length; at += 8192) {
    text += String.fromCharCode(...bytes.subarray(at, at + 8192));
  }
  return btoa(text);
}

/** Splits options into those for compiling and those for running a program. */
function split(options, keys) {
  const compile = {};
  const run = {};
  for (const [key, value] of Object.entries(options)) {
    if (keys.both.includes(key) || !keys.run.includes(key)) compile[key] = value;
    if (keys.both.includes(key) || keys.run.includes(key)) run[key] = value;
  }
  return { compile, run };
}

const RUN = ["variables", "now", "timezone", "onTrace", "onMessage", "onWarning"];
const XPATH = { both: ["maxSteps"], run: [...RUN, "resources"] };
const XQUERY = { both: ["maxSteps", "resources", "namespaces"], run: RUN };
const XSLT = {
  both: ["maxSteps", "resources", "namespaces", "onWarning"],
  run: [
    ...RUN,
    "parameters",
    "templateParameters",
    "tunnelParameters",
    "selection",
    "globalContext",
    "initialMode",
    "initialTemplate",
    "initialFunction",
    "arguments",
    "outputUri",
    "htmlVersion",
    "buildTree",
    "assertions",
    "profile",
    "allowEvaluate",
  ],
};

/** An instance of the module, with the documents and programs it holds. */
export class Nimloth {
  #instance;

  /** Use `load`, or this with a module that is already compiled. */
  constructor(module, options = {}, program = new Program(module)) {
    for (const key of Object.keys(options)) {
      if (key !== "stack") throw wrong(`there is no option '${key}'`);
    }
    this.#instance = new Instance(this, module, program, { stack: options.stack });
    const { version, unicode } = this.#instance.start();
    this.version = version;
    this.unicodeVersion = unicode;
  }

  /** Parses a document, which can be text or bytes. */
  parse(source, options = {}) {
    const instance = this.#instance;
    const request = { ...options, source: instance.source(source), resources: instance.resources(options.resources) };
    return instance.value(instance.call({ do: "parse", ...request }));
  }

  /** Parses a document and checks it against its document type definition. */
  validateDtd(source, options = {}) {
    const instance = this.#instance;
    const request = { ...options, source: instance.source(source), resources: instance.resources(options.resources) };
    return instance.validation(instance.call({ do: "validate-dtd", ...request }));
  }

  /** `fn:serialize`: text in XML, HTML, JSON and so on. */
  serialize(value, parameters = {}) {
    const instance = this.#instance;
    const map = new Map();
    for (const [key, parameter] of Object.entries(parameters)) {
      map.set(key.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`), parameter);
    }
    const request = { value: instance.sequence(value), parameters: instance.sequence(map) };
    return instance.call({ do: "serialize", ...request }).ok;
  }

  /** Files, collections and environment variables for any number of calls. */
  resources(resources) {
    const instance = this.#instance;
    const { ok } = instance.call({ do: "resources", ...instance.resources(resources) });
    return new Resources(SECRET, new Handle(instance, ok));
  }

  compileXPath(text, options = {}) {
    const instance = this.#instance;
    const functions = instance.functions(options);
    const { ok } = instance.call({ do: "expression", ...instance.compilation(options, functions), text });
    return Held.declare(new Expression(SECRET, new Handle(instance, ok)), functions);
  }

  /** Evaluates an XPath expression. The result is an array of items. */
  xpath(text, options = {}) {
    const { context, ...others } = options;
    const { compile, run } = split(others, XPATH);
    compile.variables = names(options.variables);
    const expression = this.compileXPath(text, compile);
    try {
      return expression.evaluate(context, run);
    } finally {
      expression.free();
    }
  }

  compileSchema(documents, options = {}) {
    const instance = this.#instance;
    if (documents === undefined || documents === null) throw wrong("there is no schema document");
    const request = { ...options, resources: instance.resources(options.resources) };
    const { ok, warnings } = instance.call({ do: "schema", ...request, documents: instance.sources(documents) });
    return new Schema(SECRET, new Handle(instance, ok), warnings);
  }

  /** Validates a document with a schema, with rules of Schematron, or with both, in one report. */
  validate(document, options = {}) {
    const instance = this.#instance;
    // As elsewhere, `null` is an option that is not given.
    const given = Object.fromEntries(Object.entries(options).filter(([, value]) => value !== null));
    const { schema = null, rules = [], hints = [], rulesAlways = false, ...others } = given;
    for (const [key, value] of Object.entries(others)) {
      if (!["schemaOptions", "rulesOptions"].includes(key)) throw wrong(`there is no option '${key}'`);
      if (value !== undefined && !isPlain(value)) throw wrong(`the option '${key}' must be an object`);
    }
    if (schema !== null) held(schema, Schema, "schema", instance);
    if (typeof rulesAlways !== "boolean") throw wrong("the option 'rulesAlways' must be true or false");
    const programs = Array.isArray(rules) ? rules : [rules];
    for (const program of programs) held(program, Schematron, "rules", instance);
    if (![hints].flat().every((hint) => typeof hint === "string")) throw wrong("the option 'hints' must have strings");
    // As in Rust, the case of letters does not matter.
    const word = (text) => text?.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase());
    const marks = new Set((Array.isArray(hints) ? hints : [hints]).map(word));
    const marked = ({ role, severity, flags }) => [role, severity, ...flags].some((text) => text && marks.has(word(text)));
    // All of them look at the same document. What nobody else can reach must not wait for the garbage collector.
    const node = document instanceof Node ? document : this.parse(document);
    try {
      const problems = [];
      if (schema !== null) {
        const { violations, document: typed } = schema.validate(node, others.schemaOptions);
        typed?.free();
        for (const violation of violations) {
          const { rule: code, message, path: location, line } = violation;
          problems.push({ source: "schema", code, message, location, line, isHint: false, rules: null, finding: null });
        }
      }
      const conforms = problems.length === 0;
      let reports = [];
      if (conforms || rulesAlways) {
        reports = programs.map((program) => program.validate(node, others.rulesOptions));
        for (const [number, { findings }] of reports.entries()) {
          for (const finding of findings) {
            const { id: code, message, location, line } = finding;
            const place = { message, location, line };
            problems.push({ source: "rules", code, ...place, isHint: marked(finding), rules: number, finding });
          }
        }
      }
      return { valid: problems.every(({ isHint }) => isHint), conforms, problems, reports };
    } finally {
      if (node !== document) node.free();
    }
  }

  /** Compiles a schema of ISO Schematron. */
  compileSchematron(source, options = {}) {
    const instance = this.#instance;
    const functions = instance.functions(options);
    const request = instance.compilation(options, functions);
    const { ok, warnings } = instance.call({ do: "schematron", ...request, source: instance.source(source) });
    return Held.declare(new Schematron(SECRET, new Handle(instance, ok.number), ok, warnings), functions);
  }

  compileStylesheet(source, options = {}) {
    const instance = this.#instance;
    const { onWarning, ...others } = options;
    handlers({ onWarning });
    const functions = instance.functions(options);
    const request = instance.compilation(others, functions);
    if (options.packages) request.packages = instance.sources(options.packages);
    request.staticParameters = instance.named(options.staticParameters, "staticParameters");
    const { ok, warnings } = instance.call(
      { do: "stylesheet", ...request, source: instance.source(source) },
      { onWarning },
    );
    return Held.declare(new Stylesheet(SECRET, new Handle(instance, ok), warnings), functions);
  }

  /** Transforms a document. */
  transform(stylesheet, source, options = {}) {
    const { compile, run } = split(options, XSLT);
    const compiled = this.compileStylesheet(stylesheet, compile);
    try {
      return compiled.transform(source, run);
    } finally {
      compiled.free();
    }
  }

  compileQuery(text, options = {}) {
    const instance = this.#instance;
    const functions = instance.functions(options);
    const { ok, warnings } = instance.call({ do: "query", ...instance.compilation(options, functions), text });
    return Held.declare(new Query(SECRET, new Handle(instance, ok), warnings), functions);
  }

  /** Runs a query. */
  query(text, options = {}) {
    const { context, ...others } = options;
    const { compile, run } = split(others, XQUERY);
    const query = this.compileQuery(text, compile);
    try {
      return query.execute(context, run);
    } finally {
      query.free();
    }
  }

  /** Gives all memory back. Nothing of this instance can be used any more. */
  close() {
    this.#instance.close();
  }
}

function names(values) {
  if (values === undefined || values === null) return [];
  return [...(values instanceof Map ? values.keys() : Object.keys(values))];
}

/**
 * Loads the module.
 * @param {WebAssembly.Module | BufferSource | Response | URL | string | Promise} [source]
 *   the module or where it is; by default `nimloth.wasm` next to this file
 */
export async function load(source = new URL("./nimloth.wasm", import.meta.url), options = {}) {
  const module = await compile(await source);
  return new Nimloth(module, options, await Program.start(module));
}

async function compile(source) {
  if (source instanceof WebAssembly.Module) return source;
  if (source instanceof ArrayBuffer || ArrayBuffer.isView(source)) return WebAssembly.compile(source);
  if (typeof Response === "function" && source instanceof Response) {
    if (!source.ok) throw new Error(`cannot load the WebAssembly module: HTTP status ${source.status}`);
    // Other media types are refused there.
    if (source.headers.get("content-type") === "application/wasm" && WebAssembly.compileStreaming) {
      return WebAssembly.compileStreaming(source);
    }
    return WebAssembly.compile(await source.arrayBuffer());
  }
  const url = source instanceof URL ? source : new URL(source, globalThis.document?.baseURI ?? globalThis.location?.href);
  if (url.protocol === "file:" && globalThis.process?.versions?.node) {
    const { readFile } = await import("node:fs/promises");
    return WebAssembly.compile(await readFile(url));
  }
  return compile(await fetch(url));
}
