// Builds js/nimloth.wasm:
//
//     node build.mjs

import { execFileSync } from "node:child_process";
import { copyFileSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";

const workspace = fileURLToPath(new URL("../../", import.meta.url));
const target = fileURLToPath(new URL("js/nimloth.wasm", import.meta.url));

const build = ["build", "--locked", "--profile", "wasm", "--target", "wasm32-wasip2", "-p", "nimloth-wasm"];
const messages = execFileSync("cargo", [...build, "--message-format", "json-render-diagnostics"], {
  cwd: workspace,
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 1 << 28,
});
const artifacts = messages.toString().split("\n").filter(Boolean).map((line) => JSON.parse(line));
const module = artifacts.flatMap((m) => m.filenames ?? []).find((name) => name.endsWith("nimloth-wasm.wasm"));
copyFileSync(module, target);
console.log(`${target}: ${(statSync(target).size / 1e6).toFixed(1)} MB`);
