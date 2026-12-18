//! Runs a query with XQuery 3.1.
//!
//! Run with `cargo run -p nimloth --example xquery`.

use nimloth::xquery::{Execution, Query};
use nimloth::{AtomicValue, Document, QName};

const QUERY: &str = r#"
declare variable $minimum as xs:decimal external := 0;
<report>{
  for $book in //book
  where $book/@price >= $minimum
  group by $year := $book/@year
  order by $year
  return <year value="{$year}" books="{count($book)}" total="{sum($book/@price)}"/>
}</report>"#;

fn main() -> Result<(), nimloth::Error> {
    let query = Query::parse(QUERY)?;
    let books = Document::parse(
        r#"<books><book year="2021" price="30"/><book year="2019" price="9"/><book year="2021" price="12"/></books>"#,
    )?;

    let all = Execution::new(&query).source(books.root()).run()?;
    println!("{}", all.serialize()?);

    let expensive = Execution::new(&query)
        .source(books.root())
        .variable(QName::local("minimum"), AtomicValue::from(10).into())
        .run()?;
    println!("{}", expensive.serialize()?);
    Ok(())
}
