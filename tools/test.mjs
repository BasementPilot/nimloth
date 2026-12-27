// Runs all tests, like `cargo test --workspace --no-fail-fast`, but the test programs side by side and not one after the other:
//
//     node tools/test.mjs
//
// Arguments are for cargo and replace `--workspace`: `node tools/test.mjs -p nimloth-xsd -p nimloth-xslt`.
// Only the output of what fails is shown.

import { spawn, spawnSync } from "node:child_process";
import { availableParallelism } from "node:os";
import { dirname, relative } from "node:path";
import { fileURLToPath } from "node:url";

const workspace = fileURLToPath(new URL("../", import.meta.url));
const given = process.argv.slice(2);
const cargo = ["test", "--locked", ...(given.length > 0 ? given : ["--workspace"])];

const build = spawnSync("cargo", [...cargo, "--no-run", "--message-format", "json-render-diagnostics"], {
  cwd: workspace,
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 1 << 28,
});
if (build.error) throw build.error;
if (build.status !== 0) process.exit(build.status ?? 1);

const artifacts = build.stdout.toString().split("\n").filter((line) => line.startsWith("{")).map((line) => JSON.parse(line));
// Like cargo, each program runs in the folder of its package.
const tests = artifacts.filter((m) => m.reason === "compiler-artifact" && m.profile.test && m.executable);
const work = tests.map((m) => ({ name: relative(workspace, m.target.src_path), file: m.executable, args: [], cwd: dirname(m.manifest_path) }));
// The examples in the documentation have no programs that could be started here. For several libraries, cargo would test
// them one after the other, so each has a cargo of its own: with the same arguments, but not those that choose packages.
const choice = /^(-p|--package|--exclude)$/;
const others = given.filter((arg, i) => !choice.test(given[i - 1]) && !/^(-p|--package|--exclude|--workspace|--all$)/.test(arg));
for (const { package_id, target } of tests.filter((m) => m.target.doctest)) {
  const args = ["test", "--locked", ...others, "--no-fail-fast", "--doc", "-p", package_id];
  work.push({ name: `documentation of ${target.name}`, file: "cargo", args, cwd: workspace });
}

const count = { passed: 0, failed: 0, ignored: 0 };
const failures = [];
const times = [];

function run({ name, file, args, cwd }) {
  return new Promise((done) => {
    const start = performance.now();
    const output = [];
    const child = spawn(file, args, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    child.stdout.on("data", (data) => output.push(data));
    child.stderr.on("data", (data) => output.push(data));
    child.on("error", (error) => output.push(Buffer.from(`${error}\n`)));
    child.on("close", (code, signal) => {
      const text = Buffer.concat(output).toString();
      for (const [, passed, failed, ignored] of text.matchAll(/^test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored/gm)) {
        count.passed += Number(passed);
        count.failed += Number(failed);
        count.ignored += Number(ignored);
      }
      if (code !== 0) {
        failures.push(name);
        console.log(`\n==== ${name} failed (${signal ?? `exit code ${code}`})\n${text}`);
      }
      times.push([(performance.now() - start) / 1000, name]);
      done();
    });
  });
}

const start = performance.now();
const next = work.values();
await Promise.all(Array.from({ length: availableParallelism() }, async () => {
  for (const program of next) await run(program);
}));

const seconds = ((performance.now() - start) / 1000).toFixed(1);
const slowest = times.sort((a, b) => b[0] - a[0]).slice(0, 3).map(([time, name]) => `${name} ${time.toFixed(1)} s`);
console.log(`\n${work.length} programs in ${seconds} s; the slowest: ${slowest.join(", ")}`);
console.log(`${count.passed} passed, ${count.failed} failed, ${count.ignored} ignored`);
if (failures.length > 0) console.log(`failed: ${failures.join(", ")}`);
process.exitCode = failures.length > 0 ? 1 : 0;
