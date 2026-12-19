//! Requests to a session, without JavaScript. `test/suite.mjs` has the tests
//! of the API.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use nimloth_wasm::{Session, Value};

/// The response to a request with an operation and options.
fn ask<const N: usize>(session: &mut Session, operation: &str, options: [(&str, Value); N]) -> Value {
    let mut entries = vec![("do".to_owned(), Value::text(operation))];
    entries.extend(options.into_iter().map(|(key, value)| (key.to_owned(), value)));
    Value::decode(&session.answer(&Value::Map(entries).encode())).unwrap()
}

fn ok(response: &Value) -> Value {
    assert_eq!(response.get("error"), None);
    response.get("ok").unwrap().clone()
}

fn code(response: &Value) -> String {
    match response.get("error").and_then(|e| e.get("code")) {
        Some(Value::Text(code)) => code.clone(),
        _ => panic!("no error in {response:?}"),
    }
}

#[test]
fn a_document_and_an_expression() {
    let mut session = Session::new();
    let parsed = ask(&mut session, "parse", [("source", Value::text("<a><b>1</b><b>2</b></a>"))]);
    let document = ok(&parsed);
    assert_eq!(document.get("k"), Some(&Value::text("document-node")));
    let program = ok(&ask(&mut session, "expression", [("text", Value::text("sum(//b), //b[1]"))]));
    let response = ask(&mut session, "evaluate", [("program", program.clone()), ("context", document.clone())]);
    let Value::List(items) = ok(&response) else { panic!() };
    assert_eq!(items[0], Value::Number(3.0));
    assert_eq!(items[1].get("l"), Some(&Value::text("b")));
    assert_eq!(session.len(), 3);
    let numbers = [parsed.get("scope").unwrap().clone(), program.clone(), response.get("scope").unwrap().clone()];
    ok(&ask(&mut session, "free", [("numbers", Value::List(numbers.to_vec()))]));
    assert!(session.is_empty());
    assert_eq!(code(&ask(&mut session, "evaluate", [("program", program)])), "NMLT0005");
}

#[test]
fn requests_that_make_no_sense() {
    let mut session = Session::new();
    for bytes in [&b""[..], b"\x09", b"\x07\x01\x00\x00\x00", b"\x03"] {
        assert_eq!(code(&Value::decode(&session.answer(bytes)).unwrap()), "NMLT0005", "{bytes:?}");
    }
    assert_eq!(code(&ask(&mut session, "dance", [])), "NMLT0005");
    let free = ask(&mut session, "free", [("numbers", Value::List(vec![Value::Number(99.0), Value::Null]))]);
    assert_eq!(ok(&free), Value::Null);
    // Something of another kind.
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'/>";
    let schema = ok(&ask(&mut session, "schema", [("documents", Value::List(vec![Value::text(schema)]))]));
    assert_eq!(code(&ask(&mut session, "evaluate", [("program", schema.clone())])), "NMLT0005");
    assert_eq!(code(&ask(&mut session, "result", [("number", schema), ("what", Value::text("text"))])), "NMLT0005");
    for place in [Value::Null, Value::List(vec![Value::Number(1.0)]), Value::List(vec![Value::Number(-1.0); 2])] {
        let node = Value::map([("n", place)]);
        assert_eq!(code(&ask(&mut session, "node", [("node", node), ("what", Value::text("text"))])), "NMLT0005");
    }
    assert_eq!(code(&ask(&mut session, "start", [("stack", Value::Number(1.0))])), "NMLT0005");
}

#[test]
fn requests_at_random() {
    let mut session = Session::new();
    let request = Value::map([
        ("do", Value::text("transform")),
        ("program", Value::Number(1.0)),
        (
            "parameters",
            Value::map([("a", Value::List(vec![Value::map([("i", Value::text("5"))]), Value::Bool(true)]))]),
        ),
        ("source", Value::Bytes(b"<a/>".to_vec())),
    ])
    .encode();
    // Every byte replaced by some others: an answer each time.
    for at in 0..request.len() {
        for byte in [0, 1, 3, 6, 7, 8, 0x7F, 0xFF] {
            let mut changed = request.clone();
            changed[at] = byte;
            let answer = Value::decode(&session.answer(&changed)).unwrap();
            assert!(answer.get("error").is_some());
        }
    }
    assert!(session.is_empty());
}

