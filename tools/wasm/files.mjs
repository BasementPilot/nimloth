// Access to files for programs that tools/wasm/run.mjs runs: what the tests and
// the runners of the W3C suites need of wasi:filesystem. It gives them all files
// of the computer, so it is nothing for programs of others.

import {
  closeSync, existsSync, ftruncateSync, mkdirSync, openSync, readFileSync, readdirSync, readlinkSync, rmdirSync,
  statSync, unlinkSync, writeSync,
} from "node:fs";
import { join, resolve } from "node:path";

const DIRECTORY = 3;
const REGULAR = 6;
/** Places in the enumeration `error-code`. */
const ERRORS = { EACCES: 0, EEXIST: 7, EINVAL: 12, EIO: 13, EISDIR: 14, ENOENT: 20, ENOTDIR: 24, ENOTEMPTY: 25, EPERM: 31 };

/** Imports for a `Program`, and the functions for streams that it falls back to. */
export function files(program, known) {
  const open = new Map();
  let next = 100;
  const add = (value) => {
    open.set((next += 1), value);
    return next;
  };
  const absolute = (path) => (/^[A-Za-z]:/.test(path) ? path : `/${path}`);
  const root = { path: undefined };
  const path = (self, at, length) => {
    const name = new TextDecoder().decode(program.bytes(at, length));
    const base = open.get(self).path;
    return base === undefined ? resolve(absolute(name)) : join(base, name);
  };
  const view = () => program.view();
  /** Calls `work` and writes its error, which is at `place` in the result. */
  const attempt = (result, place, work) => {
    try {
      work();
      view().setUint8(result, 0);
    } catch (error) {
      if (!(error.code in ERRORS)) throw error;
      view().setUint8(result, 1);
      view().setUint8(result + place, ERRORS[error.code]);
    }
  };
  const string = (at, text) => {
    const bytes = new TextEncoder().encode(text);
    const place = program.lend(bytes);
    view().setUint32(at, place, true);
    view().setUint32(at + 4, bytes.length, true);
  };
  const stat = (path, result) =>
    attempt(result, 8, () => {
      const found = path === undefined ? undefined : statSync(path);
      const data = view();
      data.setUint8(result + 8, found === undefined || found.isDirectory() ? DIRECTORY : REGULAR);
      data.setBigUint64(result + 16, 1n, true);
      data.setBigUint64(result + 24, BigInt(found?.size ?? 0), true);
      for (const time of [32, 56, 80]) data.setUint8(result + time, 0);
    });
  const hash = (path, result) =>
    attempt(result, 8, () => {
      let value = 14695981039346656037n;
      for (const c of path ?? "") value = BigInt.asUintN(64, (value ^ BigInt(c.codePointAt(0))) * 1099511628211n);
      view().setBigUint64(result + 8, value, true);
      view().setBigUint64(result + 16, value, true);
    });
  const stream = (result, value) =>
    attempt(result, 4, () => view().setUint32(result + 4, add(value), true));
  const read = (self, length, result) => {
    const file = open.get(self);
    if (file === undefined) return known["wasi:io/streams"]["[method]input-stream.read"](self, length, result);
    file.bytes ??= readFileSync(file.path);
    const part = file.bytes.subarray(file.at, file.at + Math.min(Number(length), 1 << 20));
    if (part.length === 0) {
      view().setUint8(result, 1);
      view().setUint8(result + 4, 1);
      return undefined;
    }
    file.at += part.length;
    const at = program.lend(part);
    view().setUint8(result, 0);
    view().setUint32(result + 4, at, true);
    view().setUint32(result + 8, part.length, true);
    return undefined;
  };
  const write = (self, at, length, result) => {
    const file = open.get(self);
    if (file === undefined) return known["wasi:io/streams"]["[method]output-stream.write"](self, at, length, result);
    const handle = openSync(file.path, "r+");
    file.at += writeSync(handle, program.bytes(at, length), 0, length, file.at);
    closeSync(handle);
    view().setUint8(result, 0);
    return undefined;
  };
  const drop = (self) => void open.delete(self);

  return {
    "wasi:filesystem/preopens": {
      "get-directories": (result) => {
        const at = program.allocate(12, 4);
        view().setUint32(at, add(root), true);
        string(at + 4, "/");
        view().setUint32(result, at, true);
        view().setUint32(result + 4, 1, true);
      },
    },
    "wasi:io/streams": {
      "[method]input-stream.read": read,
      "[method]input-stream.blocking-read": read,
      "[method]output-stream.write": write,
      "[method]output-stream.blocking-write-and-flush": write,
      "[resource-drop]input-stream": drop,
      "[resource-drop]output-stream": drop,
    },
    "wasi:filesystem/types": {
      "[resource-drop]descriptor": drop,
      "[resource-drop]directory-entry-stream": drop,
      "[method]descriptor.read-via-stream": (self, offset, result) =>
        stream(result, { path: open.get(self).path, at: Number(offset) }),
      "[method]descriptor.write-via-stream": (self, offset, result) =>
        stream(result, { path: open.get(self).path, at: Number(offset) }),
      "[method]descriptor.append-via-stream": (self, result) =>
        stream(result, { path: open.get(self).path, at: statSync(open.get(self).path).size }),
      "[method]descriptor.get-flags": (_self, result) => attempt(result, 1, () => view().setUint8(result + 1, 3)),
      "[method]descriptor.get-type": (self, result) =>
        attempt(result, 1, () => view().setUint8(result + 1, open.get(self).path === undefined ? DIRECTORY : REGULAR)),
      "[method]descriptor.stat": (self, result) => stat(open.get(self).path, result),
      "[method]descriptor.stat-at": (self, _flags, at, length, result) => stat(path(self, at, length), result),
      "[method]descriptor.metadata-hash": (self, result) => hash(open.get(self).path, result),
      "[method]descriptor.metadata-hash-at": (self, _flags, at, length, result) =>
        hash(path(self, at, length), result),
      "[method]descriptor.open-at": (self, _flags, at, length, how, _access, result) =>
        attempt(result, 4, () => {
          const name = path(self, at, length);
          const [create, directory, exclusive, truncate] = [1, 2, 4, 8].map((bit) => (how & bit) !== 0);
          const exists = existsSync(name);
          if (exists && create && exclusive) throw Object.assign(new Error(name), { code: "EEXIST" });
          if (!exists && create) closeSync(openSync(name, "w"));
          const found = statSync(name);
          if (directory && !found.isDirectory()) throw Object.assign(new Error(name), { code: "ENOTDIR" });
          if (truncate) {
            const handle = openSync(name, "r+");
            ftruncateSync(handle);
            closeSync(handle);
          }
          view().setUint32(result + 4, add({ path: name }), true);
        }),
      "[method]descriptor.readlink-at": (self, at, length, result) =>
        attempt(result, 4, () => {
          try {
            string(result + 4, readlinkSync(path(self, at, length)));
          } catch (error) {
            // Windows has its own code for files that are no links.
            throw Object.assign(error, { code: error.code === "UNKNOWN" ? "EINVAL" : error.code });
          }
        }),
      "[method]descriptor.create-directory-at": (self, at, length, result) =>
        attempt(result, 1, () => mkdirSync(path(self, at, length))),
      "[method]descriptor.remove-directory-at": (self, at, length, result) =>
        attempt(result, 1, () => rmdirSync(path(self, at, length))),
      "[method]descriptor.unlink-file-at": (self, at, length, result) =>
        attempt(result, 1, () => unlinkSync(path(self, at, length))),
      "[method]descriptor.read-directory": (self, result) =>
        attempt(result, 4, () => {
          const entries = readdirSync(open.get(self).path, { withFileTypes: true });
          view().setUint32(result + 4, add({ entries }), true);
        }),
      "[method]directory-entry-stream.read-directory-entry": (self, result) =>
        attempt(result, 4, () => {
          const entry = open.get(self).entries.shift();
          view().setUint8(result + 4, entry === undefined ? 0 : 1);
          if (entry === undefined) return;
          view().setUint8(result + 8, entry.isDirectory() ? DIRECTORY : REGULAR);
          string(result + 12, entry.name);
        }),
    },
  };
}
