//! A dependency-free benchmark harness.
//!
//! Run with `cargo run --release -p nimloth-bench`. Workloads are generated
//! deterministically, so results are comparable across runs on the same
//! machine. Benchmarks are kept separate from correctness tests.
//!
//! `-- xslt [name]` measures only stylesheets, and `-- write <folder>` writes
//! them as files for other processors. `-- rules <folder>` measures the rules for
//! invoices that are in the folder. `-- threads` measures several threads with the same document.

#![forbid(unsafe_code)]

mod rules;
mod stylesheets;
mod threads;

use std::hint::black_box;
use std::time::{Duration, Instant};

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Resources, XPath};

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
    let (best, median) = (samples[0], samples[samples.len() / 2]);
    println!("{name:<48} best {best:>12.3?}  median {median:>12.3?}  ({} samples)", samples.len());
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

/// Orders with attributes, text and white space, as data from databases has them.
fn orders(n: usize) -> String {
    let mut s = String::from("<orders>\n");
    for i in 0..n {
        s.push_str(&format!(
            "<order id=\"o{i}\" day=\"{}\"><customer>Customer {}</customer><item sku=\"s{i}\">12.50</item></order>\n",
            i % 365,
            i % 50
        ));
    }
    s.push_str("</orders>");
    s
}

/// Stylesheets for a document in memory, and while it is read.
fn transformations(budget: Duration) -> Result<(), nimloth::Error> {
    let xml = orders(20_000);
    println!("\nworkload: 20,000 orders ({} bytes)", xml.len());
    bench("parse orders", budget, || {
        black_box(Document::parse(black_box(&xml)).ok());
    });
    let copy = "on-no-match='shallow-copy'/><xsl:template match='item'/>";
    let sums = "on-no-match='shallow-skip'/><xsl:output method='text'/><xsl:template match='/'>
        <xsl:for-each-group select='orders/order/copy-of()' group-by='customer'>
        <xsl:sort select='current-grouping-key()'/><xsl:value-of select='current-grouping-key(), sum(current-group()/item)'/>
        </xsl:for-each-group></xsl:template>";
    let source = Document::parse(&xml)?;
    for (name, body) in [("copy", copy), ("group", sums)] {
        for streamable in ["no", "yes"] {
            let text = format!(
                "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
                 <xsl:mode streamable='{streamable}' {body}</xsl:stylesheet>"
            );
            let stylesheet = Stylesheet::parse(&text)?;
            let mut resources = Resources::new();
            let bytes: std::sync::Arc<[u8]> = xml.as_bytes().into();
            resources
                .add_reader("urn:orders", move || Ok(Box::new(std::io::Cursor::new(std::sync::Arc::clone(&bytes)))));
            let run = Transformation::new(&stylesheet)
                .resources(std::sync::Arc::new(resources))
                .write_results(|_| Ok(Box::new(std::io::sink())));
            let streams = streamable == "yes";
            let run = if streams { run.source_uri("urn:orders") } else { run.source(source.root()) };
            let how = if streams { "streamed, with reading" } else { "in memory, parsed before" };
            assert_eq!(run.run().streamed_documents(), usize::from(streams));
            bench(&format!("{name}, {how}"), budget, || {
                black_box(run.run().into_result().ok());
            });
        }
    }
    Ok(())
}

fn main() -> Result<(), nimloth::Error> {
    let budget = Duration::from_millis(500);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["xslt"] => return stylesheets::run(None, Duration::from_secs(2)),
        ["xslt", name] => return stylesheets::run(Some(name), Duration::from_secs(8)),
        ["rules", folder] => return rules::run(folder.as_ref(), budget),
        ["threads"] => return threads::run(&orders(5_000), Duration::from_secs(1)),
        ["write", folder] => {
            return stylesheets::write(folder.as_ref()).map_err(|e| nimloth::Error::new("FOER0000", e.to_string()));
        }
        _ => {}
    }
    stylesheets::run(None, budget)?;
    transformations(Duration::from_secs(2))?;
    threads::run(&orders(5_000), budget)?;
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
