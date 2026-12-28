//! Structured diagnostics shared by every Nimloth crate.
//!
//! Every error carries an error code QName. W3C-defined conditions use
//! codes in the `http://www.w3.org/2005/xqt-errors` namespace (for example
//! `err:XPST0003`); implementation-defined conditions use the Nimloth
//! namespace `urn:nimloth:errors` (see [`NimlothCode`]).

use std::fmt;
use std::sync::Arc;

use crate::namespaces;
use crate::qname::QName;

/// Convenience alias used throughout Nimloth.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A half-open byte range `[start, end)` into some source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Span {
    /// Inclusive start byte offset.
    pub start: usize,
    /// Exclusive end byte offset.
    pub end: usize,
}

impl Span {
    /// Creates a span.
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The smallest span covering both spans.
    pub fn to(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }

    /// The 1-based line and column (in characters) of the span start.
    pub fn location(&self, source: &str) -> Location {
        let mut line = 1;
        let mut column = 1;
        for (offset, c) in source.char_indices() {
            if offset >= self.start {
                break;
            }
            if c == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        Location { line, column }
    }
}

/// A 1-based line/column position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// Line number, starting at 1.
    pub line: usize,
    /// Column number in characters, starting at 1.
    pub column: usize,
}

/// The broad class of an error, following the XPath 3.1 classification
/// (section 2.3.1) plus Nimloth-specific classes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCategory {
    /// A static error, detected during static analysis (`XPST*`).
    Static,
    /// A type error (`XPTY*`), static or dynamic.
    Type,
    /// A dynamic error (`XPDY*`, `FO*`, and errors raised by `fn:error`).
    Dynamic,
    /// Malformed input documents.
    Input,
    /// A configured implementation or resource limit was exceeded, or the
    /// operation was cancelled: nothing is known about the result.
    Limit,
    /// A feature that Nimloth does not (yet) support.
    Unsupported,
}

/// Which limit an error of the category [`ErrorCategory::Limit`] is about.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitKind {
    /// The budget has no steps left ([`WorkBudget`](crate::WorkBudget)). With a larger one the same
    /// operation could succeed.
    Steps,
    /// Something is nested too deeply, such as calls of functions or the expression itself, or calls do not
    /// end. More steps do not help.
    Depth,
    /// The operation was [cancelled](crate::CancellationToken).
    Cancelled,
    /// Another limit, such as that for the length of a value or the size of a document.
    Other,
}

/// Nimloth-specific error conditions in the `urn:nimloth:errors` namespace.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NimlothCode {
    /// `NMLT0001`: an evaluation or resource limit was exceeded.
    LimitExceeded,
    /// `NMLT0002`: the requested feature is not supported yet.
    Unsupported,
    /// `NMLT0003`: an XML document is not well-formed.
    MalformedXml,
    /// `NMLT0004`: an external resource could not be read.
    Resource,
    /// `NMLT0005`: an API was used incorrectly (for example an invalid
    /// variable name supplied by the host application).
    InvalidArgument,
    /// `NMLT0006`: a schema document or the schema it describes is invalid.
    InvalidSchema,
    /// `NMLT0007`: a document is not valid against a schema.
    InvalidDocument,
    /// `NMLT0008`: the host application cancelled the operation.
    Cancelled,
    /// `NMLT0009`: the inclusions of a document (XInclude) are wrong.
    InvalidInclusion,
}

impl NimlothCode {
    /// The local part of the error code.
    pub fn local_name(self) -> &'static str {
        match self {
            NimlothCode::LimitExceeded => "NMLT0001",
            NimlothCode::Unsupported => "NMLT0002",
            NimlothCode::MalformedXml => "NMLT0003",
            NimlothCode::Resource => "NMLT0004",
            NimlothCode::InvalidArgument => "NMLT0005",
            NimlothCode::InvalidSchema => "NMLT0006",
            NimlothCode::InvalidDocument => "NMLT0007",
            NimlothCode::Cancelled => "NMLT0008",
            NimlothCode::InvalidInclusion => "NMLT0009",
        }
    }

    fn category(self) -> ErrorCategory {
        match self {
            NimlothCode::LimitExceeded | NimlothCode::Cancelled => ErrorCategory::Limit,
            NimlothCode::Unsupported => ErrorCategory::Unsupported,
            NimlothCode::MalformedXml
            | NimlothCode::InvalidSchema
            | NimlothCode::InvalidDocument
            | NimlothCode::InvalidInclusion => ErrorCategory::Input,
            NimlothCode::Resource | NimlothCode::InvalidArgument => ErrorCategory::Dynamic,
        }
    }
}

