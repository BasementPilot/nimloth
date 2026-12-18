// Runs the tests in Node.js, Deno or Bun:
//
//     node --expose-gc test/run.mjs [nimloth.wasm]

import { readFile } from "node:fs/promises";
import process from "node:process";
import { load } from "../js/nimloth.js";
import { run } from "./suite.mjs";

const url = new URL("../js/nimloth.wasm", import.meta.url);
const module = await WebAssembly.compile(await readFile(process.argv[2] ?? url));

// The collector tells what is gone only between two tasks.
const gc = globalThis.gc ?? globalThis.Bun?.gc;
const collect = gc && (async () => {
  gc(true);
  await new Promise((resolve) => setTimeout(resolve, 0));
});

let failed = await run(module, (line) => console.log(line), collect);
if (process.argv[2] === undefined) {
  // By itself, `load` finds the module next to the script.
  for (const source of [undefined, url, url.href, await readFile(url), new Response(await readFile(url))]) {
    const value = (await load(source)).xpath("1 + 1")[0];
    if (value !== 2) failed += 1;
  }
}
process.exitCode = failed === 0 ? 0 : 1;
