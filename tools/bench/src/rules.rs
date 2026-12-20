//! Rules of Schematron for invoices (EN 16931): how long it takes until they can be used, and to validate with them.
//!
//! `-- rules <folder>`, where the folder is a copy of <https://github.com/ConnectingEurope/eInvoicing-EN16931>.

use std::hint::black_box;
use std::path::Path;
use std::time::Duration;

use nimloth::schematron::Schema as Rules;
use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Error, NimlothCode, Schema, ValidationOptions};

use crate::bench;

const XSD: &str = "schema/D16B SCRDM (Subset)/coupled clm/CII/uncefact/data/standard/CrossIndustryInvoice_100pD16B.xsd";

/// An invoice whose lines are there `times` times.
fn longer(text: &str, line: &str, times: usize) -> Option<String> {
    let (open, close) = (format!("<{line}>"), format!("</{line}>"));
    let start = text.find(&open)?;
    let end = text.rfind(&close)? + close.len();
    Some(format!("{}{}{}", &text[..start], text[start..end].repeat(times), &text[end..]))
}

pub fn run(folder: &Path, budget: Duration) -> Result<(), Error> {
    let syntaxes = [
        ("UBL", "examples/ubl-tc434-example1.xml", "cac:InvoiceLine"),
        ("CII", "examples/CII_example1.xml", "ram:IncludedSupplyChainTradeLineItem"),
    ];
    for (syntax, example, line) in syntaxes {
        let part = folder.join(syntax.to_lowercase());
        let source = part.join(format!("schematron/EN16931-{syntax}-validation.sch"));
        println!("\n{syntax}");
        bench("load the rules", budget, || {
            black_box(Rules::from_file(&source).ok());
        });
        let sheet = Document::from_file(part.join(format!("xslt/EN16931-{syntax}-validation.xslt")))?;
        bench("compile the published stylesheet", budget, || {
            black_box(Stylesheet::builder().compile(&sheet.root()).ok());
        });
        let rules = Rules::from_file(&source)?;
        let sheet = Stylesheet::builder().compile(&sheet.root())?;
        let path = part.join(example);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("{}: {e}", path.display())))?;
        for times in [1, 50] {
            let Some(text) = longer(&text, line, times) else { continue };
            let document = Document::parse(&text)?;
            let findings = rules.validate(&document.root())?.findings().len();
            println!("invoice of {} bytes, {findings} findings", text.len());
            bench("parse", budget, || {
                black_box(Document::parse(&text).ok());
            });
            bench("validate", budget, || {
                black_box(rules.validate(&document.root()).ok());
            });
            bench("the published stylesheet", budget, || {
                black_box(Transformation::new(&sheet).source(document.root()).run().into_result().ok());
            });
        }
        let xsd = part.join(XSD);
        if xsd.exists() {
            bench("load the XML Schema", budget, || {
                black_box(Schema::from_file(&xsd).ok());
            });
            let schema = Schema::from_file(&xsd)?;
            let document = Document::parse(&text)?;
            bench("validate with the XML Schema", budget, || {
                black_box(schema.assess(&document, &ValidationOptions::default()).ok());
            });
        }
    }
    Ok(())
}
