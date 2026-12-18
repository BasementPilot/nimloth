//! The constructs that can be declared to be streamable (§19.10): template
//! rules, functions, attribute sets and accumulators. What is in them can
//! contain `xsl:source-document` and `xsl:merge-source`, which are checked in
//! passing.

use std::rc::Rc;

use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{QName, Result};

use super::types::{Kinds, Type, Usage};
use super::{Analysis, Env, Posture, Streamed, Sweep, Variable, is_fatal};
use crate::ir::Streamability;
use crate::tree::Elem;

/// The environment of constructs that are not declared to be streamable.
/// Only what is in them matters.
fn unstreamed() -> Env {
    Env::new(Posture::Grounded, Kinds::ANY)
}

impl Analysis<'_, '_, '_> {
    /// Notes the functions, maps and arrays that global variables are bound
    /// to.
    pub fn note_global(&mut self, elem: &Elem, symbol: usize) -> Result<()> {
        let Some(source) = elem.attr("select").filter(|_| elem.attr("as").is_none()) else { return Ok(()) };
        let prepared = self.compiler.prepared(&elem.scope)?;
        match prepared.parse(source, self.compiler.shared.budget) {
            Ok(ast) => {
                if let Some(item) = self.constructed(&ast) {
                    self.globals.insert(symbol, item);
                }
                Ok(())
            }
            Err(error) if is_fatal(&error) => Err(error),
            Err(_) => Ok(()),
        }
    }

    /// Checks what is in a global variable or key.
    pub fn declaration(&mut self, elem: &Elem) -> Result<()> {
        self.reason = None;
        self.content(elem, &unstreamed()).map(|_| ())
    }

    /// Checks a template (§6.6.4). `modes` are those that an overriding rule
    /// is for.
    pub fn template_rule(&mut self, elem: &Elem, modes: Option<&[usize]>) -> Result<()> {
        let streamable = match modes {
            Some(modes) => {
                let all = &self.compiler.shared.program.modes;
                modes.iter().any(|i| all.get(*i).is_some_and(|m| m.streamable))
            }
            None => self.compiler.is_streamable_rule(elem),
        };
        self.reason = None;
        let mut env = unstreamed();
        if let Some(source) = elem.attr("match").filter(|_| streamable) {
            let (still, ty) = self.pattern(elem, source, &env)?;
            if !still {
                return Err(self.failure(elem, "the pattern needs more than the start of the node"));
            }
            env = Env::new(Posture::Striding, ty);
        }
        for param in elem.elements().filter(|c| c.is("param")) {
            let value = self.content(param, &env)?;
            if streamable && !value.is_still() {
                return Err(self.failure(param, "the default value reads the document"));
            }
            let name = param.qname(param.required("name")?)?;
            let ty = Type::declared(self.declared_type(param)?.as_ref());
            self.locals.push(Variable { name, ty, streamed: None });
        }
        let body = self.constructor(elem, &env);
        self.locals.clear();
        let result = body?.adjusted(Usage::of_type(self.declared_type(elem)?.as_ref()));
        if streamable && result.posture != Posture::Grounded {
            let message = if result.is_roaming() { "its content" } else { "it returns streamed nodes" };
            return Err(self.failure(elem, message));
        }
        Ok(())
    }

    /// Checks a function (§19.8.5).
    pub fn function(&mut self, elem: &Elem) -> Result<()> {
        use Streamability as S;
        if self.compiler.is_abstract(elem)? {
            return Ok(());
        }
        let category = S::parse(elem.attr("streamability"));
        self.reason = None;
        let mut several = false;
        for (i, param) in elem.elements().take_while(|c| c.is("param")).enumerate() {
            let declared = self.declared_type(param)?;
            let ty = Type::declared(declared.as_ref());
            let mut streamed = None;
            if i == 0 && category != S::Unclassified {
                several = ty.kinds.meets(Kinds::NODES) && declared.as_ref().is_none_or(is_plural);
                let (posture, sweep) = match category {
                    S::Absorbing if several => (Posture::Striding, Sweep::Consuming),
                    S::Ascent => (Posture::Climbing, Sweep::Motionless),
                    _ => (Posture::Striding, Sweep::Motionless),
                };
                streamed = Some(Streamed { posture, sweep, depth: 0 });
            }
            let name = param.qname(param.required("name")?)?;
            self.locals.push(Variable { name, ty, streamed });
        }
        let env = Env::new(Posture::Roaming, Kinds::NONE);
        let body = self.constructor(elem, &env);
        self.locals.clear();
        let result = body?.adjusted(Usage::of_type(self.declared_type(elem)?.as_ref()));
        if category == S::Unclassified {
            return Ok(());
        }
        if several && !matches!(category, S::Absorbing | S::Ascent) {
            return Err(self.failure(elem, "the type of the first parameter permits several nodes"));
        }
        let posture = result.posture;
        let (fits, still, message) = match category {
            S::Inspection => (posture == Posture::Grounded, true, "it must return no streamed nodes"),
            S::Filter => (posture == Posture::Striding, true, "it must return the node itself or its attributes"),
            S::ShallowDescent => {
                (posture == Posture::Striding, false, "it must return nodes below that are not in each other")
            }
            S::DeepDescent => (posture == Posture::Crawling, false, "it must return descendants"),
            S::Ascent => (matches!(posture, Posture::Climbing | Posture::Grounded), true, "it must return ancestors"),
            _ => (posture == Posture::Grounded, false, "it must return no streamed nodes"),
        };
        if result.is_roaming() {
            return Err(self.failure(elem, "its content"));
        }
        if !fits {
            return Err(self.failure(elem, message));
        }
        if still && result.sweep != Sweep::Motionless {
            return Err(self.failure(elem, "it reads the document"));
        }
        Ok(())
    }

    /// Checks the declarations of an attribute set (§10.2.3, §19.8.6).
    pub fn attribute_set(&mut self, elems: &[Rc<Elem>]) -> Result<()> {
        let streamable = elems.iter().any(|e| e.flag("streamable") == Some(true));
        for elem in elems {
            self.reason = None;
            if streamable && elem.flag("streamable") != Some(true) {
                return Err(self.failure(elem, "another declaration of the set says that it is"));
            }
            let env = if streamable { Env::new(Posture::Striding, Kinds::ANY) } else { unstreamed() };
            for attribute in elem.elements() {
                let body = self.single(attribute, &env)?;
                if streamable && !body.is_still() {
                    return Err(self.failure(elem, "an attribute reads the document"));
                }
            }
        }
        Ok(())
    }

    /// Checks an accumulator (§18.2.9). Values are converted to its type, so
    /// that they can be streamed nodes if this is atomic. The specification
    /// does not mention that.
    pub fn accumulator(&mut self, elem: &Elem) -> Result<()> {
        self.reason = None;
        let streamable = elem.flag("streamable") == Some(true);
        let posture = if streamable { Posture::Striding } else { Posture::Grounded };
        let ty = self.declared_type(elem)?;
        let usage = Usage::of_type(ty.as_ref());
        let initial = self.expression(elem, elem.required("initial-value")?, &Env::new(posture, Kinds::DOCUMENT))?;
        if streamable && !initial.adjusted(usage).is_fixed() {
            return Err(self.failure(elem, "the initial value reads the document"));
        }
        for rule in elem.elements() {
            self.reason = None;
            let (still, matched) = self.pattern(rule, rule.required("match")?, &unstreamed())?;
            if streamable && !still {
                return Err(self.failure(rule, "the pattern needs more than the start of the node"));
            }
            let mut env = Env::new(posture, matched);
            env.rule = Some(rule.attr("phase").map(str::trim) == Some("end"));
            self.locals.push(Variable { name: QName::local("value"), ty: Type::declared(ty.as_ref()), streamed: None });
            let value = self.content(rule, &env);
            self.locals.clear();
            if !value?.adjusted(usage).is_fixed() && streamable {
                return Err(self.failure(rule, "the new value keeps streamed nodes or reads the document"));
            }
        }
        Ok(())
    }
}

/// Whether a type permits several items.
fn is_plural(ty: &SequenceType) -> bool {
    ty.item.is_some() && ty.occurrence.allows(2)
}
