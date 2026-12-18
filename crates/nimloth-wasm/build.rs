//! Options for the linker.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_FAMILY").is_ok_and(|family| family.split(',').any(|f| f == "wasm")) {
        // JavaScript engines load core modules, not components.
        println!("cargo:rustc-link-arg-bins=--skip-wit-component");
        // Enough for the largest value of the option `stack` in js/nimloth.js.
        println!("cargo:rustc-link-arg-bins=-zstack-size={}", 16 << 20);
    }
}
