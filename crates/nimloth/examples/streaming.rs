//! Transforms a document that is never in memory as a whole.
//!
//! Run with `cargo run --release -p nimloth --example streaming`.

use std::io::{Read, Write};
use std::sync::Arc;

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Resources};

const STYLESHEET: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:mode streamable="yes" on-no-match="shallow-copy"/>
  <xsl:template match="entry[@level = 'debug']"/>
</xsl:stylesheet>"#;

const ENTRIES: usize = 200_000;

/// A log that is made while it is read, instead of a file.
struct Log {
    next: usize,
    rest: Vec<u8>,
}

impl Read for Log {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() && self.next <= ENTRIES + 1 {
            self.rest = match self.next {
                0 => b"<log>".to_vec(),
                n if n <= ENTRIES => {
                    let level = if n % 10 == 0 { "error" } else { "debug" };
                    format!("<entry level=\"{level}\">{n}</entry>").into_bytes()
                }
                _ => b"</log>".to_vec(),
            };
            self.next += 1;
        }
        let length = self.rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&self.rest[..length]);
        self.rest.drain(..length);
        Ok(length)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let stylesheet = Stylesheet::builder().compile(&Document::parse(STYLESHEET)?.root())?;
    let mut resources = Resources::new();
    resources.add_reader("urn:example:log", || Ok(Box::new(Log { next: 0, rest: Vec::new() })));

    let path = std::env::temp_dir().join(format!("nimloth-example-{}.xml", std::process::id()));
    let target = path.clone();
    let outcome = Transformation::new(&stylesheet)
        .resources(Arc::new(resources))
        .source_uri("urn:example:log")
        .write_results(move |_| Ok(Box::new(std::io::BufWriter::new(std::fs::File::create(&target)?))))
        .run();
    println!("documents read as a stream: {}", outcome.streamed_documents());
    outcome.into_result()?;

    writeln!(std::io::stdout(), "bytes written: {}", std::fs::metadata(&path)?.len())?;
    std::fs::remove_file(&path)?;
    Ok(())
}
