//! Requests to a session, without JavaScript. `test/suite.mjs` has the tests
//! of the API.
#![allow(clippy::unwrap_used, clippy::panic)]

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
