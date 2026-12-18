//! Transforms a document with XSLT 3.0.
//!
//! Run with `cargo run -p nimloth --example xslt`.

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{AtomicValue, Document, QName};

const STYLESHEET: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html" indent="yes"/>
  <xsl:param name="title"/>
  <xsl:template match="/books">
    <html><head><title><xsl:value-of select="$title"/></title></head><body>
      <xsl:for-each-group select="book" group-by="@year">
        <xsl:sort select="current-grouping-key()"/>
        <h2><xsl:value-of select="current-grouping-key()"/></h2>
        <p><xsl:value-of select="current-group()/title" separator=", "/></p>
      </xsl:for-each-group>
    </body></html>
  </xsl:template>
</xsl:stylesheet>"#;

fn main() -> Result<(), nimloth::Error> {
    // A stylesheet is compiled once and can be used in many threads.
    let stylesheet = Stylesheet::builder().compile(&Document::parse(STYLESHEET)?.root())?;
    let books = Document::parse(
        r#"<books><book year="2021"><title>B</title></book><book year="2019"><title>A</title></book>
           <book year="2021"><title>C</title></book></books>"#,
    )?;

    let outcome = Transformation::new(&stylesheet)
        .source(books.root())
        .parameter(QName::local("title"), AtomicValue::from("Books").into())
        .run();
    for message in outcome.messages() {
        eprintln!("message: {}", message.content().string_value());
    }
    println!("{}", outcome.into_result()?.principal().serialize()?);
    Ok(())
}
