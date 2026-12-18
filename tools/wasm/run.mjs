// Runs a program that was compiled for wasm32-wasip2 as a core module, with
// arguments, the environment and files. Cargo calls it for tests and for the
// runners of the W3C suites (see README.md here).

import { readFileSync } from "node:fs";
import { Program } from "../../crates/nimloth-wasm/js/wasi.js";
import { files } from "./files.mjs";

const [, , file, ...args] = process.argv;

const program = new Program(new WebAssembly.Module(readFileSync(file)), (program, known) => {
  /** Writes lists of strings, or of tuples of strings. */
  const list = (rows, result) => {
    const size = 8 * (rows[0]?.length ?? 1);
    const at = program.allocate(size * rows.length, 4);
    rows.flat().forEach((text, i) => {
      const bytes = new TextEncoder().encode(text);
      const place = program.lend(bytes);
      program.view().setUint32(at + 8 * i, place, true);
      program.view().setUint32(at + 8 * i + 4, bytes.length, true);
    });
    program.view().setUint32(result, at, true);
    program.view().setUint32(result + 4, rows.length, true);
  };
  return {
    "wasi:cli/environment": {
      "get-arguments": (result) => list([file, ...args].map((text) => [text]), result),
      "get-environment": (result) => list(Object.entries(process.env), result),
      "initial-cwd": (result) => {
        const bytes = new TextEncoder().encode(process.cwd().replace(/^(?=[A-Za-z]:)/, "/"));
        const at = program.lend(bytes);
        program.view().setUint8(result, 1);
        program.view().setUint32(result + 4, at, true);
        program.view().setUint32(result + 8, bytes.length, true);
      },
    },
    ...files(program, known),
  };
});

const needsInput = process.env.NIMLOTH_STDIN === "1";
try {
  const { status, output, messages } = program.run(needsInput ? readFileSync(0) : new Uint8Array(0));
  process.stdout.write(output);
  process.stderr.write(messages);
  process.exitCode = status;
} catch (error) {
  process.stdout.write(program.written());
  process.stderr.write(`${error.messages}\n${error.stack.slice(0, 3000)}\n`);
  process.exitCode = 134;
}
