//! The language server as editors use it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

struct Editor {
    program: Child,
    input: ChildStdin,
    messages: Receiver<String>,
}

impl Editor {
    fn start() -> Editor {
        let mut program = Command::new(env!("CARGO_BIN_EXE_nimloth"))
            .args(["lsp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = program.stdin.take().unwrap();
        let mut output = BufReader::new(program.stdout.take().unwrap());
        let (sender, messages) = channel();
        std::thread::spawn(move || {
            loop {
                let mut header = String::new();
                if output.read_line(&mut header).unwrap_or(0) == 0 {
                    return;
                }
                let length: usize = header.trim().strip_prefix("Content-Length: ").unwrap().parse().unwrap();
                let mut message = vec![0; length + 2];
                output.read_exact(&mut message).unwrap();
                sender.send(String::from_utf8(message.split_off(2)).unwrap()).unwrap();
            }
        });
        Editor { program, input, messages }
    }

    fn send(&mut self, message: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{message}", message.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&self) -> String {
        self.messages.recv_timeout(Duration::from_secs(60)).expect("an answer")
    }
}

#[test]
fn a_session() {
    let mut editor = Editor::start();
    editor.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"rootUri":null}}"#);
    let answer = editor.receive();
    assert!(answer.starts_with(r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"#), "{answer}");
    editor.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
    editor.send(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"untitled:a.xq","languageId":"xquery","version":1,"text":"1 +\n $b"}}}"#,
    );
    let expected = r#"{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"untitled:a.xq","diagnostics":[{"range":{"start":{"line":1,"character":1},"end":{"line":1,"character":3}},"severity":1,"source":"nimloth","message":"variable $b is not declared","code":"XPST0008"}]}}"#;
    assert_eq!(editor.receive(), expected);
    editor.send(
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"untitled:a.xq","version":2},"contentChanges":[{"text":"1 +\n 2"}]}}"#,
    );
    assert!(editor.receive().ends_with(r#""diagnostics":[]}}"#));
    editor.send(r#"{"jsonrpc":"2.0","id":"x","method":"textDocument/rename","params":{}}"#);
    let expected =
        r#"{"jsonrpc":"2.0","id":"x","error":{"code":-32601,"message":"'textDocument/rename' is not supported"}}"#;
    assert_eq!(editor.receive(), expected);
    editor.send("{");
    assert!(editor.receive().contains("-32700"));
    editor.send(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#);
    assert_eq!(editor.receive(), r#"{"jsonrpc":"2.0","id":2,"result":null}"#);
    editor.send(r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{}}"#);
    assert!(editor.receive().contains("-32600"));
    editor.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
    assert!(editor.program.wait().unwrap().success());
}

#[test]
fn the_end_of_the_input_ends_the_program() {
    let Editor { mut program, input, .. } = Editor::start();
    drop(input);
    assert!(program.wait().unwrap().success());
}

#[test]
fn arguments() {
    let run = |arguments: &[&str]| Command::new(env!("CARGO_BIN_EXE_nimloth")).args(arguments).output().unwrap();
    let output = run(&["lsp", "--help"]);
    assert!(String::from_utf8(output.stdout).unwrap().contains("nimloth lsp"));
    assert_eq!(run(&["lsp", "--other"]).status.code(), Some(2));
}

/// What is not a message ends the program with an error, because the next one cannot be found after it.
#[test]
fn broken_input() {
    let run = |input: &str| {
        let mut program = Command::new(env!("CARGO_BIN_EXE_nimloth"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // It can end before it has read everything.
        let _ = program.stdin.take().unwrap().write_all(input.as_bytes());
        let output = program.wait_with_output().unwrap();
        (output.status.code(), String::from_utf8(output.stderr).unwrap())
    };
    assert_eq!(run(""), (Some(0), String::new()));
    assert_eq!(run("content-length: 2\r\nContent-Type: x\r\n\r\n{}"), (Some(0), String::new()));
    for (input, error) in [
        ("Content-Type: x\r\n\r\n{}", "a message has no Content-Length"),
        ("Content-Length: x\r\n\r\n{}", "a message has no Content-Length"),
        ("Content-Length: 999999999999\r\n\r\n{}", "a message is too long"),
        ("Content-Length: 3\r\n\r\n{}", "the input ends within a message"),
        ("Content-Length: 3\r\n", "the input ends within the header of a message"),
    ] {
        assert_eq!(run(input), (Some(3), format!("nimloth: {error}\n")), "{input}");
    }
}
