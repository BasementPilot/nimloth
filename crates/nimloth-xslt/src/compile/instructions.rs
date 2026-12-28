//! Compiling sequence constructors (§5.7) and instructions.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::node::construct::Offered;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Error, Origin, QName, Result, namespaces};

use super::check::check;
use super::declarations::name_test;
use super::{Call, Compiler, Unit, packages};
use crate::ir::*;
use crate::syntax::STANDARD;
use crate::tree::{Child, Elem, Scope, XSL};

/// Attributes of literal result elements that are in the namespace of XSLT
/// and not standard attributes.
const LITERAL: [&str; 4] = ["inherit-namespaces", "type", "use-attribute-sets", "validation"];

impl Compiler<'_, '_> {
    /// Compiles the content of `elem` after the first `skip` elements.
    pub(super) fn constructor(&mut self, elem: &Elem, unit: &mut Unit, skip: usize) -> Result<Body> {
        if self.shared.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the stylesheet is nested too deeply"));
        }
        let locals = unit.locals.len();
        let tail = std::mem::take(&mut unit.tail);
        let children = elem.children.get(skip..).unwrap_or_default();
        let last = children.iter().rposition(|c| !matches!(c, Child::Elem(e) if e.is("fallback")));
        let mut parts = Vec::with_capacity(children.len());
        let mut conditional = false;
        let mut ended = false;
        for (i, child) in children.iter().enumerate() {
            let part = match child {
                Child::Text(text) => Conditional::Always(vec![self.text(elem, unit, text)?]),
                Child::Elem(child) => {
                    match child.xsl() {
                        Some("fallback") => {
                            check(child)?;
                            continue;
                        }
                        Some(name @ ("on-empty" | "on-non-empty")) => {
                            check(child)?;
                            if ended {
                                return Err(child.error("XTSE0010", "is not permitted after xsl:on-empty"));
                            }
                            conditional = true;
                            unit.tail = false;
                            let content = self.content(child, unit, "XTSE3185")?;
                            if name == "on-empty" {
                                ended = true;
                                parts.push(Conditional::OnEmpty(content));
                            } else {
                                parts.push(Conditional::OnNonEmpty(content));
                            }
                            continue;
                        }
                        _ => {}
                    }
                    unit.tail = tail && Some(i) == last;
                    let place = Instr::At(self.origin(child));
                    let before = unit.locals.len();
                    match self.instruction(child, unit) {
                        Ok(instruction) => Conditional::Always(vec![place, instruction]),
                        Err(e) => {
                            self.tolerate(e)?;
                            unit.locals.truncate(before);
                            // What uses the variable is not wrong.
                            let name = child.attr("name").filter(|_| child.is("variable"));
                            if let Some(name) = name.and_then(|name| child.qname(name).ok()) {
                                unit.declare(name);
                            }
                            continue;
                        }
                    }
                }
            };
            if ended {
                return Err(elem.error("XTSE0010", "xsl:on-empty must be the last instruction"));
            }
            parts.push(part);
        }
        unit.tail = tail;
        unit.locals.truncate(locals);
        if conditional {
            return Ok(vec![Instr::Conditional(parts)]);
        }
        Ok(parts
            .into_iter()
            .flat_map(|p| match p {
                Conditional::Always(instructions) => instructions,
                _ => Vec::new(),
            })
            .collect())
    }

    /// Where an element is, for messages.
    pub(super) fn origin(&self, elem: &Elem) -> Arc<Origin> {
        let origin = elem.origin();
        Arc::new(match origin.module {
            Some(_) => origin,
            None => Origin { module: self.base(elem), ..origin },
        })
    }

    /// A text node, which is a template if `expand-text` says so (§5.6.2).
    fn text(&mut self, elem: &Elem, unit: &Unit, text: &str) -> Result<Instr> {
        if !elem.scope.expand_text || crate::avt::is_fixed(text) {
            return Ok(Instr::Text(Arc::from(text)));
        }
        // The rules of XPath 1.0 never apply to them (§3.9.1).
        let current = elem.scope.is_backwards().then(|| Elem {
            name: elem.name.clone(),
            attributes: Vec::new(),
            children: Vec::new(),
            scope: Rc::new(Scope { version: 200, ..elem.scope.copy() }),
            node: elem.node.clone(),
        });
        Ok(match self.avt(current.as_ref().unwrap_or(elem), unit, text)? {
            Avt::Fixed(text) => Instr::Text(text),
            template => Instr::TextTemplate(Box::new(template)),
        })
    }

    /// The attribute `select` or the content, but not both.
    fn content(&mut self, elem: &Elem, unit: &mut Unit, code: &str) -> Result<Content> {
        match elem.attr("select") {
            Some(_) if elem.children.iter().any(|c| !matches!(c, Child::Elem(e) if e.is("fallback"))) => {
                Err(elem.error(code, "there is both content and the attribute 'select'"))
            }
            Some(source) => Ok(Content::Select(self.expression(elem, unit, source)?)),
            None => Ok(Content::Body(self.constructor(elem, unit, 0)?)),
        }
    }

    /// Follows `disable-output-escaping`, or ignores it, which §26.2 permits.
    fn unescaped(&mut self, elem: &Elem, text: Instr) -> Instr {
        if elem.flag("disable-output-escaping") != Some(true) {
            return text;
        }
        if self.shared.unescaped_output {
            return Instr::Unescaped(Box::new(text));
        }
        let message = "disable-output-escaping has no effect";
        self.shared.warnings.push(elem.error("XTSE0020", message).message().to_owned());
        text
    }

    /// The value of a variable or parameter (§9.3).
    pub(super) fn value(&mut self, elem: &Elem, unit: &mut Unit, code: &'static str) -> Result<Value> {
        unit.tail = false;
        let ty = self.sequence_type(elem)?;
        let iterate = unit.iterate.take();
        let content = self.content(elem, unit, "XTSE0620")?;
        unit.iterate = iterate;
        let (content, tree) = match content {
            Content::Body(_) if elem.children.is_empty() => {
                let empty = if ty.is_some() { Vec::new() } else { vec![Instr::EmptyString] };
                (Content::Body(empty), false)
            }
            Content::Body(body) => (Content::Body(body), ty.is_none()),
            select => (select, false),
        };
        Ok(Value { content, ty, tree, base: self.base(elem), code })
    }

    /// `xsl:param` of a template or of `xsl:iterate`.
    pub(super) fn param(&mut self, elem: &Elem, unit: &mut Unit, template: bool) -> Result<Param> {
        check(elem)?;
        if elem.attr("static").is_some() {
            return Err(elem.error("XTSE0020", "only global parameters are static"));
        }
        let name = self.declared_name(elem, elem.required("name")?)?;
        let required = elem.flag("required") == Some(true);
        let tunnel = elem.flag("tunnel") == Some(true);
        let has_default = elem.attr("select").is_some() || !elem.children.is_empty();
        if required && has_default {
            return Err(elem.error("XTSE0010", "a required parameter has no default value"));
        }
        if !template && (required || tunnel) {
            return Err(elem.error("XTSE0020", "parameters of xsl:iterate are not required and no tunnel parameters"));
        }
        let value = self.value(elem, unit, "XTTE0590")?;
        // Without a default value that has the type, there must be one.
        let implicit = !has_default && !self.parses_empty(value.ty.as_ref());
        if implicit && !template {
            return Err(elem.error("XTSE3520", "the parameter has a type that does not permit its default value"));
        }
        let ty = value.ty.clone();
        let slot = unit.declare(name.clone());
        let place = self.origin(elem);
        Ok(Param { name, slot, ty, required: required || implicit, explicit: required, tunnel, value, place })
    }

    /// Whether a type permits the empty sequence.
    fn parses_empty(&self, ty: Option<&SequenceType>) -> bool {
        ty.is_none_or(|t| t.item.is_none() || t.occurrence.allows(0))
    }

    /// The `xsl:with-param` children.
    fn with_params(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Vec<WithParam>> {
        let mut out: Vec<WithParam> = Vec::new();
        for child in elem.elements().filter(|c| c.is("with-param")) {
            check(child)?;
            let name = child.qname(child.required("name")?)?;
            if out.iter().any(|p| p.name == name) {
                return Err(child.error("XTSE0670", format!("${} is given twice", name.lexical())));
            }
            let tunnel = child.flag("tunnel") == Some(true);
            if tunnel && matches!(elem.xsl(), Some("next-iteration" | "evaluate")) {
                return Err(child.error("XTSE0020", "only templates have tunnel parameters"));
            }
            let value = self.value(child, unit, "XTTE0590")?;
            out.push(WithParam { name, value, tunnel });
        }
        Ok(out)
    }

    /// The `xsl:sort` children, which are the first ones.
    fn sorts(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Vec<SortKey>> {
        let mut out: Vec<SortKey> = Vec::new();
        for child in elem.elements().filter(|c| c.is("sort")) {
            check(child)?;
            if !out.is_empty() && child.attr("stable").is_some() {
                return Err(child.error("XTSE1017", "'stable' is only permitted on the first xsl:sort"));
            }
            out.push(self.sort_key(child, unit, "XTSE1015")?);
        }
        Ok(out)
    }

    fn sort_key(&mut self, elem: &Elem, unit: &mut Unit, code: &str) -> Result<SortKey> {
        unit.tail = false;
        let content = match self.content(elem, unit, code)? {
            // The default is the context item.
            Content::Body(_) if elem.children.is_empty() => Content::Select(self.expression(elem, unit, ".")?),
            other => other,
        };
        if let Some(Avt::Fixed(ty)) = &self.optional_avt(elem, unit, "data-type")? {
            let known = matches!(ty.trim_matches(is_xml_whitespace), "text" | "number");
            if !known && !ty.contains(':') && !ty.contains('{') {
                return Err(elem.error("XTSE0020", format!("'{ty}' is not a data type")));
            }
        }
        Ok(SortKey {
            content,
            lang: self.optional_avt(elem, unit, "lang")?,
            order: self.optional_avt(elem, unit, "order")?,
            collation: self.optional_avt(elem, unit, "collation")?,
            case_order: self.optional_avt(elem, unit, "case-order")?,
            data_type: self.optional_avt(elem, unit, "data-type")?,
            stable: self.optional_avt(elem, unit, "stable")?,
            compatible: elem.scope.is_backwards(),
            default_collation: elem.scope.collation.clone(),
            base: self.base(elem),
        })
    }

    fn computed_name(&mut self, elem: &Elem, unit: &Unit) -> Result<ComputedName> {
        Ok(ComputedName {
            name: self.avt(elem, unit, elem.required("name")?)?,
            namespace: self.optional_avt(elem, unit, "namespace")?,
            namespaces: Arc::clone(&elem.scope.namespaces),
        })
    }

    /// The content of an instruction that is not implemented here: its
    /// `xsl:fallback` children (§3.10, §24.2.3). Extension instructions need
    /// none until they are evaluated.
    fn fallback(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let mut body = Vec::new();
        let mut found = false;
        for child in elem.elements().filter(|c| c.is("fallback")) {
            found = true;
            unit.tail = false;
            body.extend(self.constructor(child, unit, 0)?);
        }
        if found {
            return Ok(Instr::Block(body));
        }
        Ok(Instr::Failure(elem.error("XTDE1450", "the instruction is not known")))
    }

    /// Compiles one instruction or literal result element.
    fn instruction(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        self.shared.budget.spend(1)?;
        let Some(name) = elem.xsl() else {
            if elem.name.namespace().is_some_and(|n| elem.scope.extensions.contains(n)) {
                return self.fallback(elem, unit);
            }
            return self.literal(elem, unit);
        };
        let known = crate::syntax::find(name);
        if !known.is_some_and(crate::syntax::Syntax::is_instruction)
            && elem.scope.is_forwards()
            && elem.elements().any(|c| c.is("fallback"))
        {
            return self.fallback(elem, unit);
        }
        // Without a fallback it is a static error also with forwards-compatible
        // behaviour (§3.10).
        if !known.is_some_and(crate::syntax::Syntax::is_instruction) {
            return Err(elem.error("XTSE0010", "is not an instruction"));
        }
        check(elem)?;
        self.known_instruction(name, elem, unit)
    }

    fn known_instruction(&mut self, name: &str, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        // Only these keep the tail position of `xsl:iterate`.
        if !matches!(name, "if" | "choose" | "try" | "break" | "next-iteration") {
            unit.tail = false;
        }
        match name {
            "if" => {
                let test = self.required(elem, unit, "test")?;
                let body = self.constructor(elem, unit, 0)?;
                Ok(Instr::Choose(vec![(Some(test), body)]))
            }
            "choose" => self.choose(elem, unit),
            "value-of" => {
                let content = match elem.attr("select") {
                    Some(_) if !elem.children.is_empty() => {
                        return Err(elem.error("XTSE0870", "there is both content and the attribute 'select'"));
                    }
                    _ => self.content(elem, unit, "XTSE0870")?,
                };
                let separator = self.optional_avt(elem, unit, "separator")?;
                let first = elem.scope.is_backwards() && separator.is_none();
                Ok(self.unescaped(elem, Instr::ValueOf(Box::new(ValueOf { content, separator, first }))))
            }
            "text" => {
                let text: String = elem
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        Child::Text(t) => Some(t.as_str()),
                        Child::Elem(_) => None,
                    })
                    .collect();
                let text = self.text(elem, unit, &text)?;
                Ok(self.unescaped(elem, text))
            }
            "sequence" => match self.content(elem, unit, "XTSE3185")? {
                Content::Select(select) => Ok(Instr::Sequence(select)),
                Content::Body(body) => Ok(Instr::Block(body)),
            },
            "variable" => self.variable_instruction(elem, unit),
            "element" => {
                let element = Element {
                    name: self.computed_name(elem, unit)?,
                    sets: self.sets(elem, elem.attr("use-attribute-sets"))?,
                    body: self.constructor(elem, unit, 0)?,
                    inherit: elem.flag("inherit-namespaces") != Some(false),
                    validate: self.validate(elem, Validation::Strip)?,
                    base: self.base(elem),
                };
                Ok(Instr::Element(Box::new(element)))
            }
            "attribute" => {
                let attribute = Attribute {
                    name: self.computed_name(elem, unit)?,
                    content: self.content(elem, unit, "XTSE0840")?,
                    separator: self.optional_avt(elem, unit, "separator")?,
                    validate: self.validate(elem, Validation::Strip)?,
                    compatible: elem.scope.is_backwards(),
                };
                Ok(Instr::Attribute(Box::new(attribute)))
            }
            "namespace" => {
                if elem.attr("select").is_none() && elem.children.is_empty() {
                    return Err(elem.error("XTSE0910", "there is neither content nor the attribute 'select'"));
                }
                let name = self.avt(elem, unit, elem.required("name")?)?;
                Ok(Instr::Namespace(Box::new((name, self.content(elem, unit, "XTSE0910")?))))
            }
            "comment" => Ok(Instr::Comment(Box::new(self.content(elem, unit, "XTSE0940")?))),
            "processing-instruction" => {
                let name = self.avt(elem, unit, elem.required("name")?)?;
                let content = self.content(elem, unit, "XTSE0880")?;
                Ok(Instr::ProcessingInstruction(Box::new((name, content, self.base(elem)))))
            }
            "document" => {
                let validate = self.validate(elem, Validation::Strip)?;
                let body = self.constructor(elem, unit, 0)?;
                Ok(Instr::Document(Box::new((body, validate, self.base(elem)))))
            }
            "copy" => {
                let copy = Copy {
                    select: self.optional(elem, unit, "select")?,
                    namespaces: elem.flag("copy-namespaces") != Some(false),
                    inherit: elem.flag("inherit-namespaces") != Some(false),
                    sets: self.sets(elem, elem.attr("use-attribute-sets"))?,
                    body: self.constructor(elem, unit, 0)?,
                    validate: self.validate(elem, Validation::Strip)?,
                    base: self.base(elem),
                };
                Ok(Instr::Copy(Box::new(copy)))
            }
            "copy-of" => {
                let copy = CopyOf {
                    select: self.required(elem, unit, "select")?,
                    namespaces: elem.flag("copy-namespaces") != Some(false),
                    accumulators: elem.flag("copy-accumulators") == Some(true),
                    validate: self.validate(elem, Validation::Strip)?,
                    base: self.base(elem),
                };
                Ok(Instr::CopyOf(Box::new(copy)))
            }
            "apply-templates" => {
                let mode = match elem.attr("mode").map(|m| m.trim_matches(is_xml_whitespace)) {
                    Some("#current") => ModeRef::Current(self.index),
                    Some("#unnamed") => ModeRef::Named(self.mode(elem, None)?),
                    None | Some("#default") => ModeRef::Named(self.mode(elem, elem.scope.default_mode.clone())?),
                    Some(name) => ModeRef::Named(self.mode(elem, Some(elem.mode_name(name, "XTSE0020")?))?),
                };
                let apply = ApplyTemplates {
                    select: self.optional(elem, unit, "select")?,
                    mode,
                    sort: self.sorts(elem, unit)?,
                    params: self.with_params(elem, unit)?,
                    streamable: unit.streamable,
                };
                Ok(Instr::ApplyTemplates(Box::new(apply)))
            }
            "apply-imports" => {
                if unit.overriding {
                    return Err(elem.error("XTSE3460", "is not permitted in xsl:override"));
                }
                self.shared.size.in_calls = true;
                Ok(Instr::ApplyImports(Box::new((self.with_params(elem, unit)?, unit.streamable))))
            }
            "next-match" => {
                self.shared.size.in_calls = true;
                Ok(Instr::NextMatch(Box::new((self.with_params(elem, unit)?, unit.streamable))))
            }
            "call-template" => self.call_template(elem, unit),
            "for-each" => {
                let sort = self.sorts(elem, unit)?;
                let select = self.required(elem, unit, "select")?;
                let (body, size) = self.focused(|c| c.constructor(elem, unit, sort.len()))?;
                let each = ForEach { select, body, size, sort };
                Ok(Instr::ForEach(Box::new(each)))
            }
            "for-each-group" => self.for_each_group(elem, unit),
            "perform-sort" => {
                let sort = self.sorts(elem, unit)?;
                if sort.is_empty() {
                    return Err(elem.error("XTSE0010", "there is no xsl:sort"));
                }
                let content = match elem.attr("select") {
                    Some(_)
                        if elem
                            .children
                            .iter()
                            .skip(sort.len())
                            .any(|c| !matches!(c, Child::Elem(e) if e.is("fallback"))) =>
                    {
                        return Err(elem.error("XTSE1040", "there is both content and the attribute 'select'"));
                    }
                    Some(source) => Content::Select(self.expression(elem, unit, source)?),
                    None => Content::Body(self.constructor(elem, unit, sort.len())?),
                };
                Ok(Instr::PerformSort(Box::new((content, sort))))
            }
            "number" => self.number(elem, unit),
            _ => self.other(name, elem, unit),
        }
    }

    fn other(&mut self, name: &str, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        match name {
            "iterate" => self.iterate(elem, unit),
            "break" => {
                if !unit.tail || unit.iterate.is_none() {
                    let code = if unit.iterate.is_none() && !unit.tail { "XTSE0010" } else { "XTSE3120" };
                    return Err(elem.error(code, "must be the last instruction in xsl:iterate"));
                }
                unit.tail = false;
                Ok(Instr::Break(Box::new(self.content(elem, unit, "XTSE3125")?)))
            }
            "next-iteration" => {
                let Some(known) = unit.iterate.clone().filter(|_| unit.tail) else {
                    let code = if unit.iterate.is_none() && !unit.tail { "XTSE0010" } else { "XTSE3120" };
                    return Err(elem.error(code, "must be the last instruction in xsl:iterate"));
                };
                let params = self.with_params(elem, unit)?;
                if let Some(param) = params.iter().find(|p| !known.contains(&p.name)) {
                    let message = format!("xsl:iterate has no parameter ${}", param.name.lexical());
                    return Err(elem.error("XTSE3130", message));
                }
                Ok(Instr::NextIteration(params))
            }
            "analyze-string" => {
                fallbacks_last(elem)?;
                self.analyze_string(elem, unit)
            }
            "message" => Ok(Instr::Message(Box::new(self.message(elem, unit)?))),
            "assert" => {
                let test = self.required(elem, unit, "test")?;
                let message = self.message(elem, unit)?;
                Ok(Instr::Assert(Box::new(Assert { test, message })))
            }
            "result-document" => self.result_document(elem, unit),
            "try" => self.try_catch(elem, unit),
            "evaluate" => self.evaluate(elem, unit),
            "source-document" => {
                let accumulators = self.accumulator_list(elem, elem.attr("use-accumulators").unwrap_or_default())?;
                let streamable = unit.streamable;
                unit.streamable |= elem.flag("streamable") == Some(true);
                let body = self.constructor(elem, unit, 0);
                unit.streamable = streamable;
                let streamable = elem.flag("streamable") == Some(true);
                self.shared.program.streams |= streamable;
                let source = SourceDocument {
                    streamable,
                    href: self.avt(elem, unit, elem.required("href")?)?,
                    validate: self.validate(elem, Validation::Strip)?,
                    accumulators,
                    body: body?,
                    base: self.base(elem),
                    package: self.index,
                };
                Ok(Instr::SourceDocument(Box::new(source)))
            }
            "merge" => self.merge(elem, unit),
            "map" => Ok(Instr::Map(self.constructor(elem, unit, 0)?)),
            "map-entry" => {
                let key = self.required(elem, unit, "key")?;
                Ok(Instr::MapEntry(Box::new((key, self.content(elem, unit, "XTSE3280")?))))
            }
            "where-populated" => Ok(Instr::WherePopulated(self.constructor(elem, unit, 0)?)),
            "fork" => {
                // Without streaming, the branches follow each other.
                let groups = elem.elements().filter(|c| c.is("for-each-group")).count();
                let sequences = elem.elements().filter(|c| c.is("sequence")).count();
                if groups > 1 || groups == 1 && sequences > 0 {
                    return Err(elem.error("XTSE0010", "there can only be one xsl:for-each-group"));
                }
                Ok(Instr::Fork(self.constructor(elem, unit, 0)?))
            }
            _ => Err(elem.error("XTSE0010", "is not permitted here")),
        }
    }

    fn variable_instruction(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        for name in ["visibility", "static"] {
            if elem.attr(name).is_some() && !(name == "static" && elem.flag("static") == Some(false)) {
                return Err(elem.error("XTSE0020", format!("'{name}' is not permitted on a local variable")));
            }
        }
        let name = self.declared_name(elem, elem.required("name")?)?;
        let value = self.value(elem, unit, "XTTE0570")?;
        let slot = unit.declare(name);
        let used = unit.locals.last().map(|(.., used)| Arc::clone(used)).unwrap_or_default();
        Ok(Instr::Variable(Box::new((slot, value, used))))
    }

    fn choose(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let tail = unit.tail;
        let mut branches = Vec::new();
        let mut otherwise = false;
        for child in elem.elements() {
            check(child)?;
            if otherwise {
                return Err(child.error("XTSE0010", "is not permitted after xsl:otherwise"));
            }
            let test = if child.is("when") {
                Some(self.required(child, unit, "test")?)
            } else {
                otherwise = true;
                None
            };
            unit.tail = tail;
            branches.push((test, self.constructor(child, unit, 0)?));
        }
        if !branches.iter().any(|(test, _)| test.is_some()) {
            return Err(elem.error("XTSE0010", "there is no xsl:when"));
        }
        Ok(Instr::Choose(branches))
    }

    /// Compiles what has a focus of its own, and returns who may ask for its
    /// size.
    fn focused<T>(&mut self, compile: impl FnOnce(&mut Self) -> Result<T>) -> Result<(T, SizeUse)> {
        let outer = std::mem::take(&mut self.shared.size);
        let result = compile(self);
        let size = std::mem::replace(&mut self.shared.size, outer);
        Ok((result?, size))
    }

    fn call_template(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let name = elem.qname(elem.required("name")?)?;
        let params = self.with_params(elem, unit)?;
        let symbol = if name.is(Some(XSL), "original") {
            self.original_symbol(elem, packages::TEMPLATE)?
        } else {
            self.package.templates.get(&name).filter(|(_, v)| *v != Visibility::Hidden).map(|(s, _)| *s)
        };
        self.shared.size.in_calls = true;
        let symbol =
            symbol.ok_or_else(|| elem.error("XTSE0650", format!("there is no template '{}'", name.lexical())))?;
        self.calls.push(Call {
            symbol,
            params: params.iter().filter(|p| !p.tunnel).map(|p| p.name.clone()).collect(),
            compatible: elem.scope.is_backwards(),
            name,
            origin: self.origin(elem),
        });
        Ok(Instr::CallTemplate(Box::new((symbol, params, unit.streamable))))
    }

    fn for_each_group(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let kinds = ["group-by", "group-adjacent", "group-starting-with", "group-ending-with"];
        let given: Vec<&str> = kinds.into_iter().filter(|k| elem.attr(k).is_some()).collect();
        let [kind] = given.as_slice() else {
            return Err(elem.error("XTSE1080", "there must be exactly one attribute that defines the groups"));
        };
        let keyed = matches!(*kind, "group-by" | "group-adjacent");
        if !keyed && (elem.attr("collation").is_some() || elem.attr("composite").is_some()) {
            return Err(elem.error("XTSE1090", "'collation' and 'composite' are only permitted with keys"));
        }
        let source = elem.required(kind)?;
        let ((by, sort, body), size) = self.focused(|c| {
            let by = match *kind {
                "group-by" => GroupBy::Key(c.expression(elem, unit, source)?),
                "group-adjacent" => GroupBy::Adjacent(c.expression(elem, unit, source)?),
                "group-starting-with" => GroupBy::StartingWith(c.located_pattern(elem, unit, source)?),
                _ => GroupBy::EndingWith(c.located_pattern(elem, unit, source)?),
            };
            let sort = c.sorts(elem, unit)?;
            let body = c.constructor(elem, unit, sort.len())?;
            Ok((by, sort, body))
        })?;
        Ok(Instr::ForEachGroup(Box::new(ForEachGroup {
            select: self.required(elem, unit, "select")?,
            by,
            composite: elem.flag("composite") == Some(true),
            collation: self.optional_avt(elem, unit, "collation")?,
            default_collation: elem.scope.collation.clone(),
            base: self.base(elem),
            body,
            size,
            sort,
        })))
    }

    fn iterate(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let select = self.required(elem, unit, "select")?;
        let locals = unit.locals.len();
        let mut params: Vec<Param> = Vec::new();
        let mut completion = None;
        let mut skip = 0;
        for child in elem.elements() {
            if child.is("param") && completion.is_none() {
                let param = self.param(child, unit, false)?;
                if params.iter().any(|p| p.name == param.name) {
                    let message = format!("there are two parameters ${}", param.name.lexical());
                    return Err(child.error("XTSE0580", message));
                }
                params.push(param);
            } else if child.is("on-completion") && completion.is_none() {
                check(child)?;
                completion = Some(self.content(child, unit, "XTSE3125")?);
            } else {
                break;
            }
            skip += 1;
        }
        let outer = unit.iterate.replace(params.iter().map(|p| p.name.clone()).collect());
        unit.tail = true;
        let (body, size) = self.focused(|c| c.constructor(elem, unit, skip))?;
        unit.tail = false;
        unit.iterate = outer;
        unit.locals.truncate(locals);
        Ok(Instr::Iterate(Box::new(Iterate { select, params, body, completion, size })))
    }

    fn number(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let value = self.optional(elem, unit, "value")?;
        if value.is_some() {
            if let Some(name) = ["select", "level", "count", "from"].into_iter().find(|n| elem.attr(n).is_some()) {
                return Err(elem.error("XTSE0975", format!("'{name}' is not permitted together with 'value'")));
            }
        }
        let pattern = |c: &mut Self, name: &str| -> Result<Option<Arc<Pattern>>> {
            elem.attr(name).map(|source| c.located_pattern(elem, unit, source)).transpose()
        };
        Ok(Instr::Number(Box::new(Number {
            value,
            count: pattern(self, "count")?,
            from: pattern(self, "from")?,
            select: self.optional(elem, unit, "select")?,
            level: match elem.attr("level").map(str::trim) {
                Some("multiple") => Level::Multiple,
                Some("any") => Level::Any,
                _ => Level::Single,
            },
            format: self.optional_avt(elem, unit, "format")?,
            lang: self.optional_avt(elem, unit, "lang")?,
            letter_value: self.optional_avt(elem, unit, "letter-value")?,
            ordinal: self.optional_avt(elem, unit, "ordinal")?,
            start_at: self.optional_avt(elem, unit, "start-at")?,
            grouping_separator: self.optional_avt(elem, unit, "grouping-separator")?,
            grouping_size: self.optional_avt(elem, unit, "grouping-size")?,
            compatible: elem.scope.is_backwards(),
        })))
    }

    fn analyze_string(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let mut parts: [Option<Body>; 2] = [None, None];
        for child in elem.elements() {
            let place = match child.xsl() {
                Some("matching-substring") => 0,
                Some("non-matching-substring") => 1,
                _ => continue,
            };
            check(child)?;
            if parts.iter().skip(place).any(Option::is_some) {
                return Err(child.error("XTSE0010", "is not permitted here"));
            }
            let body = self.constructor(child, unit, 0)?;
            if let Some(part) = parts.get_mut(place) {
                *part = Some(body);
            }
        }
        let [matching, other] = parts;
        if matching.is_none() && other.is_none() {
            let message = "there is neither xsl:matching-substring nor xsl:non-matching-substring";
            return Err(elem.error("XTSE1130", message));
        }
        Ok(Instr::AnalyzeString(Box::new(AnalyzeString {
            select: self.required(elem, unit, "select")?,
            regex: self.avt(elem, unit, elem.required("regex")?)?,
            flags: self.optional_avt(elem, unit, "flags")?,
            matching,
            other,
        })))
    }

    fn message(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Message> {
        let mut content = Vec::new();
        if let Some(select) = self.optional(elem, unit, "select")? {
            content.push(Content::Select(select));
        }
        if !elem.children.is_empty() {
            content.push(Content::Body(self.constructor(elem, unit, 0)?));
        }
        Ok(Message {
            content,
            terminate: self.optional_avt(elem, unit, "terminate")?,
            code: self.optional_avt(elem, unit, "error-code")?,
            namespaces: Arc::clone(&elem.scope.namespaces),
            base: self.base(elem),
        })
    }

    fn result_document(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let mut parameters = Vec::new();
        for (name, value) in elem.attributes.iter().filter(|(n, _)| n.namespace().is_none()) {
            let name = name.local_name();
            if matches!(name, "format" | "href" | "type" | "validation" | "use-character-maps")
                || STANDARD.contains(&name)
                || !crate::syntax::find("result-document").is_some_and(|s| s.attributes().any(|a| a.name == name))
            {
                continue;
            }
            let name = if name == "output-version" { "version" } else { name };
            parameters.push((Arc::from(name), self.avt(elem, unit, value)?));
        }
        let character_maps = match elem.attr("use-character-maps") {
            Some(value) => {
                let names = elem.qnames(value)?;
                if let Some(name) = names.iter().find(|n| !self.package.character_maps.contains_key(n)) {
                    return Err(elem.error("XTSE1590", format!("there is no character map '{}'", name.lexical())));
                }
                Some(names)
            }
            None => None,
        };
        let format = self.optional_avt(elem, unit, "format")?;
        if let Some(Avt::Fixed(format)) = &format {
            let name = elem.name_or(format, "XTDE1460")?;
            if !self.package.outputs.contains_key(&Some(name.clone())) {
                return Err(elem.error("XTDE1460", format!("there is no output definition '{}'", name.lexical())));
            }
        }
        Ok(Instr::ResultDocument(Box::new(ResultDocument {
            href: self.optional_avt(elem, unit, "href")?,
            format,
            parameters,
            character_maps,
            validate: self.validate(elem, Validation::Strip)?,
            body: self.constructor(elem, unit, 0)?,
            base: self.base(elem),
            namespaces: Arc::clone(&elem.scope.namespaces),
            package: self.index,
        })))
    }

    fn try_catch(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let tail = unit.tail;
        let own = elem.children.iter().filter(|c| !matches!(c, Child::Elem(e) if e.is("catch") || e.is("fallback")));
        let content = match elem.attr("select") {
            Some(_) if own.count() > 0 => {
                return Err(elem.error("XTSE3140", "there is both content and the attribute 'select'"));
            }
            Some(source) => Content::Select(self.expression(elem, unit, source)?),
            None => {
                let body: Vec<Child> = elem
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        Child::Elem(e) if e.is("catch") || e.is("fallback") => None,
                        Child::Elem(e) => Some(Child::Elem(std::rc::Rc::clone(e))),
                        Child::Text(t) => Some(Child::Text(t.clone())),
                    })
                    .collect();
                let body = Elem {
                    name: elem.name.clone(),
                    attributes: Vec::new(),
                    children: body,
                    scope: std::rc::Rc::clone(&elem.scope),
                    node: elem.node.clone(),
                };
                unit.tail = tail;
                Content::Body(self.constructor(&body, unit, 0)?)
            }
        };
        let mut catches = Vec::new();
        for child in elem.elements().filter(|c| c.is("catch")) {
            check(child)?;
            let mut errors = Vec::new();
            for token in child.attr("errors").unwrap_or_default().split_ascii_whitespace() {
                errors.push(match name_test(child, token, None)? {
                    NameTest::Any => ErrorTest::Any,
                    NameTest::Name(n) => ErrorTest::Name(n),
                    NameTest::Namespace(n) => ErrorTest::Namespace(n),
                    NameTest::Local(n) => ErrorTest::Local(n),
                });
            }
            let locals = unit.locals.len();
            let names = ["code", "description", "value", "module", "line-number", "column-number"];
            let slots = names.map(|n| unit.declare(QName::with_prefix(Some("err"), Some(namespaces::ERR), n)));
            unit.tail = tail;
            let content = self.content(child, unit, "XTSE3150")?;
            unit.locals.truncate(locals);
            catches.push(Catch { errors, content, slots });
        }
        if catches.is_empty() {
            return Err(elem.error("XTSE0010", "there is no xsl:catch"));
        }
        Ok(Instr::Try(Box::new(Try { content, catches, rollback: elem.flag("rollback-output") != Some(false) })))
    }

    fn evaluate(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        let context = PreparedScope((*self.prepared(&elem.scope)?).clone());
        Ok(Instr::Evaluate(Box::new(Evaluate {
            xpath: self.required(elem, unit, "xpath")?,
            ty: self.sequence_type(elem)?,
            base: self.optional_avt(elem, unit, "base-uri")?,
            with_params: self.optional(elem, unit, "with-params")?,
            context_item: self.optional(elem, unit, "context-item")?,
            namespace_context: self.optional(elem, unit, "namespace-context")?,
            schema_aware: self.optional_avt(elem, unit, "schema-aware")?,
            params: self.with_params(elem, unit)?,
            context,
            package: self.index,
        })))
    }

    fn merge(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        fallbacks_last(elem)?;
        let mut sources: Vec<MergeSource> = Vec::new();
        let mut action = None;
        for child in elem.elements().filter(|c| !c.is("fallback")) {
            check(child)?;
            if action.is_some() {
                return Err(child.error("XTSE0010", "is not permitted after xsl:merge-action"));
            }
            if child.is("merge-action") {
                action = Some(self.focused(|c| c.constructor(child, unit, 0))?);
                continue;
            }
            let name: Option<Arc<str>> = child.attr("name").map(|n| Arc::from(n.trim_matches(is_xml_whitespace)));
            if name.is_some() && sources.iter().any(|s| s.name == name) {
                return Err(child.error("XTSE3190", "there are two sources with this name"));
            }
            if child.attr("for-each-item").is_some() && child.attr("for-each-source").is_some() {
                return Err(child.error("XTSE3195", "there are both 'for-each-item' and 'for-each-source'"));
            }
            // The suite has tests with streamable="no", which says nothing new.
            if child.flag("streamable") == Some(true) && child.attr("for-each-item").is_some() {
                return Err(child.error("XTSE3195", "there are both 'for-each-item' and 'streamable'"));
            }
            if child.attr("use-accumulators").is_some() && child.attr("for-each-source").is_none() {
                return Err(child.error("XTSE3195", "'use-accumulators' is only permitted with 'for-each-source'"));
            }
            let mut keys = Vec::new();
            for key in child.elements() {
                check(key)?;
                keys.push(self.sort_key(key, unit, "XTSE3200")?);
            }
            if keys.is_empty() {
                return Err(child.error("XTSE0010", "there is no xsl:merge-key"));
            }
            let validates = child.attr("validation").is_some() || child.attr("type").is_some();
            if validates && child.attr("for-each-source").is_none() {
                return Err(child.error("XTSE0020", "only documents of 'for-each-source' are validated"));
            }
            if sources.first().is_some_and(|s| s.keys.len() != keys.len()) {
                return Err(child.error("XTSE2200", "the sources differ in the number of their keys"));
            }
            self.shared.program.streams |= child.flag("streamable") == Some(true);
            sources.push(MergeSource {
                name,
                for_each_item: self.optional(child, unit, "for-each-item")?,
                for_each_source: self.optional(child, unit, "for-each-source")?,
                select: self.required(child, unit, "select")?,
                snapshots: child.flag("streamable") == Some(true),
                sort_before: child.flag("sort-before-merge") == Some(true),
                validate: self.validate(child, Validation::Strip)?,
                accumulators: self.accumulator_list(child, child.attr("use-accumulators").unwrap_or_default())?,
                keys,
                base: self.base(child),
                package: self.index,
            });
        }
        let Some((action, size)) = action.filter(|_| !sources.is_empty()) else {
            return Err(elem.error("XTSE0010", "there must be xsl:merge-source and xsl:merge-action"));
        };
        Ok(Instr::Merge(Box::new(Merge { sources, action, size })))
    }

    /// The namespace and prefix that `uri` stands for (§11.1.4).
    fn alias(&self, prefix: Option<&str>, uri: Option<&str>) -> (Option<String>, Option<String>) {
        match self.aliases.get(uri.unwrap_or_default()) {
            Some((prefix, uri)) => (prefix.clone(), Some(uri.clone()).filter(|u| !u.is_empty())),
            None => (prefix.map(str::to_owned), uri.map(str::to_owned)),
        }
    }

    /// A literal result element (§11.1).
    fn literal(&mut self, elem: &Elem, unit: &mut Unit) -> Result<Instr> {
        unit.tail = false;
        let (prefix, uri) = self.alias(elem.name.prefix(), elem.name.namespace());
        let name = QName::with_prefix(prefix.as_deref(), uri.as_deref(), elem.name.local_name());
        let mut attributes = Vec::new();
        let mut sets = Vec::new();
        let mut inherit = true;
        for (attribute, value) in &elem.attributes {
            if attribute.namespace() == Some(XSL) {
                match attribute.local_name() {
                    "use-attribute-sets" => sets = self.sets(elem, Some(value))?,
                    "inherit-namespaces" => {
                        inherit = crate::syntax::boolean(value).ok_or_else(|| {
                            elem.error("XTSE0020", format!("'{value}' is not permitted for inherit-namespaces"))
                        })?;
                    }
                    other if LITERAL.contains(&other) || STANDARD.contains(&other) || elem.scope.is_forwards() => {}
                    other => {
                        return Err(elem.error("XTSE0805", format!("there is no attribute xsl:{other}")));
                    }
                }
                continue;
            }
            let name = if attribute.namespace().is_some() {
                let (prefix, uri) = self.alias(attribute.prefix(), attribute.namespace());
                // An attribute in a namespace needs a prefix.
                let prefix = prefix.or_else(|| attribute.prefix().filter(|_| uri.is_some()).map(str::to_owned));
                QName::with_prefix(prefix.as_deref(), uri.as_deref(), attribute.local_name())
            } else {
                attribute.clone()
            };
            attributes.push((name, self.avt(elem, unit, value)?));
        }
        let validate = self.validate(elem, Validation::Strip)?;
        let namespaces = self.literal_namespaces(&elem.scope);
        let body = self.constructor(elem, unit, 0)?;
        Ok(Instr::LiteralElement(Box::new(LiteralElement {
            name,
            namespaces,
            attributes,
            sets,
            body,
            inherit,
            validate,
            base: self.base(elem),
        })))
    }

    /// The namespaces that literal result elements with a scope get. They share one list.
    fn literal_namespaces(&mut self, scope: &Rc<Scope>) -> Arc<[Offered]> {
        let key = Rc::as_ptr(scope) as usize;
        if let Some((_, known)) = self.literal_scopes.get(&key) {
            return Arc::clone(known);
        }
        let mut namespaces: BTreeMap<Option<String>, String> = BTreeMap::new();
        for (prefix, uri) in &*scope.namespaces {
            if prefix == "xml" || uri.is_empty() {
                continue;
            }
            // What has an alias is not copied, and what names need comes by itself. What an alias leads to is copied,
            // also if it is excluded or has an alias (§11.1.4).
            let is_left_out = uri == XSL || scope.excluded.contains(uri) || self.aliases.contains_key(uri);
            if is_left_out && !self.aliases.values().any(|(_, to)| to == uri) {
                continue;
            }
            namespaces.insert(Some(prefix.clone()).filter(|p| !p.is_empty()), uri.clone());
        }
        let list: Arc<[Offered]> = namespaces.into_iter().map(|(p, u)| (p.map(Arc::from), Arc::from(u))).collect();
        self.literal_scopes.insert(key, (Rc::clone(scope), Arc::clone(&list)));
        list
    }
}

/// `xsl:fallback` comes after the other children.
fn fallbacks_last(elem: &Elem) -> Result<()> {
    match elem.elements().skip_while(|c| !c.is("fallback")).find(|c| !c.is("fallback")) {
        Some(child) => Err(child.error("XTSE0010", "is not permitted after xsl:fallback")),
        None => Ok(()),
    }
}
