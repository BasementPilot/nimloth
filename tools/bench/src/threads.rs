//! The same work in several threads, with one document for all of them and with one for each.
//!
//! Both should be as fast. If threads with the same document are slower, they write to the same memory (ADR 0038).

use std::hint::black_box;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use nimloth::xquery::{Execution, Query};
use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Error, Schema, ValidationOptions, XPath};

const EXPRESSIONS: [&str; 5] = [
    "count(/orders/order)",
    "count(//item)",
    "count(//order/@id)",
    "sum(//item)",
    "count(//order[@day = '7']/customer)",
];

const STYLESHEET: &str = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
    <xsl:mode on-no-match='shallow-copy'/><xsl:template match='item'/></xsl:stylesheet>";

const QUERY: &str = "for $o in //order group by $c := $o/customer return count($o)";

const SCHEMA: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
    <xs:element name='orders'><xs:complexType><xs:sequence>
      <xs:element name='order' maxOccurs='unbounded'><xs:complexType><xs:sequence>
        <xs:element name='customer' type='xs:string'/>
        <xs:element name='item'><xs:complexType><xs:simpleContent><xs:extension base='xs:decimal'>
          <xs:attribute name='sku' type='xs:string'/></xs:extension></xs:simpleContent></xs:complexType></xs:element>
      </xs:sequence><xs:attribute name='id' type='xs:string'/><xs:attribute name='day' type='xs:integer'/>
      </xs:complexType></xs:element>
    </xs:sequence></xs:complexType></xs:element></xs:schema>";

type Work = Box<dyn Fn(&Document) -> Result<(), Error> + Sync>;

/// How often a second the work is done by one thread for each document.
fn rate(documents: &[&Document], work: &Work, budget: Duration) -> Result<f64, Error> {
    let start = Barrier::new(documents.len());
    std::thread::scope(|scope| {
        let start = &start;
        let run = |document| {
            scope.spawn(move || {
                let warm = work(document);
                start.wait();
                warm?;
                let (begin, mut times) = (Instant::now(), 0_u32);
                while begin.elapsed() < budget {
                    work(document)?;
                    times += 1;
                }
                Ok(f64::from(times) / begin.elapsed().as_secs_f64())
            })
        };
        let threads: Vec<_> = documents.iter().map(|document| run(*document)).collect();
        let failed = |_| Err(Error::new("FOER0000", "a thread of the benchmark ended"));
        threads.into_iter().map(|thread| thread.join().unwrap_or_else(failed)).sum()
    })
}

/// Measures all kinds of programs with the document `xml`.
pub fn run(xml: &str, budget: Duration) -> Result<(), Error> {
    let count = std::thread::available_parallelism().map_or(4, usize::from).min(16);
    let documents = (0..count).map(|_| Document::parse(xml)).collect::<Result<Vec<_>, _>>()?;
    let own: Vec<&Document> = documents.iter().collect();
    let Some(first) = documents.first() else { return Ok(()) };
    let shared = vec![first; count];

    let mut tasks: Vec<(String, Work)> = Vec::new();
    for source in EXPRESSIONS {
        let expression = XPath::compile(source)?;
        tasks.push((source.to_owned(), Box::new(move |d| expression.evaluate(d).map(|v| drop(black_box(v))))));
    }
    let query = Query::parse(QUERY)?;
    let run = move |d: &Document| Execution::new(&query).source(d.root()).run().map(|v| drop(black_box(v)));
    tasks.push(("XQuery: groups".to_owned(), Box::new(run)));
    let sheet = Stylesheet::parse(STYLESHEET)?;
    let run = move |d: &Document| {
        Transformation::new(&sheet).source(d.root()).run().into_result().map(|v| drop(black_box(v)))
    };
    tasks.push(("XSLT: copy".to_owned(), Box::new(run)));
    let schema = Schema::parse(SCHEMA)?;
    schema.validate(first)?;
    let run = move |d: &Document| schema.assess(d, &ValidationOptions::default()).map(|v| drop(black_box(v)));
    tasks.push(("XML Schema: assess".to_owned(), Box::new(run)));

    println!("\nruns a second with {count} threads ({} bytes)", xml.len());
    println!("{:<44} {:>10} {:>16} {:>16}", "", "1 thread", "one document", "one for each");
    for (name, work) in &tasks {
        let one = rate(&[first], work, budget)?;
        let (same, each) = (rate(&shared, work, budget)?, rate(&own, work, budget)?);
        println!("{name:<44} {one:>10.0} {same:>9.0} {:>5.1}x {each:>9.0} {:>5.1}x", same / one, each / one);
    }
    Ok(())
}
