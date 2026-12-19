//! Nimloth for JavaScript.
//!
//! A [`Session`] answers requests, which are values of a small binary format
//! ([`Value`]). `src/main.rs` makes a WebAssembly module of it, and
//! `js/nimloth.js` is the API for JavaScript. There is no `unsafe` code
//! (ADR 0025).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod convert;
mod functions;
mod host;
mod report;
mod request;
mod session;
mod wire;

pub use session::Session;
pub use wire::Value;
