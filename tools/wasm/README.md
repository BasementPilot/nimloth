# Running the workspace as WebAssembly

`run.mjs` runs programs for `wasm32-wasip2` in Node.js, with arguments, environment
variables and files (`files.mjs`). It is for tests only: the JavaScript API
(`crates/pegnix-wasm`) has no files.

Cargo calls it with these settings (Git Bash; the path of `run.mjs` must be absolute):

```sh
export RUSTFLAGS="-C link-arg=--skip-wit-component -C link-arg=-zstack-size=16777216"
export RUSTDOCFLAGS="$RUSTFLAGS"
export CARGO_TARGET_WASM32_WASIP2_RUNNER="node $PWD/tools/wasm/run.mjs"

cargo test --release --target wasm32-wasip2 --workspace --exclude pegnix-cli
cargo run --release --target wasm32-wasip2 -p pegnix-fuzz -- 60000
cargo run --release --target wasm32-wasip2 -p qt3-runner -- "$PWD/tests/conformance/qt3tests" --xquery
```

The first argument makes a core module instead of a component, the second one gives
Rust's stack more room than the budget of Pegnix.

- Paths must be absolute, as WASI starts in `/`. On Windows the drive is the first
  directory (`/D:/pegnix/…`), and `MSYS_NO_PATHCONV=1` keeps Git Bash from changing it.
- There are no threads: programs of Pegnix do their work in place, tests that need
  threads, a large stack or paths of the host are ignored.
- `PEGNIX_STDIN=1` passes standard input on.
- A program that traps ends with the status 134.

The results of the suites are in [CONFORMANCE.md](../../CONFORMANCE.md#webassembly).
