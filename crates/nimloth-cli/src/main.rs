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

use std::io::{ErrorKind, Write};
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

/// Standard output, which remembers that something could not be written.
struct Output {
    // Not locked: transformations write trace values from another thread.
    stdout: std::io::Stdout,
    error: Option<std::io::Error>,
}

impl Output {
    fn checked<T>(&mut self, result: std::io::Result<T>) -> std::io::Result<T> {
        if let Err(e) = &result {
            if e.kind() != ErrorKind::Interrupted && self.error.is_none() {
                self.error = Some(std::io::Error::new(e.kind(), e.to_string()));
            }
        }
        result
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.stdout.write(bytes);
        self.checked(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let flushed = self.stdout.flush();
        self.checked(flushed)
    }
}

/// Runs the command. Its status is that of an error if a part of its output was lost.
fn run(arguments: Vec<String>) -> Status {
    let mut stdout = Output { stdout: std::io::stdout(), error: None };
    let status = execute(&arguments, &mut stdout);
    // The end of the output can still be in a buffer.
    let _ = stdout.flush();
    match stdout.error {
        Some(e) if status == Status::Success => {
            // Who closed a pipe does not want to know more.
            if e.kind() != ErrorKind::BrokenPipe {
                let _ = writeln!(std::io::stderr(), "error: cannot write to standard output: {e}");
            }
            Status::Input
        }
        _ => status,
    }
}

fn execute(arguments: &[String], stdout: &mut Output) -> Status {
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
        "xpath" => xpath_command::run(&arguments[1..], stdout, &mut stderr),
        "validate" => validate_command::run(&arguments[1..], stdout, &mut stderr),
        "xslt" => xslt_command::run(&arguments[1..], stdout, &mut stderr),
        "xquery" => xquery_command::run(&arguments[1..], stdout, &mut stderr),
        "lsp" => lsp::run(&arguments[1..], stdout, &mut stderr),
        other => {
            let _ = writeln!(stderr, "nimloth: unknown command '{other}'\n\n{USAGE}");
            Status::Usage
        }
    }
}

/// Whether the platform can start threads: WebAssembly cannot.
pub(crate) const HAS_THREADS: bool = !cfg!(target_family = "wasm");

fn main() -> ExitCode {
    let arguments = std::env::args_os().skip(1).map(std::ffi::OsString::into_string).collect();
    let arguments: Vec<String> = match arguments {
        Ok(arguments) => arguments,
        Err(argument) => {
            let _ = writeln!(std::io::stderr(), "nimloth: the argument {argument:?} is not valid Unicode");
            return ExitCode::from(Status::Usage as u8);
        }
    };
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
