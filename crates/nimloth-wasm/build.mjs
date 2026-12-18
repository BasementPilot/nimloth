// Builds js/nimloth.wasm:
//
//     node build.mjs
//
// With --notices, which `npm pack` and `npm publish` use, also the notices for the data in it.

import { execFileSync } from "node:child_process";
import { copyFileSync, cpSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";

const workspace = fileURLToPath(new URL("../../", import.meta.url));
const target = fileURLToPath(new URL("js/nimloth.wasm", import.meta.url));

const build = ["build", "--locked", "--profile", "wasm", "--target", "wasm32-wasip2", "-p", "nimloth-wasm"];

// The places of panics in the standard library contain the path of the toolchain, and that the name of the user.
const toolchain = execFileSync("rustc", ["--print", "sysroot"], { cwd: workspace }).toString().trim();
const flags = process.env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ?? process.env.RUSTFLAGS?.split(" ") ?? [];
const env = {
  ...process.env,
  CARGO_ENCODED_RUSTFLAGS: [...flags.filter(Boolean), `--remap-path-prefix=${toolchain}=rust`].join("\x1f"),
};

const messages = execFileSync("cargo", [...build, "--message-format", "json-render-diagnostics"], {
  cwd: workspace,
  env,
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 1 << 28,
});
const artifacts = messages.toString().split("\n").filter(Boolean).map((line) => JSON.parse(line));
const module = artifacts.flatMap((m) => m.filenames ?? []).find((name) => name.endsWith("nimloth-wasm.wasm"));
copyFileSync(module, target);
console.log(`${target}: ${(statSync(target).size / 1e6).toFixed(1)} MB`);

if (process.argv.includes("--notices")) {
  const here = fileURLToPath(new URL("./", import.meta.url));
  copyFileSync(`${workspace}THIRD-PARTY.md`, `${here}THIRD-PARTY.md`);
  cpSync(`${workspace}LICENSES`, `${here}LICENSES`, { recursive: true });
}
