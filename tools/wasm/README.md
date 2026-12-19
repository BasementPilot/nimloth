# Running the workspace as WebAssembly

`run.mjs` runs programs for `wasm32-wasip2` in Node.js, with arguments, environment
variables and files (`files.mjs`). It is for tests only: the JavaScript API
(`crates/nimloth-wasm`) has no files.

Cargo calls it with these settings (Git Bash; the path of `run.mjs` must be absolute):

```sh
export RUSTFLAGS="-C link-arg=--skip-wit-component -C link-arg=-zstack-size=16777216"
export RUSTDOCFLAGS="$RUSTFLAGS"
export CARGO_TARGET_WASM32_WASIP2_RUNNER="node $PWD/tools/wasm/run.mjs"

cargo test --release --target wasm32-wasip2 --workspace --exclude nimloth-cli
cargo run --release --target wasm32-wasip2 -p nimloth-fuzz -- 60000
cargo run --release --target wasm32-wasip2 -p qt3-runner -- "$PWD/tests/conformance/qt3tests" --xquery
```

The first argument makes a core module instead of a component, the second one gives
Rust's stack more room than the budget of Nimloth.

- Paths must be absolute, as WASI starts in `/`. On Windows the drive is the first
  directory (`/D:/nimloth/…`), and `MSYS_NO_PATHCONV=1` keeps Git Bash from changing it.
- There are no threads: programs of Nimloth do their work in place, tests that need
  threads, a large stack or paths of the host are ignored.
- `NIMLOTH_STDIN=1` passes standard input on.
- A program that traps ends with the status 134.

`bare.mjs` is for `wasm32-unknown-unknown`, where there is no system at all: `node tools/wasm/bare.mjs` builds
`tests/integration/examples/bare_wasm.rs` for it, checks that the module has no imports, and runs it.

The results of the suites are in [CONFORMANCE.md](../../CONFORMANCE.md#webassembly).
