// The part of WASI 0.2 that a program written with Rust's standard library
// imports, as functions of the canonical ABI. It has no files, no network and
// no environment; standard input and output are byte arrays. A program can also
// ask its host for something: after the end of its input it writes a message, and reads
// the answer as if it were a new input.
//
// https://github.com/WebAssembly/component-model/blob/main/design/mvp/CanonicalABI.md

const STDIN = 1;
const STDOUT = 2;
const STDERR = 3;
const READY = 4;

/** Whether the engine can suspend a program (JavaScript Promise Integration). */
export const suspends = typeof WebAssembly.Suspending === "function" && typeof WebAssembly.promising === "function";

/** Thrown when the program ends itself with `std::process::exit`. */
export class Exit extends Error {
  constructor(status) {
    super(`the program ended with the status ${status}`);
    this.status = status;
  }
}

/** A core module that exports `wasi:cli/run`, with its memory. */
export class Program {
  #input = new Uint8Array(0);
  #at = 0;
  /** Whether the program knows that there is no more input. */
  #ended = false;
  #host = null;
  #hostLater = null;
  #output = [];
  #messages = [];
  #memory;
  #allocate;
  #run;
  #main;

  /**
   * @param {WebAssembly.Module} module
   * @param {(program: Program, known: object) => object} [more] gives further
   *   functions by interface (without version) and name, which take precedence
   *   over the known ones
   */
  constructor(module, more = () => ({})) {
    // Only the static method has an instance of its own.
    if (module instanceof WebAssembly.Module) {
      this.#begin(new WebAssembly.Instance(module, this.#imports(module, more)));
    }
  }

  /** Like the constructor, but also where that is not allowed to take long. */
  static async start(module, more = () => ({})) {
    const program = new Program(null);
    program.#begin(await WebAssembly.instantiate(module, program.#imports(module, more)));
    return program;
  }

  #begin(instance) {
    const run = Object.keys(instance.exports).find((name) => /^wasi:cli\/run@0\.2\.\d+#run$/.test(name));
    if (run === undefined) throw new TypeError("the module does not export wasi:cli/run");
    this.#run = instance.exports[run];
    // `run` sets up the program, which can happen only once. After that, its
    // `main` can be called any number of times.
    this.#main = instance.exports.__main_void;
    this.#memory = instance.exports.memory;
    this.#allocate = instance.exports.cabi_realloc;
  }

  /**
   * Runs the program. It can be run again and then has its memory as it was.
   * @param {Uint8Array} input what it can read from standard input
   * @param {(message: Uint8Array) => Uint8Array} [host] answers what the program asks
   * @returns {{status: number, output: Uint8Array, messages: string}}
   */
  run(input, host = null) {
    const run = this.#prepare(input);
    this.#host = host;
    let status = 0;
    try {
      status = run();
    } catch (error) {
      status = this.#failed(error);
    } finally {
      this.#clear();
    }
    return this.#result(status);
  }

  /**
   * The same with a host that answers with promises. The program is suspended when it
   * waits, which not every engine can do. It must not be run again until the end.
   * @param {Uint8Array} input
   * @param {(message: Uint8Array) => Promise<Uint8Array>} host
   */
  async runLater(input, host) {
    const run = WebAssembly.promising(this.#prepare(input));
    this.#hostLater = host;
    let status = 0;
    try {
      status = await run();
    } catch (error) {
      status = this.#failed(error);
    } finally {
      this.#clear();
    }
    return this.#result(status);
  }

  #prepare(input) {
    const run = this.#run;
    if (run === undefined) throw new TypeError("the program can be run only once");
    this.#run = this.#main;
    this.#begins(input);
    this.#messages = [];
    return run;
  }

