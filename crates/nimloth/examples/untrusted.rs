//! Limits for documents and expressions that come from others.
//!
//! Run with `cargo run -p nimloth --example untrusted`.

use std::time::Duration;

use nimloth::{CancellationToken, Document, ErrorCategory, EvaluationLimits, ParseOptions, Sequence, XPath};

fn evaluate(document: &[u8], expression: &str) -> Result<Sequence, nimloth::Error> {
    // Cancels all work that takes too long, from another thread.
    let token = CancellationToken::new();
    let timer = token.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        timer.cancel();
    });

    let options = ParseOptions::default().max_depth(200).max_steps(50_000_000).cancellation(token.clone());
    let document = Document::parse_bytes(document, &options)?;
    let limits =
        EvaluationLimits::default().max_steps(10_000_000).max_sequence_length(100_000).max_string_length(1_000_000);
    XPath::builder()
        .max_steps(1_000_000)
        .cancellation(token.clone())
        .compile(expression)?
        .context()
        .document(&document)
        .limits(limits)
        .cancellation(token)
        .evaluate()
}

fn main() {
    let entity = b"<!DOCTYPE a [<!ENTITY e SYSTEM 'file:///etc/passwd'>]><a>&e;</a>";
    for (document, expression) in [
        (&b"<a><b/><b/></a>"[..], "count(//b)"),
        (&b"<a/>"[..], "count(for $x in 1 to 1000000, $y in 1 to 1000000 return $x * $y)"),
        (&entity[..], "string(.)"),
        (&b"<a/>"[..], "doc('file:///etc/passwd')"),
        (&b"<a>"[..], "1"),
    ] {
        match evaluate(document, expression) {
            Ok(result) => println!("{} item(s)", result.len()),
            Err(error) => match error.category() {
                ErrorCategory::Limit => println!("too much work: {error}"),
                ErrorCategory::Input => println!("bad document: {error}"),
                ErrorCategory::Static | ErrorCategory::Type => println!("bad expression: {error}"),
                _ => println!("failed: {error}"),
            },
        }
    }
}
