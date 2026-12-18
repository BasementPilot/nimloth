//! Calls a function written in Rust from XPath.
//!
//! Run with `cargo run -p nimloth --example functions`.

use std::collections::HashMap;

use nimloth::{AtomicValue, Document, Sequence, XPath};

fn main() -> Result<(), nimloth::Error> {
    let stock = HashMap::from([("A1".to_owned(), 5), ("B2".to_owned(), 0)]);

    let expression = XPath::builder()
        .namespace("shop", "urn:example:shop")?
        .function("shop:stock", &["xs:string"], "xs:integer?", move |arguments| {
            let Some(code) = arguments[0].first() else { return Ok(Sequence::empty()) };
            Ok(stock.get(&code.string_value()?).map_or_else(Sequence::empty, |&n| AtomicValue::from(n).into()))
        })?
        .compile("//product[shop:stock(@code) > 0]/@name")?;

    let products = Document::parse(
        r#"<products><product code="A1" name="Lamp"/><product code="B2" name="Chair"/><product code="C3" name="Desk"/></products>"#,
    )?;
    for name in expression.evaluate(&products)?.iter() {
        println!("in stock: {}", name.string_value()?);
    }
    Ok(())
}
