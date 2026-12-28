//! Validation against document type definitions (XML 1.0 §2.8, §5.1).

use nimloth_xdm::{Document, Error, NimlothCode, Result, WorkBudget};

use crate::options::ParseOptions;
use crate::parser::DtdViolation;

/// The result of checking a document against its DTD.
#[derive(Debug)]
pub struct DtdValidation {
    document: Document,
    violations: Vec<DtdViolation>,
}

impl DtdValidation {
    /// Whether the document is valid.
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }

    /// The violations of validity constraints, at most as many as were asked
    /// for.
    pub fn violations(&self) -> &[DtdViolation] {
        &self.violations
    }

    /// The document, valid or not. It is the same that the parser gives
    /// without validation, except after references to undeclared entities, which
    /// are violations here: those in the document leave no text, and the
    /// declarations after one of a parameter entity still count.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The document if it is valid, else an error with the first violation
    /// (`nmlt:NMLT0007`).
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0007` if the document is not valid.
    pub fn into_document(self) -> Result<Document> {
        let Some(first) = self.violations.first() else { return Ok(self.document) };
        let error = Error::nimloth(NimlothCode::InvalidDocument, format!("{}: {}", first.constraint, first.message));
        Err(match first.location {
            Some(location) => error.with_location(location),
            None => error,
        })
    }
}

/// Parses a document and checks the validity constraints of XML, with at most
/// `max_violations` in the result.
///
/// Errors are only for documents that are not well-formed or cannot be
/// checked. That needs the whole DTD and all entities, so `nmlt:NMLT0002` is
/// raised if [`ParseOptions::resolver`] does not provide one.
///
/// # Errors
///
/// Those of [`parse_document`](crate::parse_document).
pub fn validate_document(bytes: &[u8], options: &ParseOptions, max_violations: usize) -> Result<DtdValidation> {
    validate_document_within(bytes, options, max_violations, &options.budget())
}

/// Like [`validate_document`], with steps from `budget`, which replaces the
/// step limit and the cancellation token of the options.
///
/// # Errors
///
/// Those of [`validate_document`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008`
/// if it was cancelled.
pub fn validate_document_within(
    bytes: &[u8],
    options: &ParseOptions,
    max_violations: usize,
    budget: &WorkBudget,
) -> Result<DtdValidation> {
    budget.spend_text(bytes.len())?;
    let text = crate::decode::decode(bytes)?;
    let (document, violations) = crate::read(&text, options, budget, Some(max_violations))?;
    Ok(DtdValidation { document, violations })
}
