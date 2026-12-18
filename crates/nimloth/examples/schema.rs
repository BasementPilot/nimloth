//! Validates documents against an XML Schema and uses its types in XPath.
//!
//! Run with `cargo run -p nimloth --example schema`.

use nimloth::{Document, Schema, ValidationOptions, XPath};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="order">
    <xs:complexType>
      <xs:sequence><xs:element name="item" type="item" maxOccurs="unbounded"/></xs:sequence>
      <xs:attribute name="date" type="xs:date" use="required"/>
    </xs:complexType>
  </xs:element>
  <xs:complexType name="item">
    <xs:simpleContent>
      <xs:extension base="xs:decimal"><xs:attribute name="count" type="xs:positiveInteger" default="1"/></xs:extension>
    </xs:simpleContent>
  </xs:complexType>
</xs:schema>"#;

fn main() -> Result<(), nimloth::Error> {
    let schema = Schema::parse(SCHEMA)?;

    // The result of the validation has types and the default values of attributes.
    let order = Document::parse(r#"<order date="2026-03-01"><item count="3">9.50</item><item>20</item></order>"#)?;
    let typed = schema.validate(&order)?;
    let total = XPath::builder().schema(&schema).compile("sum(//item ! (. * @count))")?.evaluate(&typed)?;
    for item in total.iter() {
        println!("total: {}", item.string_value()?);
    }

    // `assess` reports everything that is wrong instead of the first error.
    let wrong = Document::parse(r#"<order date="tomorrow"><item count="0">1</item><gift/></order>"#)?;
    let validation = schema.assess(&wrong, &ValidationOptions::default().max_violations(10))?;
    for violation in validation.violations() {
        println!("{} at {}: {}", violation.rule, violation.path, violation.message);
    }
    Ok(())
}
