// Documents that come in pieces, and results that are passed on in pieces. The
// module asks for them while it answers a request (src/host.rs, ADR 0032).

import { decode, encode } from "./wire.js";

/** A larger piece is passed on in several. */
const PIECE = 1 << 20;

/** The sources and the places for results of one transformation. */
export class Streams {
  #wrong;
  #output;
  #waits;
  #sources = [];
  #readers = new Map();
  #sinks = new Map();
  #last = 0;
  /** What a source or a place for results has thrown first. */
  failure = null;

  /**
   * @param {(uri: string | null) => unknown} output
   * @param {boolean} waits whether promises are possible
   * @param {(reason: string) => Error} wrong
   */
  constructor(output, waits, wrong) {
    if (typeof output !== "function") throw wrong("the option 'output' must be a function");
    this.#output = output;
    this.#waits = waits;
    this.#wrong = wrong;
  }

  /** A source for a request: its number, and whether it can be read again. */
  add(source) {
    let open = source;
    let often = true;
    if (typeof Blob === "function" && source instanceof Blob) {
      open = () => source.stream();
    } else if (Array.isArray(source)) {
      open = () => source;
    } else if (typeof source !== "function") {
      if (!isInPieces(source)) {
        throw this.#wrong("a source must be a string, a Uint8Array, or something that gives a Uint8Array for each piece");
      }
      open = () => source;
      often = false;
    }
    this.#sources.push(open);
    return [this.#sources.length - 1, often];
  }

  /** The answer to a message, now. */
  answer(message) {
    const work = this.#answer(message);
    let step = work.next();
    while (!step.done) {
      if (typeof step.value?.then === "function") {
        // Nobody will wait for it.
        step.value.then(undefined, () => {});
        step = work.throw(this.#wrong("promises and web streams need 'streamAsync'"));
      } else {
        step = work.next(step.value);
      }
    }
    return step.value;
  }

  /** The same, and what it needs may take time. */
  async answerLater(message) {
    const work = this.#answer(message);
    let step = work.next();
    while (!step.done) {
      let value;
      try {
        value = await step.value;
      } catch (error) {
        step = work.throw(error);
        continue;
      }
      step = work.next(value);
    }
    return step.value;
  }

  /** Yields what may be a promise. */
  *#answer(message) {
    const { do: what, number, value } = decode(message);
    try {
      return encode({ ok: yield* this.#perform(what, number, value) });
    } catch (error) {
      if (what !== "leave") this.failure ??= error;
      // Half of a surrogate pair would be an error here.
      const reason = String(error?.message ?? error).replace(/\p{Surrogate}/gu, "\uFFFD");
      return encode({ error: reason });
    }
  }

  *#perform(what, number, value) {
    switch (what) {
      case "open": {
        const pieces = iterator(yield this.#sources[number](), this.#waits, this.#wrong);
        this.#last += 1;
        this.#readers.set(this.#last, { pieces, rest: null });
        return this.#last;
      }
      case "read": {
        const reader = this.#readers.get(number);
        if (reader.rest === null) {
          const { done, value } = yield reader.pieces.next();
          if (done) {
            this.#readers.delete(number);
            return null;
          }
          reader.rest = this.#bytes(value);
        }
        const piece = reader.rest.subarray(0, PIECE);
        reader.rest = reader.rest.length > PIECE ? reader.rest.subarray(PIECE) : null;
        return piece;
      }
      case "leave": {
        const reader = this.#readers.get(number);
        this.#readers.delete(number);
        yield reader?.pieces.return?.();
        return null;
      }
      case "create": {
        const sink = place(yield this.#output(value), this.#wrong);
        this.#last += 1;
        this.#sinks.set(this.#last, sink);
        return this.#last;
      }
      case "write":
        yield this.#sinks.get(number).write(value);
        return null;
      case "close":
        yield this.#sinks.get(number).close?.();
        this.#sinks.delete(number);
        return null;
      default:
        throw new TypeError(`there is no operation '${what}'`);
    }
  }

  #bytes(piece) {
    if (piece instanceof Uint8Array) return piece;
    if (ArrayBuffer.isView(piece)) return new Uint8Array(piece.buffer, piece.byteOffset, piece.byteLength);
    if (piece instanceof ArrayBuffer) return new Uint8Array(piece);
    throw this.#wrong("every piece of a source must be a Uint8Array, as the document says how it is encoded");
  }

  /** Lets go of what a failure has left open. Returns promises of that. */
  abandon(error) {
    const left = [];
    const attempt = (work) => {
      try {
        left.push(Promise.resolve(work()).catch(() => {}));
      } catch {
        // There is an error already.
      }
    };
    for (const { pieces } of this.#readers.values()) attempt(() => pieces.return?.());
    for (const sink of this.#sinks.values()) attempt(() => sink.abort?.(error));
    this.#readers.clear();
    this.#sinks.clear();
    return left;
  }
}

function isInPieces(value) {
  if (value === null || typeof value !== "object") return false;
  return [value[Symbol.iterator], value[Symbol.asyncIterator], value.getReader].some((f) => typeof f === "function");
}

function iterator(source, waits, wrong) {
  if (source instanceof Uint8Array || source instanceof ArrayBuffer) return [source].values();
  if (isInPieces(source)) {
    if (typeof source[Symbol.iterator] === "function") return source[Symbol.iterator]();
    if (!waits) throw wrong("promises and web streams need 'streamAsync'");
    if (typeof source[Symbol.asyncIterator] === "function") return source[Symbol.asyncIterator]();
    // Not every browser can iterate over a ReadableStream.
    const reader = source.getReader();
    return { next: () => reader.read(), return: () => reader.cancel() };
  }
  throw wrong("a source must give a Uint8Array for each piece");
}

/** Where a result goes: an object with `write`, and maybe `close` and `abort`. */
function place(value, wrong) {
  if (typeof value === "function") return { write: value };
  if (typeof value?.getWriter === "function") {
    const writer = value.getWriter();
    // The promise of the stream's end is of no interest, but would be an error that nobody handles.
    writer.closed.catch(() => {});
    return { write: (b) => writer.write(b), close: () => writer.close(), abort: (error) => writer.abort(error) };
  }
  if (typeof value?.write !== "function") {
    throw wrong("the function 'output' must return a function, a WritableStream or an object with 'write'");
  }
  if (typeof value.pipe === "function" || typeof value.end === "function") {
    throw wrong("streams of Node.js must become web streams, with Writable.toWeb");
  }
  return value;
}
