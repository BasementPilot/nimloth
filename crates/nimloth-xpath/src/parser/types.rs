//! Sequence types, single types and kind tests (XPath 3.1 §2.5.4, §3.3.2.2).

use std::sync::Arc;

use nimloth_xdm::chars::{collapse_whitespace, is_ncname};
use nimloth_xdm::types::{FunctionTest, ItemType, KindTest, NodeNameTest, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, Error, QName, Result, SchemaType, Span, namespaces};

use super::Parser;
use super::names::NameKind;
use crate::ast::CastTarget;
use crate::lexer::{Sym, Tok};

impl Parser<'_> {
    /// `SequenceType ::= ("empty-sequence" "(" ")") | (ItemType OccurrenceIndicator?)`
    #[inline(never)]
    pub(super) fn sequence_type(&mut self) -> Result<SequenceType> {
        if self.at_keyword("empty-sequence") && matches!(self.peek_at(1), Tok::Sym(Sym::LParen)) {
            self.advance();
            self.advance();
            self.expect_sym(Sym::RParen)?;
            return Ok(SequenceType::EMPTY);
        }
        let item = self.item_type()?;
        let occurrence = if self.eat_sym(Sym::Question) {
            Occurrence::Optional
        } else if self.eat_sym(Sym::Star) {
            Occurrence::ZeroOrMore
        } else if self.eat_sym(Sym::Plus) {
            Occurrence::OneOrMore
        } else {
            Occurrence::One
        };
        Ok(SequenceType::new(item, occurrence))
    }

    #[inline(never)]
    pub(super) fn item_type(&mut self) -> Result<ItemType> {
        let span = self.span();
        if self.at_sym(Sym::Percent) {
            // Assertions on annotations: none of them has a meaning here.
            self.annotations()?;
            if !self.at_keyword("function") {
                return Err(self.unexpected("a function test"));
            }
        }
        if self.eat_sym(Sym::LParen) {
            let inner = self.item_type()?;
            self.expect_sym(Sym::RParen)?;
            return Ok(inner);
        }
        if let Tok::Name(n) = self.peek().clone() {
            if matches!(self.peek_at(1), Tok::Sym(Sym::LParen)) {
                match n.as_str() {
                    "item" => {
                        self.advance();
                        self.advance();
                        self.expect_sym(Sym::RParen)?;
                        return Ok(ItemType::AnyItem);
                    }
                    "function" | "map" | "array" => return self.function_type(&n),
                    k if super::path::KIND_TEST_NAMES.contains(&k) => return Ok(ItemType::Kind(self.kind_test()?)),
                    other => {
                        return Err(
                            Error::new("XPST0003", format!("'{other}(' does not start an item type")).with_span(span)
                        );
                    }
                }
            }
        }
        let name = self.eqname(NameKind::Element)?;
        self.atomic_item_type(&name, self.last_span())
    }

    /// An `AtomicOrUnionType`: a built-in or user-defined generalized
    /// atomic type.
    fn atomic_item_type(&self, name: &QName, span: Span) -> Result<ItemType> {
        if name.namespace() == Some(namespaces::XS) {
            match name.local_name() {
                "NOTATION" => return Ok(ItemType::Atomic(AtomicType::Notation)),
                "numeric" => return Ok(ItemType::Numeric),
                "error" => return Ok(ItemType::NoValue(name.clone())),
                _ => {}
            }
        }
        match self.context.schema_type(name) {
            Some(t) if name.namespace() != Some(namespaces::XS) => {
                if t.is_generalized_atomic() {
                    Ok(ItemType::Schema(t))
                } else {
                    let message = format!("{name} is not an atomic type or pure union type");
                    Err(Error::new("XPST0051", message).with_span(span))
                }
            }
            _ => match atomic_type(name, span) {
                // The namespaces are not known yet.
                Err(_) if self.lenient > 0 => Ok(ItemType::AnyItem),
                ty => Ok(ItemType::Atomic(ty?)),
            },
        }
    }

    /// `FunctionTest`, `MapTest` and `ArrayTest` (§2.5.5.7–9).
    #[inline(never)]
    fn function_type(&mut self, keyword: &str) -> Result<ItemType> {
        self.advance();
        self.expect_sym(Sym::LParen)?;
        if self.eat_sym(Sym::Star) {
            self.expect_sym(Sym::RParen)?;
            return Ok(match keyword {
                "function" => ItemType::AnyFunction,
                "map" => ItemType::AnyMap,
                _ => ItemType::AnyArray,
            });
        }
        match keyword {
            "function" => {
                let mut params = Vec::new();
                if !self.at_sym(Sym::RParen) {
                    loop {
                        params.push(self.sequence_type()?);
                        if !self.eat_sym(Sym::Comma) {
                            break;
                        }
                    }
                }
                self.expect_sym(Sym::RParen)?;
                self.expect_keyword("as")?;
                let result = self.sequence_type()?;
                Ok(ItemType::TypedFunction(Box::new(FunctionTest { params, result })))
            }
            "map" => {
                let span = self.span();
                let name = self.eqname(NameKind::Element)?;
                let key = self.atomic_item_type(&name, span)?;
                self.expect_sym(Sym::Comma)?;
                let value = self.sequence_type()?;
                self.expect_sym(Sym::RParen)?;
                Ok(ItemType::TypedMap(Box::new((key, value))))
            }
            _ => {
                let member = self.sequence_type()?;
                self.expect_sym(Sym::RParen)?;
                Ok(ItemType::TypedArray(Box::new(member)))
            }
        }
    }

    /// `SingleType ::= SimpleTypeName "?"?`
    #[inline(never)]
    pub(super) fn single_type(&mut self) -> Result<(CastTarget, bool)> {
        let span = self.span();
        let name = self.eqname(NameKind::Element)?;
        if self.at_sym(Sym::LParen) {
            return Err(self.unexpected("the name of a simple type"));
        }
        let abstract_type = name.namespace() == Some(namespaces::XS)
            && matches!(name.local_name(), "anyAtomicType" | "NOTATION" | "anySimpleType");
        if abstract_type {
            return Err(Error::new("XPST0080", format!("cannot cast to {name}")).with_span(span));
        }
        let target = if name.is(Some(namespaces::XS), "numeric") {
            CastTarget::Numeric
        } else if name.is(Some(namespaces::XS), "error") {
            CastTarget::Error
        } else if let Some(item) = list_item_type(&name) {
            CastTarget::List(item)
        } else if let Some(t) = self.context.schema_type(&name).filter(|_| name.namespace() != Some(namespaces::XS)) {
            if !t.is_simple() {
                return Err(Error::new("XQST0052", format!("{name} is not a simple type")).with_span(span));
            }
            CastTarget::Schema(t)
        } else if self.lenient > 0 {
            CastTarget::Atomic(atomic_type(&name, span).unwrap_or(AtomicType::String))
        } else {
            let ty = atomic_type(&name, span).map_err(|e| {
                if e.is("XPST0051") { Error::new("XQST0052", e.message().to_owned()).with_span(span) } else { e }
            })?;
            CastTarget::Atomic(ty)
        };
        let optional = self.eat_sym(Sym::Question);
        Ok((target, optional))
    }

    /// Parses a kind test, the current token being its keyword.
    #[inline(never)]
    pub(super) fn kind_test(&mut self) -> Result<KindTest> {
        let span = self.span();
        let Tok::Name(keyword) = self.advance().tok else {
            return Err(Error::new("XPST0003", "expected a kind test").with_span(span));
        };
        self.expect_sym(Sym::LParen)?;
        let test = match keyword.as_str() {
            "node" => KindTest::AnyNode,
            "text" => KindTest::Text,
            "comment" => KindTest::Comment,
            "namespace-node" => KindTest::NamespaceNode,
            "processing-instruction" => self.pi_test()?,
            "document-node" => {
                if self.at_sym(Sym::RParen) {
                    KindTest::Document(None)
                } else {
                    let inner = match self.peek() {
                        Tok::Name(n) if n == "element" || n == "schema-element" => self.kind_test()?,
                        _ => return Err(self.unexpected("element() or schema-element()")),
                    };
                    KindTest::Document(Some(Box::new(inner)))
                }
            }
            "element" => KindTest::Element(self.name_type_test(NameKind::Element, true)?),
            "attribute" => KindTest::Attribute(self.name_type_test(NameKind::None, false)?),
            "schema-element" | "schema-attribute" => {
                let kind = if keyword == "schema-element" { NameKind::Element } else { NameKind::None };
                let name = self.eqname(kind)?;
                let schema = self.context.schema();
                let test = if keyword == "schema-element" {
                    schema.and_then(|s| s.element_declaration(&name)).map(KindTest::SchemaElement)
                } else {
                    schema.and_then(|s| s.attribute_declaration(&name)).map(KindTest::SchemaAttribute)
                };
                test.or((self.lenient > 0).then_some(KindTest::AnyNode)).ok_or_else(|| {
                    let message = format!("{name} is not declared in the in-scope schema definitions");
                    Error::new("XPST0008", message).with_span(span)
                })?
            }
            _ => return Err(Error::new("XPST0003", format!("unknown kind test '{keyword}'")).with_span(span)),
        };
        self.expect_sym(Sym::RParen)?;
        Ok(test)
    }

    #[inline(never)]
    fn pi_test(&mut self) -> Result<KindTest> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Name(n) => {
                self.advance();
                Ok(KindTest::ProcessingInstruction(Some(Arc::from(n))))
            }
            Tok::String(s) => {
                self.advance();
                let target = collapse_whitespace(&s);
                if !is_ncname(&target) {
                    return Err(Error::new("XPTY0004", format!("'{s}' is not a valid processing-instruction target"))
                        .with_span(span));
                }
                Ok(KindTest::ProcessingInstruction(Some(Arc::from(target))))
            }
            _ => Ok(KindTest::ProcessingInstruction(None)),
        }
    }

    /// The contents of `element(...)` / `attribute(...)`.
    #[inline(never)]
    fn name_type_test(&mut self, name_kind: NameKind, allow_nillable: bool) -> Result<NodeNameTest> {
        let mut test = NodeNameTest { name: None, type_name: None, ty: None, nillable: false };
        if self.at_sym(Sym::RParen) {
            return Ok(test);
        }
        if !self.eat_sym(Sym::Star) {
            test.name = Some(self.eqname(name_kind)?);
        }
        if self.eat_sym(Sym::Comma) {
            let span = self.span();
            let type_name = self.eqname(NameKind::Element)?;
            let found = self.context.schema_type(&type_name);
            let Some(ty) = found.or_else(|| SchemaType::builtin("anyType").filter(|_| self.lenient > 0)) else {
                return Err(Error::new("XPST0008", format!("unknown type {type_name}")).with_span(span));
            };
            test.ty = (type_name.namespace() != Some(namespaces::XS)).then_some(ty);
            test.type_name = Some(type_name);
            if allow_nillable && self.eat_sym(Sym::Question) {
                test.nillable = true;
            }
        }
        Ok(test)
    }
}

/// The item type of a built-in list type name.
pub(crate) fn list_item_type(name: &QName) -> Option<AtomicType> {
    if name.namespace() != Some(namespaces::XS) {
        return None;
    }
    match name.local_name() {
        "NMTOKENS" => Some(AtomicType::NmToken),
        "IDREFS" => Some(AtomicType::IdRef),
        "ENTITIES" => Some(AtomicType::Entity),
        _ => None,
    }
}

/// Resolves an atomic type name.
fn atomic_type(name: &QName, span: Span) -> Result<AtomicType> {
    if let Some(t) = AtomicType::from_qname(name) {
        return Ok(t);
    }
    if list_item_type(name).is_some() {
        return Err(Error::new("XPST0051", format!("{name} is a list type, not an atomic type")).with_span(span));
    }
    if AtomicType::is_known_unsupported(name) {
        return Err(Error::unsupported(format!("the type {name} is not supported yet")).with_span(span));
    }
    Err(Error::new("XPST0051", format!("{name} is not a known atomic type")).with_span(span))
}
