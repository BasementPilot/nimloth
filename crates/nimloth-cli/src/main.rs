//! The `nimloth` command-line tool.
//!
//! Exit codes: 0 success, 1 expression error (static, type or dynamic) or
//! invalid document, 2 usage error, 3 input error (unreadable or malformed
//! document, invalid schema).

#![forbid(unsafe_code)]

mod args;
mod input;
mod lsp;
mod validate_command;
mod xpath_command;
mod xquery_command;
mod xslt_command;

use std::io::Write;
use std::process::ExitCode;

const USAGE: &str = "\
Nimloth — a zero-dependency XML processing engine written in pure Rust.
Born in Franconia. Forged in Rust.

USAGE:
    nimloth xpath [OPTIONS] <EXPRESSION> [FILE | -]
    nimloth validate [--schema XSD | --schematron SCH | --dtd] [OPTIONS] [FILE | -]...
    nimloth xslt [OPTIONS] <STYLESHEET> [FILE | -]
    nimloth xquery [OPTIONS] <QUERY | -> [FILE | -]
    nimloth help [COMMAND]
    nimloth --version
    nimloth --help

COMMANDS:
    xpath       Evaluate an XPath 3.1 expression
    validate    Validate documents against an XML Schema, Schematron or a DTD
    xslt        Transform a document with an XSLT 3.0 stylesheet
    xquery      Run an XQuery 3.1 query
    lsp         Show errors in editors while you write (language server)

Run 'nimloth help COMMAND' for the options of a command.";

/// Exit status categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
    Success = 0,
    ExpressionError = 1,
    Usage = 2,
    Input = 3,
}

fn run(arguments: Vec<String>) -> Status {
    // Not locked: transformations write trace values from another thread.
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let Some(command) = arguments.first() else {
        let _ = writeln!(stderr, "{USAGE}");
        return Status::Usage;
    };
    match command.as_str() {
        "--version" | "-V" => {
            let _ = writeln!(stdout, "nimloth {}", nimloth::VERSION);
            Status::Success
        }
        "--help" | "-h" => {
            let _ = writeln!(stdout, "{USAGE}");
            Status::Success
        }
        "help" => match arguments.get(1).map(String::as_str) {
            Some("xpath") => {
                let _ = writeln!(stdout, "{}", xpath_command::HELP);
                Status::Success
            }
            Some("validate") => {
                let _ = writeln!(stdout, "{}", validate_command::HELP);
                Status::Success
            }
            Some("xslt") => {
                let _ = writeln!(stdout, "{}", xslt_command::HELP);
                Status::Success
            }
            Some("xquery") => {
                let _ = writeln!(stdout, "{}", xquery_command::HELP);
                Status::Success
            }
            Some("lsp") => {
                let _ = writeln!(stdout, "{}", lsp::HELP);
                Status::Success
            }
            None => {
                let _ = writeln!(stdout, "{USAGE}");
                Status::Success
            }
            Some(other) => {
                let _ = writeln!(stderr, "nimloth: unknown command '{other}'");
                Status::Usage
            }
        },
        "xpath" => xpath_command::run(&arguments[1..], &mut stdout, &mut stderr),
        "validate" => validate_command::run(&arguments[1..], &mut stdout, &mut stderr),
        "xslt" => xslt_command::run(&arguments[1..], &mut stdout, &mut stderr),
        "xquery" => xquery_command::run(&arguments[1..], &mut stdout, &mut stderr),
        "lsp" => lsp::run(&arguments[1..], &mut stdout, &mut stderr),
        other => {
            let _ = writeln!(stderr, "nimloth: unknown command '{other}'\n\n{USAGE}");
            Status::Usage
        }
    }
}

/// Whether the platform can start threads: WebAssembly cannot.
pub(crate) const HAS_THREADS: bool = !cfg!(target_family = "wasm");

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // Evaluate on a thread with a generous stack: deeply nested expressions
    // recurse in the compiler and evaluator.
    let status = if HAS_THREADS {
        let worker = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(move || run(arguments));
        match worker.map(|h| h.join()) {
            Ok(Ok(status)) => status,
            Ok(Err(_)) => Status::ExpressionError,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "nimloth: cannot start a thread: {e}");
                Status::ExpressionError
            }
        }
    } else {
        run(arguments)
    };
    ExitCode::from(status as u8)
}
