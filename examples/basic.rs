//! Basic Nimloth usage: parse a document and evaluate XPath expressions.
//!
//! Run with `cargo run -p nimloth --example basic`.

use nimloth::{Document, XPath};

fn main() -> Result<(), nimloth::Error> {
    let document = Document::parse(r#"<books><book price="42">Rust</book><book price="7">XML</book></books>"#)?;

    let expensive = XPath::compile("//book[@price > 20]")?;
    for item in expensive.evaluate(&document)?.iter() {
        println!("expensive: {}", item.string_value()?);
    }

    let squares = XPath::compile("for $x in 1 to 10 return $x * $x")?;
    let values: Vec<String> =
        squares.evaluate_without_context()?.iter().map(|i| i.string_value()).collect::<Result<_, _>>()?;
    println!("squares: {}", values.join(" "));

    let expression = XPath::builder().variable("minimum")?.compile("count(//book[@price > $minimum])")?;
    let count = expression.context().document(&document).variable("minimum", 5)?.evaluate()?;
    println!("books above 5: {}", count.iter().map(|i| i.string_value()).collect::<Result<String, _>>()?);
    Ok(())
}