  #begins(input) {
    this.#input = input;
    this.#at = 0;
    this.#ended = false;
    this.#output = [];
  }

  #failed(error) {
    if (error instanceof Exit) return error.status;
    error.messages = this.messages();
    throw error;
  }

  #clear() {
    this.#input = new Uint8Array(0);
    this.#host = null;
    this.#hostLater = null;
  }

  #result(status) {
    const output = join(this.#output);
    this.#output = [];
    return { status, output, messages: this.messages() };
  }

  /** What was written to standard error, such as the reason of a panic. */
  messages() {
    return new TextDecoder().decode(join(this.#messages));
  }

  /** What a run that failed has written to standard output. */
  written() {
    return join(this.#output);
  }

  /** The memory as it is now; it moves when it grows. */
  view() {
    return new DataView(this.#memory.buffer);
  }

  bytes(at, length) {
    return new Uint8Array(this.#memory.buffer, at >>> 0, length >>> 0);
  }

  /** Copies bytes into memory of the program. */
  lend(bytes) {
    if (bytes.length === 0) return 1;
    const at = this.#allocate(0, 0, 1, bytes.length) >>> 0;
    this.bytes(at, bytes.length).set(bytes);
    return at;
  }

  allocate(size, align) {
    return this.#allocate(0, 0, align, size) >>> 0;
  }

  #write(stream, at, length, result) {
    const sink = stream === STDERR ? this.#messages : this.#output;
    sink.push(this.bytes(at, length).slice());
    this.view().setUint8(result, 0);
  }

  #imports(module, more) {
    const ok = (_stream, result) => this.view().setUint8(result, 0);
    const none = (result) => this.view().setUint8(result, 0);
    const empty = (result) => {
      this.view().setUint32(result, 4, true);
      this.view().setUint32(result + 4, 0, true);
    };
    const write = (stream, at, length, result) => this.#write(stream, at, length, result);
    const block = () => {
      if (this.#hostLater === null || !this.#ended || this.#output.length === 0) return undefined;
      return this.#hostLater(join(this.#output)).then((answer) => this.#begins(answer));
    };
    const read = (_stream, length, result) => {
      if (this.#host !== null && this.#ended && this.#output.length > 0) {
        this.#begins(this.#host(join(this.#output)));
      }
      const left = this.#input.length - this.#at;
      const view = () => this.view();
      if (left === 0) {
        // The stream is closed.
        this.#ended = true;
        view().setUint8(result, 1);
        view().setUint8(result + 4, 1);
        return;
      }
      const count = length < BigInt(left) ? Number(length) : left;
      const at = this.lend(this.#input.subarray(this.#at, this.#at + count));
      this.#at += count;
      view().setUint8(result, 0);
      view().setUint32(result + 4, at, true);
      view().setUint32(result + 8, count, true);
    };
    const random = () => crypto.getRandomValues(new BigUint64Array(1))[0];
    const randomBytes = (length, result) => {
      const bytes = new Uint8Array(Number(length));
      for (let at = 0; at < bytes.length; at += 65536) crypto.getRandomValues(bytes.subarray(at, at + 65536));
      const at = this.lend(bytes);
      this.view().setUint32(result, at, true);
      this.view().setUint32(result + 4, bytes.length, true);
    };
    const known = {
      "wasi:cli/stdin": { "get-stdin": () => STDIN },
      "wasi:cli/stdout": { "get-stdout": () => STDOUT },
      "wasi:cli/stderr": { "get-stderr": () => STDERR },
      "wasi:cli/terminal-stdin": { "get-terminal-stdin": none },
      "wasi:cli/terminal-stdout": { "get-terminal-stdout": none },
      "wasi:cli/terminal-stderr": { "get-terminal-stderr": none },
      "wasi:cli/environment": { "get-environment": empty, "get-arguments": empty, "initial-cwd": none },
      "wasi:cli/exit": {
        exit: (status) => {
          throw new Exit(status);
        },
        "exit-with-code": (status) => {
          throw new Exit(status);
        },
      },
      "wasi:io/streams": {
        "[method]input-stream.read": read,
        "[method]input-stream.blocking-read": read,
        "[method]input-stream.subscribe": () => READY,
        "[method]output-stream.check-write": (_stream, result) => {
          this.view().setUint8(result, 0);
          this.view().setBigUint64(result + 8, 1n << 20n, true);
        },
        "[method]output-stream.write": write,
        "[method]output-stream.blocking-write-and-flush": write,
        "[method]output-stream.flush": ok,
        "[method]output-stream.blocking-flush": ok,
        "[method]output-stream.subscribe": () => READY,
      },
      "wasi:io/poll": {
        "[method]pollable.block": suspends ? new WebAssembly.Suspending(block) : block,
        "[method]pollable.ready": () => 1,
        poll: (_list, count, result) => {
          const at = this.allocate(4 * count, 4);
          const view = this.view();
          for (let i = 0; i < count; i += 1) view.setUint32(at + 4 * i, i, true);
          view.setUint32(result, at, true);
          view.setUint32(result + 4, count, true);
        },
      },
      "wasi:clocks/monotonic-clock": {
        now: () => BigInt(Math.round(performance.now() * 1e6)),
        "subscribe-duration": () => READY,
        "subscribe-instant": () => READY,
      },
      "wasi:clocks/wall-clock": {
        now: (result) => {
          const now = Date.now();
          this.view().setBigUint64(result, BigInt(Math.floor(now / 1000)), true);
          this.view().setUint32(result + 8, (now % 1000) * 1e6, true);
        },
      },
      "wasi:random/random": { "get-random-u64": random, "get-random-bytes": randomBytes },
      "wasi:random/insecure": { "get-insecure-random-u64": random, "get-insecure-random-bytes": randomBytes },
      "wasi:random/insecure-seed": {
        "insecure-seed": (result) => {
          this.view().setBigUint64(result, random(), true);
          this.view().setBigUint64(result + 8, random(), true);
        },
      },
      "wasi:filesystem/preopens": { "get-directories": empty },
    };
    const further = more(this, known);
    const imports = {};
    for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
      if (kind !== "function") throw new TypeError(`unexpected import ${from} ${name}`);
      const interfaceName = from.replace(/@.*$/, "");
      const found = further[interfaceName]?.[name] ?? known[interfaceName]?.[name];
      const missing = () => {
        throw new Error(`the program needs ${from} ${name}, which is not available`);
      };
      imports[from] ??= {};
      imports[from][name] = found ?? (name.startsWith("[resource-drop]") ? () => {} : missing);
    }
    return imports;
  }
}

function join(chunks) {
  if (chunks.length === 1) return chunks[0];
  const all = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
  let at = 0;
  for (const chunk of chunks) {
    all.set(chunk, at);
    at += chunk.length;
  }
  return all;
}
