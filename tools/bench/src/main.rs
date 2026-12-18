//! A dependency-free benchmark harness.
//!
//! Run with `cargo run --release -p nimloth-bench`. Workloads are generated
//! deterministically, so results are comparable across runs on the same
//! machine. Benchmarks are kept separate from correctness tests.

#![forbid(unsafe_code)]

use std::hint::black_box;
use std::time::{Duration, Instant};

use nimloth::{Document, XPath};

/// Runs `f` repeatedly for about `budget` and reports the median of
/// per-iteration times over several samples.
fn bench(name: &str, budget: Duration, mut f: impl FnMut()) {
    // Warm up.
    f();
    let mut samples = Vec::new();
    let start = Instant::now();
    while start.elapsed() < budget || samples.len() < 5 {
        let t = Instant::now();
        f();
        samples.push(t.elapsed());
    }
    samples.sort();
    let median = samples[samples.len() / 2];
    println!("{name:<48} median {:>12.3?}  ({} samples)", median, samples.len());
}

/// A library document with `n` books.
fn library(n: usize) -> String {
    let mut s = String::from("<library>");
    for i in 0..n {
        s.push_str(&format!(
            "<book id=\"b{i}\" price=\"{}\"><title>Title {i}</title><author>Author {}</author></book>",
            (i * 37) % 100,
            i % 50
        ));
    }
    s.push_str("</library>");
    s
}

fn main() -> Result<(), nimloth::Error> {
    let budget = Duration::from_millis(500);
    let xml = library(10_000);
    println!("workload: library with 10,000 books ({} bytes)", xml.len());

    bench("parse document", budget, || {
        black_box(Document::parse(black_box(&xml)).ok());
    });

    let document = Document::parse(&xml)?;
    bench("compile //book[@price > 50]/title", budget, || {
        black_box(XPath::compile(black_box("//book[@price > 50]/title")).ok());
    });

    for expression in [
        "count(//book)",
        "//book[@price > 50]/title",
        "sum(//book/@price)",
        "(//book)[last()]/@id",
        "//book[author = 'Author 7'][1]",
        "count(//title/ancestor::*)",
        "distinct-values(//author)",
        "exists(//book[@price > 50])",
        "if (//book[author = 'Author 7']/title) then 1 else 0",
        "empty(//book[title = 'none'])",
        "(//book/title)[1]",
        "head(//book[@price > 50])",
        "(//book)[position() < 10]/@id",
    ] {
        let compiled = XPath::compile(expression)?;
        bench(&format!("evaluate {expression}"), budget, || {
            black_box(compiled.evaluate(&document).ok());
        });
    }

    let arithmetic = XPath::compile("sum(for $i in 1 to 100000 return $i * $i mod 7)")?;
    bench("evaluate sum(for $i in 1 to 100000 ...)", budget, || {
        black_box(arithmetic.evaluate_without_context().ok());
    });

    // What sequences cost that are built as a whole (ADR 0021).
    println!("\nsequences of 1,000,000 integers");
    for expression in [
        "count(for $i in 1 to 1000000 return $i + 1)",
        "count((1 to 1000000) ! (. + 1))",
        "count((1 to 1000000)[. mod 7 = 0])",
        "sum(1 to 1000000)",
        "let $s := 1 to 1000000 return count($s)",
        "for-each(1 to 1000000, function($i) { () })",
        "some $i in 1 to 1000000 satisfies $i = 5",
        "every $i in 1 to 1000000 satisfies $i > 0",
        "head(1 to 1000000)",
        "(1 to 1000000)[5]",
        "(1 to 1000000)[last()]",
        "((1 to 1000000) ! (. + 1))[1]",
        "exists((1 to 1000000)[. mod 7 = 0])",
        "head(for $i in 1 to 1000000 return $i + 1)",
        "map:size(map:merge((1 to 100000) ! map:entry(., .)))",
        "map:size(fold-left(1 to 100000, map {}, function($m, $i) { map:put($m, $i, $i) }))",
        "let $m := map:merge((1 to 100000) ! map:entry(., .)) return sum((1 to 100000) ! $m(.))",
    ] {
        let compiled = XPath::compile(expression)?;
        bench(&format!("evaluate {expression}"), budget, || {
            black_box(compiled.evaluate_without_context().ok());
        });
    }
    Ok(())
}
