//! The WebAssembly module behind `js/nimloth.js`.
//!
//! JavaScript calls `main` for every request: the request is what standard
//! input holds, and the response goes to standard output. The documents and
//! programs of earlier requests are still there, as the memory of the module
//! stays as it is. In between, the module can ask for something in the same way
//! (ADR 0032).

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use nimloth_wasm::Session;

/// Memory for small requests.
const RESERVE: usize = 1 << 20;

thread_local! {
    static SESSION: RefCell<Session> = RefCell::new(Session::with_host(ask));
}

fn write(message: &[u8]) -> std::io::Result<()> {
    let mut output = std::io::stdout().lock();
    // Standard output looks for the last line end in all that is left, each
    // time that it has written 4 KiB. Small pieces keep that from growing with
    // the square of the length.
    message.chunks(4096).try_for_each(|piece| output.write_all(piece))?;
    output.flush()
}

/// Asks JavaScript for something while a request is being answered.
fn ask(message: &[u8], waits: bool) -> std::io::Result<Vec<u8>> {
    write(message)?;
    if waits {
        // Nothing but this makes the program wait, so js/wasi.js suspends it
        // here until it has the answer.
        std::thread::sleep(Duration::from_nanos(1));
    }
    let mut answer = Vec::new();
    std::io::stdin().lock().read_to_end(&mut answer)?;
    Ok(answer)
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
    match write(&response) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
