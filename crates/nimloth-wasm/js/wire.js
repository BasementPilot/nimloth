// The format of requests and responses (src/wire.rs): a tag, then the length
// of what follows as four bytes (little endian) where it is not fixed.
// JavaScript values stand for themselves: null, booleans, numbers, strings,
// Uint8Array, arrays, and plain objects.

/** Values deeper than this are refused, here and in src/wire.rs. */
export const MAX_DEPTH = 256;

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

class Writer {
  #bytes = new Uint8Array(1024);
  #view = new DataView(this.#bytes.buffer);
  #at = 0;

  #room(length) {
    if (this.#at + length <= this.#bytes.length) return;
    const bytes = new Uint8Array(Math.max(2 * this.#bytes.length, this.#at + length));
    bytes.set(this.#bytes.subarray(0, this.#at));
    this.#bytes = bytes;
    this.#view = new DataView(bytes.buffer);
  }

  #tag(tag) {
    this.#room(1);
    this.#bytes[this.#at++] = tag;
  }

  #length(length) {
    this.#room(4);
    this.#view.setUint32(this.#at, length, true);
    this.#at += 4;
  }

  #text(text) {
    if (!isWellFormed(text)) throw new TypeError("a string has half of a surrogate pair, which is no character");
    // Most texts are ASCII. One with more is measured by encoding it.
    this.#room(4 + text.length);
    const { read, written } = encoder.encodeInto(text, this.#bytes.subarray(this.#at + 4));
    if (read === text.length) {
      this.#view.setUint32(this.#at, written, true);
      this.#at += 4 + written;
      return;
    }
    const bytes = encoder.encode(text);
    this.#length(bytes.length);
    this.#raw(bytes);
  }

  #raw(bytes) {
    this.#room(bytes.length);
    this.#bytes.set(bytes, this.#at);
    this.#at += bytes.length;
  }

  value(value, depth) {
    if (depth > MAX_DEPTH) throw new RangeError(`values are nested deeper than ${MAX_DEPTH} levels`);
    if (value === null || value === undefined) {
      this.#tag(0);
    } else if (typeof value === "boolean") {
      this.#tag(value ? 2 : 1);
    } else if (typeof value === "number") {
      this.#tag(3);
      this.#room(8);
      this.#view.setFloat64(this.#at, value, true);
      this.#at += 8;
    } else if (typeof value === "string") {
      this.#tag(4);
      this.#text(value);
    } else if (value instanceof Uint8Array) {
      this.#tag(5);
      this.#length(value.length);
      this.#raw(value);
    } else if (Array.isArray(value)) {
      this.#tag(6);
      this.#length(value.length);
      for (const member of value) this.value(member, depth + 1);
    } else if (typeof value === "object") {
      this.#tag(7);
      const entries = Object.entries(value);
      this.#length(entries.length);
      for (const [key, entry] of entries) {
        this.#text(key);
        this.value(entry, depth + 1);
      }
    } else {
      throw new TypeError(`a ${typeof value} cannot be passed on`);
    }
  }

  finish() {
    return this.#bytes.subarray(0, this.#at);
  }
}

export function encode(value) {
  const writer = new Writer();
  writer.value(value, 0);
  return writer.finish();
}

function isWellFormed(text) {
  return typeof text.isWellFormed === "function" ? text.isWellFormed() : !/\p{Surrogate}/u.test(text);
}

export function decode(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let at = 0;
  const length = () => {
    const length = view.getUint32(at, true);
    at += 4;
    return length;
  };
  const text = () => {
    const end = length() + at;
    const text = decoder.decode(bytes.subarray(at, end));
    at = end;
    return text;
  };
  const value = () => {
    const tag = bytes[at++];
    switch (tag) {
      case 0:
        return null;
      case 1:
      case 2:
        return tag === 2;
      case 3: {
        const number = view.getFloat64(at, true);
        at += 8;
        return number;
      }
      case 4:
        return text();
      case 5: {
        const start = length() + at;
        const slice = bytes.slice(at, start);
        at = start;
        return slice;
      }
      case 6: {
        const list = [];
        for (let left = length(); left > 0; left -= 1) list.push(value());
        return list;
      }
      case 7: {
        // Without prototype, as any key is possible.
        const map = Object.create(null);
        for (let left = length(); left > 0; left -= 1) {
          const key = text();
          map[key] = value();
        }
        return map;
      }
      default:
        throw new TypeError("the response is malformed");
    }
  };
  return value();
}