/// Where the code that failed is: an instruction of a stylesheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Origin {
    /// The URI of the module.
    pub module: Option<Arc<str>>,
    /// The line in the module.
    pub line: Option<u32>,
    /// For static errors in an expression or pattern: its text, and the place in it if that is known.
    pub expression: Option<(Arc<str>, Option<Span>)>,
}

/// A structured Nimloth error.
///
/// The error is boxed internally so that `Result<T, Error>` stays small.
#[derive(Clone)]
pub struct Error {
    inner: Box<Inner>,
}

#[derive(Clone)]
struct Inner {
    code: QName,
    category: ErrorCategory,
    message: String,
    span: Option<Span>,
    location: Option<Location>,
    cause: Option<Error>,
    source: Option<Arc<dyn std::error::Error + Send + Sync>>,
    value: Option<crate::Sequence>,
    origin: Option<Arc<Origin>>,
    limit: Option<LimitKind>,
    is_global: bool,
    /// Whether the location is one in the module of the origin, and not only in an expression.
    in_module: bool,
}

impl Error {
    /// An error with a W3C error code such as `"XPST0003"`.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        let category = w3c_category(code);
        Self::build(QName::with_prefix(Some("err"), Some(namespaces::ERR), code), category, message.into())
    }

    /// An error with a Nimloth-specific code.
    pub fn nimloth(code: NimlothCode, message: impl Into<String>) -> Self {
        Self::build(
            QName::with_prefix(Some("nmlt"), Some(namespaces::NIMLOTH_ERR), code.local_name()),
            code.category(),
            message.into(),
        )
    }

    /// Shorthand for an unsupported-feature error.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::nimloth(NimlothCode::Unsupported, message)
    }

    /// Shorthand for an exceeded-limit error outside expression evaluation
    /// (for example XML parsing limits).
    pub fn limit(message: impl Into<String>) -> Self {
        Self::nimloth(NimlothCode::LimitExceeded, message)
    }

    /// An implementation-dependent limit exceeded during expression
    /// evaluation: `err:XPDY0130` (XPath 3.1 §2.3.5, introduced for this
    /// purpose). Carries the Nimloth limit error as its cause. Its category
    /// is [`ErrorCategory::Limit`], so that it is not taken for a failed
    /// cast or assertion.
    pub fn dynamic_limit(message: impl Into<String>) -> Self {
        let message = message.into();
        let mut error = Self::new("XPDY0130", message.clone()).with_cause(Self::limit(message));
        error.inner.category = ErrorCategory::Limit;
        error
    }

    /// Like [`Error::dynamic_limit`], for a limit of which the kind is known.
    pub fn dynamic_limit_of(kind: LimitKind, message: impl Into<String>) -> Self {
        let mut error = Self::dynamic_limit(message);
        error.inner.limit = Some(kind);
        error
    }

    /// Like [`Error::limit`], for a limit of which the kind is known.
    pub fn limit_of(kind: LimitKind, message: impl Into<String>) -> Self {
        let mut error = Self::limit(message);
        error.inner.limit = Some(kind);
        error
    }

    /// Which limit was exceeded; `None` unless the category is [`ErrorCategory::Limit`].
    ///
    /// The codes do not tell that: `err:XPDY0130` stands for all limits of an evaluation.
    ///
    /// ```
    /// use nimloth_xdm::{LimitKind, WorkBudget};
    ///
    /// let error = WorkBudget::new(10).spend(11).unwrap_err();
    /// assert!(error.is("XPDY0130"));
    /// assert_eq!(error.limit_kind(), Some(LimitKind::Steps));
    /// ```
    pub fn limit_kind(&self) -> Option<LimitKind> {
        if self.category() != ErrorCategory::Limit {
            return None;
        }
        let is_cancelled = self.code().is(Some(namespaces::NIMLOTH_ERR), NimlothCode::Cancelled.local_name());
        Some(self.inner.limit.unwrap_or(if is_cancelled { LimitKind::Cancelled } else { LimitKind::Other }))
    }

    /// An error with an arbitrary code, as raised by `fn:error`.
    pub fn custom(code: QName, message: impl Into<String>) -> Self {
        let category = if code.namespace() == Some(namespaces::ERR) {
            w3c_category(code.local_name())
        } else {
            ErrorCategory::Dynamic
        };
        Self::build(code, category, message.into())
    }

    fn build(code: QName, category: ErrorCategory, message: String) -> Self {
        Self {
            inner: Box::new(Inner {
                code,
                category,
                message,
                span: None,
                location: None,
                cause: None,
                source: None,
                value: None,
                origin: None,
                limit: None,
                is_global: false,
                in_module: false,
            }),
        }
    }

    /// The error code.
    pub fn code(&self) -> &QName {
        &self.inner.code
    }

    /// Whether this error has the W3C error code `local` (e.g. `"XPTY0004"`).
    pub fn is(&self, local: &str) -> bool {
        self.inner.code.is(Some(namespaces::ERR), local)
    }

    /// The error category.
    pub fn category(&self) -> ErrorCategory {
        self.inner.category
    }

    /// The human-readable message.
    pub fn message(&self) -> &str {
        &self.inner.message
    }

    /// The source span, if known.
    pub fn span(&self) -> Option<Span> {
        self.inner.span
    }

    /// The line/column location, if known.
    pub fn location(&self) -> Option<Location> {
        self.inner.location
    }

    /// The underlying cause, if any.
    pub fn cause(&self) -> Option<&Error> {
        self.inner.cause.as_ref()
    }

    /// Attaches an error of another library or of the host application, which
    /// comes out unchanged: [`Error::source_as`] and
    /// [`std::error::Error::source`] give it.
    ///
    /// ```
    /// use nimloth_xdm::Error;
    ///
    /// let failure = "x".parse::<u8>().unwrap_err();
    /// let error = Error::new("FOER0000", "no number").with_source(failure.clone());
    /// assert_eq!(error.source_as::<std::num::ParseIntError>(), Some(&failure));
    /// ```
    #[must_use]
    pub fn with_source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        self.inner.source = Some(Arc::new(source));
        self
    }

    /// The error that [`Error::with_source`] attached, if it has this type.
    pub fn source_as<E: std::error::Error + 'static>(&self) -> Option<&E> {
        self.inner.source.as_deref().and_then(|source| source.downcast_ref())
    }

    /// The error object: the third argument of `fn:error`.
    pub fn value(&self) -> Option<&crate::Sequence> {
        self.inner.value.as_ref()
    }

    /// Attaches an error object.
    #[must_use]
    pub fn with_value(mut self, value: crate::Sequence) -> Self {
        self.inner.value = Some(value);
        self
    }

    /// Attaches a span unless one is already present.
    #[must_use]
    pub fn with_span(mut self, span: Span) -> Self {
        if self.inner.span.is_none() {
            self.inner.span = Some(span);
        }
        self
    }

    /// Attaches a location unless one is already present.
    #[must_use]
    pub fn with_location(mut self, location: Location) -> Self {
        if self.inner.location.is_none() {
            self.inner.location = Some(location);
        }
        self
    }

    /// The place of the instruction that failed, if the error comes from a stylesheet. Then
    /// [`Error::location`] is relative to the expression. For a module of a query and for a document
    /// that was read from a file, it is the file, and the location is one in it.
    pub fn origin(&self) -> Option<&Origin> {
        self.inner.origin.as_deref().filter(|origin| **origin != Origin::default())
    }

    /// Says that the location is one in an expression that is no part of a stylesheet or query, unless there is a
    /// place: whoever calls a function of the expression has another one.
    #[doc(hidden)]
    #[must_use]
    pub fn elsewhere(self) -> Self {
        self.with_origin(&Arc::new(Origin::default()))
    }

    /// Says that the error arose in the value of a global variable of a stylesheet or query, where nothing
    /// that uses the variable can catch it.
    #[doc(hidden)]
    #[must_use]
    pub fn in_global(mut self) -> Self {
        self.inner.is_global = true;
        self
    }

    /// Takes back [`Error::in_global`] where the error leaves the stylesheet or query.
    #[doc(hidden)]
    #[must_use]
    pub fn out_of_global(mut self) -> Self {
        self.inner.is_global = false;
        self
    }

    #[doc(hidden)]
    pub fn is_global(&self) -> bool {
        self.inner.is_global
    }

    /// Attaches the place of an instruction unless one is already present.
    #[must_use]
    pub fn with_origin(mut self, origin: &Arc<Origin>) -> Self {
        if self.inner.origin.is_none() {
            self.inner.origin = Some(Arc::clone(origin));
        }
        self
    }

    /// Says that the place is one in this text, a module of a query with this URI, unless one is already present.
    #[doc(hidden)]
    #[must_use]
    pub fn in_module(self, text: &str, uri: Option<&Arc<str>>) -> Self {
        // A location that is there already is one in another text.
        if self.inner.origin.is_some() || self.inner.location.is_some() {
            return self;
        }
        let mut error = self.locate(text);
        // A directory is what a query without a file is relative to.
        if let (Some(uri), Some(location)) = (uri.filter(|uri| !uri.ends_with('/')), error.inner.location) {
            let line = u32::try_from(location.line).ok();
            error.inner.origin = Some(Arc::new(Origin { module: Some(Arc::clone(uri)), line, expression: None }));
            error.inner.in_module = true;
        }
        error
    }

    /// Says that the place is one in the document with this URI, unless it is known where it is.
    #[doc(hidden)]
    #[must_use]
    pub fn in_document(mut self, uri: &str) -> Self {
        if self.inner.origin.is_none() {
            let line = self.inner.location.and_then(|location| u32::try_from(location.line).ok());
            self.inner.origin = Some(Arc::new(Origin { module: Some(Arc::from(uri)), line, expression: None }));
            self.inner.in_module = line.is_some();
        }
        self
    }

    /// Computes the line/column location from the span and `source`.
    #[must_use]
    pub fn locate(self, source: &str) -> Self {
        match self.inner.span {
            Some(span) if self.inner.location.is_none() => {
                let location = span.location(source);
                self.with_location(location)
            }
            _ => self,
        }
    }

    /// Attaches an underlying cause.
    #[must_use]
    pub fn with_cause(mut self, cause: Error) -> Self {
        self.inner.cause = Some(cause);
        self
    }
}

