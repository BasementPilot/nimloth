//! Resolution of lexical names to expanded QNames.

use nimloth_xdm::{Error, QName, Result, Span};

use super::Parser;
use crate::lexer::Tok;

/// Which default namespace applies to an unprefixed name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameKind {
    /// Element and type names: the default element/type namespace.
    Element,
    /// Function names: the default function namespace.
    Function,
    /// Attribute and variable names: no namespace.
    None,
}

impl Parser<'_> {
    pub(super) fn is_eqname(tok: &Tok) -> bool {
        matches!(tok, Tok::Name(_) | Tok::PrefixedName(..) | Tok::UriName(..))
    }

    /// Resolves a lexical name token.
    pub(super) fn resolve_name(&self, tok: &Tok, kind: NameKind, span: Span) -> Result<QName> {
        match tok {
            Tok::Name(local) => {
                let ns = match kind {
                    NameKind::Element => self.default_element_namespace(),
                    NameKind::Function => self.context.default_function_namespace(),
                    NameKind::None => None,
                };
                Ok(QName::new(ns, local))
            }
            Tok::PrefixedName(prefix, local) => {
                let ns = self.resolve_prefix(prefix, span)?;
                Ok(QName::with_prefix(Some(prefix), Some(&ns), local))
            }
            Tok::UriName(uri, local) => {
                if uri == nimloth_xdm::namespaces::XMLNS {
                    return Err(Error::new("XQST0070", "the xmlns namespace cannot be used in a name").with_span(span));
                }
                Ok(QName::new(Some(uri), local))
            }
            _ => Err(Error::new("XPST0003", "expected a name").with_span(span)),
        }
    }

    /// The default namespace for elements and types.
    pub(super) fn default_element_namespace(&self) -> Option<&str> {
        match self.declared.iter().rev().find(|(prefix, _)| prefix.is_none()) {
            Some((_, uri)) => Some(&**uri).filter(|u| !u.is_empty()),
            None => self.context.default_element_namespace(),
        }
    }

    pub(super) fn resolve_prefix(&self, prefix: &str, span: Span) -> Result<String> {
        let undeclared =
            || Error::new("XPST0081", format!("namespace prefix '{prefix}' is not declared")).with_span(span);
        if let Some((_, uri)) = self.declared.iter().rev().find(|(p, _)| p.as_deref() == Some(prefix)) {
            // In XML 1.1 an empty name undeclares the prefix.
            return if uri.is_empty() { Err(undeclared()) } else { Ok(uri.to_string()) };
        }
        if self.lenient > 0 && self.context.resolve_prefix(prefix).is_none() {
            return Ok("urn:nimloth:declared-later".to_owned());
        }
        self.context.resolve_prefix(prefix).map(str::to_owned).ok_or_else(undeclared)
    }

    /// Consumes and resolves an EQName.
    pub(super) fn eqname(&mut self, kind: NameKind) -> Result<QName> {
        if !Self::is_eqname(self.peek()) {
            return Err(self.unexpected("a name"));
        }
        let token = self.advance();
        self.resolve_name(&token.tok, kind, token.span)
    }
}
