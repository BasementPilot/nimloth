//! Validation with an XML Schema and with rules of Schematron, in one report.

use std::fmt;
use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, Resources};
use nimloth_xsd::{ValidationOptions, Violation};

use crate::schematron::{self, Finding};
use crate::{Document, Result, Schema};

/// Validates documents with an XML Schema, with schemas of [Schematron](crate::schematron), or with both.
/// It is cheap to clone, and can be shared between threads.
///
/// ```
/// use nimloth::{Document, ParseOptions, Schema, Validator, schematron};
///
/// let structure = Schema::parse(
///     "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
///        <xs:element name='invoice'>
///          <xs:complexType>
///            <xs:sequence><xs:element name='line' type='xs:decimal' maxOccurs='unbounded'/></xs:sequence>
///            <xs:attribute name='total' type='xs:decimal'/>
///          </xs:complexType>
///        </xs:element>
///      </xs:schema>",
/// )?;
/// let rules = schematron::Schema::parse(
///     "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'>
///        <pattern>
///          <rule context='invoice'>
///            <assert id='R1' test='@total = sum(line)'>The total is wrong.</assert>
///            <report id='R2' test='count(line) gt 2' role='warning'>This is long.</report>
///          </rule>
///        </pattern>
///      </schema>",
/// )?;
/// let validator = Validator::new().schema(structure).rules(rules).hint("warning");
///
/// let problems = |text: &str| -> nimloth::Result<_> {
///     let document = Document::parse_with(text, &ParseOptions::default().line_numbers(true))?;
///     let report = validator.run(&document)?;
///     let problems: Vec<_> = report.problems().iter().map(|p| format!("{} in line {:?}", p.code().unwrap_or("-"), p.line())).collect();
///     Ok((report.is_valid(), problems.join(", ")))
/// };
/// let wrong = "<invoice total='9'>\n<line>3</line>\n<line>x</line></invoice>";
/// assert_eq!(problems(wrong)?, (false, "cvc-datatype-valid in line Some(3)".to_owned()));
/// let wrong = "<invoice total='9'>\n<line>3</line></invoice>";
/// assert_eq!(problems(wrong)?, (false, "R1 in line Some(1)".to_owned()));
/// // A hint does not matter.
/// let long = "<invoice total='3'><line>1</line><line>1</line><line>1</line></invoice>";
/// assert_eq!(problems(long)?, (true, "R2 in line Some(1)".to_owned()));
/// # Ok::<(), nimloth::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Validator {
    schema: Option<Schema>,
    options: ValidationOptions,
    rules: Vec<schematron::Schema>,
    hints: Vec<String>,
    rules_always: bool,
    resources: Arc<Resources>,
    limits: EvaluationLimits,
}

impl Default for Validator {
    fn default() -> Self {
        Self::new()
    }
}

impl Validator {
    /// A validator for which every document is valid.
    pub fn new() -> Self {
        Self {
            schema: None,
            options: ValidationOptions::default(),
            rules: Vec::new(),
            hints: Vec::new(),
            rules_always: false,
            resources: Arc::default(),
            limits: EvaluationLimits::default(),
        }
    }

    /// The XML Schema. There is at most one, which can have several documents
    /// (see [`Schema::builder`]).
    #[must_use]
    pub fn schema(mut self, schema: Schema) -> Self {
        self.schema = Some(schema);
        self
    }

    /// Options for the validation with the XML Schema.
    #[must_use]
    pub fn options(mut self, options: ValidationOptions) -> Self {
        self.options = options;
        self
    }

    /// Adds a schema of Schematron. They are applied in the order of the calls.
    #[must_use]
    pub fn rules(mut self, rules: schematron::Schema) -> Self {
        self.rules.push(rules);
        self
    }

    /// Findings whose role, severity or one of whose flags is this word are only hints: a document with them is
    /// still valid.
    #[must_use]
    pub fn hint(mut self, word: &str) -> Self {
        self.hints.push(word.to_owned());
        self
    }

    /// Applies the rules also to documents that do not conform to the XML Schema. By default, that does not happen:
    /// rules may rely on the structure, and an error in one of their expressions would hide
    /// what is wrong with it.
    #[must_use]
    pub fn rules_always(mut self, always: bool) -> Self {
        self.rules_always = always;
        self
    }

