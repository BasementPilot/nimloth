// Builds and runs tests/integration/examples/bare_wasm.rs for wasm32-unknown-unknown:
//
//     node tools/wasm/bare.mjs
//
// There is no system at all: the module must not import anything.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const workspace = fileURLToPath(new URL("../../", import.meta.url));
const build = ["build", "--locked", "--release", "--target", "wasm32-unknown-unknown", "-p", "nimloth-integration-tests"];
const messages = execFileSync("cargo", [...build, "--example", "bare_wasm", "--message-format", "json-render-diagnostics"], {
  cwd: workspace,
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 1 << 28,
});
const artifacts = messages.toString().split("\n").filter(Boolean).map((line) => JSON.parse(line));
const file = artifacts.flatMap((m) => m.filenames ?? []).find((name) => name.endsWith("bare_wasm.wasm"));

const module = new WebAssembly.Module(readFileSync(file));
const imports = WebAssembly.Module.imports(module);
if (imports.length > 0) {
  console.error("the module has imports:", imports);
  process.exit(1);
}
const failed = new WebAssembly.Instance(module).exports.main(0, 0);
console.log(failed === 0 ? "all checks passed" : `check ${failed} of bare_wasm.rs failed`);
process.exitCode = failed === 0 ? 0 : 1;