#[test]
fn recursion_ends_with_an_error() {
    let mut session = Session::new();
    ok(&ask(&mut session, "start", [("stack", Value::Number(200_000.0))]));
    let text = "let $f := function($f, $n) { $f($f, $n + 1) + 1 } return $f($f, 1)";
    let program = ok(&ask(&mut session, "expression", [("text", Value::text(text))]));
    assert_eq!(code(&ask(&mut session, "evaluate", [("program", program)])), "XPDY0130");
    let text = format!("{}1{}", "(".repeat(20_000), ")".repeat(20_000));
    assert_eq!(code(&ask(&mut session, "expression", [("text", Value::text(text))])), "NMLT0001");
}

/// What JavaScript does: gives `pieces` of the only source, and collects the
/// messages.
fn streaming(pieces: Vec<Value>) -> (Session, Arc<Mutex<Vec<Value>>>) {
    let messages = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&messages);
    let left = Mutex::new(pieces.into_iter());
    let session = Session::with_host(move |message, waits| {
        assert!(!waits);
        let message = Value::decode(message).unwrap();
        let answer = match message.get("do") {
            Some(Value::Text(what)) if what == "read" => left.lock().unwrap().next().unwrap_or(Value::Null),
            _ => Value::Number(7.0),
        };
        seen.lock().unwrap().push(message);
        let key = if matches!(answer, Value::Text(_)) { "error" } else { "ok" };
        Ok(Value::map([(key, answer)]).encode())
    });
    (session, messages)
}

const COPY: &str = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
    <xsl:output omit-xml-declaration='yes'/><xsl:mode streamable='yes' on-no-match='shallow-copy'/></xsl:stylesheet>";

fn stream(session: &mut Session) -> Value {
    let program = ok(&ask(session, "stylesheet", [("source", Value::text(COPY))]));
    let source = Value::List(vec![Value::Number(0.0), Value::Bool(false)]);
    let options = [
        ("program", program),
        ("write", Value::Bool(true)),
        ("sourceUri", Value::text("urn:a")),
        ("streams", Value::map([("urn:a", source)])),
    ];
    ask(session, "transform", options)
}

#[test]
fn a_document_in_pieces() {
    let pieces = [&b"<a>"[..], b"", b"b</", b"a>"].map(|piece| Value::Bytes(piece.to_vec()));
    let (mut session, messages) = streaming(pieces.to_vec());
    assert_eq!(ok(&stream(&mut session)), Value::Number(1.0));
    let messages = messages.lock().unwrap();
    let named = |name: &str| messages.iter().filter(|m| m.get("do") == Some(&Value::text(name))).collect::<Vec<_>>();
    assert_eq!(named("open").len(), 1);
    // Until there is none, and nobody has to be told then.
    assert_eq!((named("read").len(), named("leave").len()), (5, 0));
    assert_eq!(named("create")[0].get("value"), Some(&Value::Null));
    assert_eq!(named("write")[0].get("value"), Some(&Value::Bytes(b"<a>b</a>".to_vec())));
    assert_eq!(named("close")[0].get("number"), Some(&Value::Number(7.0)));
}

#[test]
fn hosts_that_fail() {
    // An error, and answers that make no sense.
    for answer in [Value::text("no more"), Value::Number(1.0), Value::Bool(true)] {
        let (mut session, _) = streaming(vec![Value::Bytes(b"<a>".to_vec()), answer]);
        assert_eq!(code(&stream(&mut session)), "FODC0002");
    }
    let (mut session, messages) = streaming(vec![Value::Bytes(b"<a></b>".to_vec())]);
    assert_eq!(code(&stream(&mut session)), "NMLT0003");
    assert!(!messages.lock().unwrap().iter().any(|m| m.get("do") == Some(&Value::text("close"))));
    // Without anybody who answers.
    assert_eq!(code(&stream(&mut Session::new())), "FODC0002");
    for source in [Value::Null, Value::Number(0.0), Value::List(vec![Value::Number(0.0)])] {
        let (mut session, _) = streaming(Vec::new());
        let program = ok(&ask(&mut session, "stylesheet", [("source", Value::text(COPY))]));
        let streams = Value::map([("urn:a", source)]);
        let options = [("program", program), ("write", Value::Bool(true)), ("streams", streams)];
        assert_eq!(code(&ask(&mut session, "transform", options)), "NMLT0005");
    }
}