    /// Where the documents come from that rules refer to. By default, none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.resources = resources;
        self
    }

    /// Limits for each schema of Schematron. Those for the XML Schema are in
    /// [`ValidationOptions`].
    #[must_use]
    pub fn limits(mut self, limits: EvaluationLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Validates a document. The rules see it as it was parsed, without default values of the
    /// XML Schema.
    ///
    /// # Errors
    ///
    /// Only if validity cannot be decided, such as errors in the expressions of rules (but see
    /// [`ValidationReport::warnings`]), limits, and documents that are missing.
    pub fn run(&self, document: &Document) -> Result<ValidationReport> {
        let mut problems = Vec::new();
        if let Some(schema) = &self.schema {
            let validation = schema.assess(document, &self.options)?;
            let problem = |v: &Violation| Problem { cause: ProblemCause::Schema(v.clone()), is_hint: false };
            problems.extend(validation.violations().iter().map(problem));
        }
        let conforms = problems.is_empty();
        let mut reports = Vec::new();
        if conforms || self.rules_always {
            for (number, rules) in self.rules.iter().enumerate() {
                let validation = schematron::Validation::new(rules)
                    .resources(Arc::clone(&self.resources))
                    .limits(self.limits.clone());
                let report = validation.run(&document.root())?;
                problems.extend(report.findings().iter().map(|finding| Problem {
                    is_hint: self.hints.iter().any(|word| finding.is_marked(word)),
                    cause: ProblemCause::Rule { schema: number, finding: finding.clone() },
                }));
                reports.push(report);
            }
        }
        Ok(ValidationReport { problems, conforms, reports })
    }
}

/// What a [`Validator`] found in a document.
#[derive(Debug)]
pub struct ValidationReport {
    problems: Vec<Problem>,
    conforms: bool,
    reports: Vec<schematron::Report>,
}

impl ValidationReport {
    /// Whether there are no problems but [hints](Validator::hint).
    pub fn is_valid(&self) -> bool {
        self.problems.iter().all(Problem::is_hint)
    }

    /// Whether the document conforms to the XML Schema, which is also so if there is none.
    pub fn conforms_to_schema(&self) -> bool {
        self.conforms
    }

    /// All problems: those of the XML Schema, and then those of the rules.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The [warnings](schematron::Report::warnings) of all rules: some of them did not apply because of an error.
    pub fn warnings(&self) -> impl Iterator<Item = &str> {
        self.reports.iter().flat_map(|report| report.warnings()).map(String::as_str)
    }

    /// The reports for the schemas of Schematron in their order, such as for SVRL. There are none if the
    /// rules were not applied.
    pub fn rule_reports(&self) -> &[schematron::Report] {
        &self.reports
    }
}

/// Where a [`Problem`] comes from, with all that is known about it.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum ProblemCause {
    /// The document violates the XML Schema.
    Schema(Violation),
    /// A rule found something.
    #[non_exhaustive]
    Rule {
        /// The number of the schema of Schematron, from 0.
        schema: usize,
        /// What it found.
        finding: Finding,
    },
}

/// Something that is wrong with a document, or a hint.
#[derive(Clone, Debug)]
pub struct Problem {
    cause: ProblemCause,
    is_hint: bool,
}

impl Problem {
    /// Where it comes from.
    pub fn cause(&self) -> &ProblemCause {
        &self.cause
    }

    /// Whether the document is valid in spite of it (see [`Validator::hint`]).
    pub fn is_hint(&self) -> bool {
        self.is_hint
    }

    /// The rule of the specification of XML Schema, such as `cvc-type.3.1.3`, or the ID of the
    /// assertion, if it has one.
    pub fn code(&self) -> Option<&str> {
        match &self.cause {
            ProblemCause::Schema(violation) => Some(violation.rule),
            ProblemCause::Rule { finding, .. } => finding.id(),
        }
    }

    /// What is wrong.
    pub fn message(&self) -> String {
        match &self.cause {
            ProblemCause::Schema(violation) => violation.message.clone(),
            ProblemCause::Rule { finding, .. } => finding.message(),
        }
    }

    /// The place in the document: a path such as `/order/item[2]` for the XML Schema, and what
    /// `fn:path` gives for rules.
    pub fn location(&self) -> String {
        match &self.cause {
            ProblemCause::Schema(violation) => violation.path.clone(),
            ProblemCause::Rule { finding, .. } => finding.location(),
        }
    }

    /// The line, if the document was parsed with
    /// [`ParseOptions::line_numbers`](crate::ParseOptions::line_numbers).
    pub fn line(&self) -> Option<u32> {
        match &self.cause {
            ProblemCause::Schema(violation) => violation.line,
            ProblemCause::Rule { finding, .. } => finding.line(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            ProblemCause::Schema(violation) => write!(f, "{violation}"),
            ProblemCause::Rule { finding, .. } => write!(f, "{finding}"),
        }
    }
}