fn w3c_category(code: &str) -> ErrorCategory {
    let prefix = code.get(..4).unwrap_or("");
    match prefix {
        "XPST" | "XQST" | "XTSE" => ErrorCategory::Static,
        "XPTY" | "XQTY" | "XTTE" => ErrorCategory::Type,
        _ => ErrorCategory::Dynamic,
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.inner.code.local_name(), self.inner.message)?;
        match (&self.inner.origin, self.inner.location) {
            (Some(origin), location) if origin.line.is_some() || origin.module.is_some() => {
                f.write_str(" (")?;
                if let Some(line) = origin.line {
                    write!(f, "line {line}")?;
                    // In a stylesheet the location is only that in the expression, and the line is that of the element.
                    if let Some(within) = location.filter(|_| self.inner.in_module) {
                        write!(f, ", column {}", within.column)?;
                    }
                }
                if let Some(module) = &origin.module {
                    write!(f, "{}{module}", if origin.line.is_some() { " of " } else { "in " })?;
                }
                f.write_str(")")?;
            }
            (_, Some(loc)) => write!(f, " (line {}, column {})", loc.line, loc.column)?,
            _ => {}
        }
        if let Some(cause) = &self.inner.cause {
            write!(f, "\n  caused by: {cause}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let source = self.inner.source.as_deref().map(|source| source as &(dyn std::error::Error + 'static));
        source.or(self.inner.cause.as_ref().map(|c| c as &(dyn std::error::Error + 'static)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        assert_eq!(Error::new("XPST0003", "x").category(), ErrorCategory::Static);
        assert_eq!(Error::new("XPTY0004", "x").category(), ErrorCategory::Type);
        assert_eq!(Error::new("FOAR0001", "x").category(), ErrorCategory::Dynamic);
        assert_eq!(Error::unsupported("x").category(), ErrorCategory::Unsupported);
        assert!(Error::new("XPST0003", "x").is("XPST0003"));
    }

    #[test]
    fn location() {
        let src = "1 +\n  $x";
        let e = Error::new("XPST0008", "undeclared").with_span(Span::new(6, 8)).locate(src);
        assert_eq!(e.location(), Some(Location { line: 2, column: 3 }));
        assert_eq!(e.to_string(), "[XPST0008] undeclared (line 2, column 3)");
    }
}
