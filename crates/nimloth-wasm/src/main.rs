//! The WebAssembly module behind `js/nimloth.js`.
//!
//! JavaScript calls `main` for every request: the request is what standard
//! input holds, and the response goes to standard output. The documents and
//! programs of earlier requests are still there, as the memory of the module
//! stays as it is.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::io::{Read, Write};
use std::process::ExitCode;

use nimloth_wasm::Session;

/// Memory for small requests.
const RESERVE: usize = 1 << 20;

thread_local! {
    static SESSION: RefCell<Session> = RefCell::new(Session::new());
}

fn main() -> ExitCode {
    let mut request = Vec::new();
    if std::io::stdin().lock().read_to_end(&mut request).is_err() {
        return ExitCode::FAILURE;
    }
    // The memory would grow by 64 KiB each time, and some engines copy all of it
    // then. A document takes several times the space of its text.
    drop(Vec::<u8>::with_capacity(RESERVE.max(4 * request.len())));
    let response = SESSION.with_borrow_mut(|session| session.answer(&request));
    let mut output = std::io::stdout().lock();
    // Standard output looks for the last line end in all that is left, each
    // time that it has written 4 KiB. Small pieces keep that from growing with
    // the square of the length.
    let written = response.chunks(4096).try_for_each(|piece| output.write_all(piece));
    match written.and_then(|()| output.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
