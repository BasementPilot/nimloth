//! Classifying sequence constructors and instructions (§19.8.3, §19.8.4).

use std::collections::HashMap;

use nimloth_xdm::types::{ItemType, SequenceType};
use nimloth_xdm::{QName, Result};

use super::types::{Kinds, Type, Usage};
use super::{Analysis, Env, General, Group, Posture, Props, Sweep, Variable};
use crate::avt::{Part, is_blank, is_fixed, parse};
use crate::tree::{Child, Elem, XSL};

/// Children of instructions that are not in their sequence constructors.
const OUTSIDE: [&str; 9] = [
    "catch",
    "context-item",
    "fallback",
    "matching-substring",
    "non-matching-substring",
    "on-completion",
    "param",
    "sort",
    "with-param",
];

/// The attributes of `xsl:sort` and `xsl:merge-key` that are templates.
const SORT: [&str; 6] = ["lang", "order", "collation", "stable", "case-order", "data-type"];

impl Analysis<'_, '_, '_> {
    /// The sequence constructor in an element (§19.8.3).
    pub(super) fn constructor(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        self.enter()?;
        let locals = self.locals.len();
        let mut env = env.clone();
        env.constructor = true;
        env.own_focus = true;
        let mut general = General::default();
        for child in &elem.children {
            let (props, usage) = match child {
                Child::Text(text) if elem.scope.expand_text => (self.template(elem, text, &env)?, Usage::Absorption),
                Child::Text(_) => continue,
                Child::Elem(child) if child.xsl().is_some_and(|n| OUTSIDE.contains(&n)) => continue,
                Child::Elem(child) => (self.instruction(child, &env, false)?, Usage::Transmission),
            };
            env.read |= props.sweep == Sweep::Consuming;
            general.push(&props, usage);
        }
        self.locals.truncate(locals);
        Ok(self.result(elem, &general))
    }

    /// A value template (§19.8.7).
    fn template(&mut self, elem: &Elem, text: &str, env: &Env) -> Result<Props> {
        let mut general = General::default();
        if !is_fixed(text) {
            for part in parse(text)? {
                let Part::Expression(source) = part else { continue };
                if !is_blank(&source) {
                    let value = self.expression(elem, &source, env)?;
                    general.push(&value, Usage::Absorption);
                }
            }
        }
        if let Some(reason) = general.reason() {
            self.blame(|| format!("'{text}' {reason}"));
        }
        Ok(general.finish(Kinds::STRING))
    }

    /// The templates in attributes of an element.
    fn templates(&mut self, elem: &Elem, names: &[&str], env: &Env, general: &mut General) -> Result<()> {
        for name in names {
            if let Some(value) = elem.attr(name) {
                let value = self.template(elem, value, env)?;
                general.push(&value, Usage::Absorption);
            }
        }
        Ok(())
    }

    /// The expression in an attribute, if it is there.
    fn attribute(&mut self, elem: &Elem, name: &str, env: &Env) -> Result<Option<Props>> {
        elem.attr(name).map(|source| self.expression(elem, source, env)).transpose()
    }

    fn select(&mut self, elem: &Elem, name: &str, usage: Usage, env: &Env, general: &mut General) -> Result<()> {
        if let Some(value) = self.attribute(elem, name, env)? {
            general.push(&value, usage);
        }
        Ok(())
    }

    /// The attribute `select`, or else the content.
    pub(super) fn content(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        match self.attribute(elem, "select", env)? {
            Some(value) => Ok(value),
            None => self.constructor(elem, env),
        }
    }

    /// The type in the attribute `as`.
    pub(super) fn declared_type(&self, elem: &Elem) -> Result<Option<SequenceType>> {
        self.compiler.sequence_type(elem)
    }

    /// Whether the named attribute sets are all declared to be streamable.
    fn sets(&mut self, elem: &Elem, value: Option<&str>, general: &mut General) -> Result<()> {
        let symbols = self.compiler.sets(elem, value)?;
        let program = &self.compiler.shared.program;
        let streamable = |s: &usize| {
            program.set_symbols.get(*s).and_then(|i| program.sets.get(*i)).is_some_and(|set| set.streamable)
        };
        if !symbols.iter().all(streamable) {
            let set = self.rejected(elem, "uses an attribute set that is not declared to be streamable");
            general.push(&set, Usage::Inspection);
        }
        Ok(())
    }

    /// `xsl:with-param` children. `known` gives the usage that the parameter
    /// determines.
    fn with_params(
        &mut self,
        elem: &Elem,
        env: &Env,
        known: &dyn Fn(&Self, &QName) -> Usage,
        general: &mut General,
    ) -> Result<()> {
        for child in elem.elements().filter(|c| c.is("with-param")) {
            let given = self.declared_type(child)?;
            let name = child.qname(child.required("name")?)?;
            let usage = match Usage::of_type(given.as_ref()) {
                Usage::Navigation => known(self, &name),
                usage => usage,
            };
            let value = self.content(child, env)?;
            general.push(&value, usage);
        }
        Ok(())
    }

    /// `xsl:sort` children, for items that are not streamed.
    fn sorts(&mut self, elem: &Elem, items: &Env, env: &Env, general: &mut General) -> Result<()> {
        for child in elem.elements().filter(|c| c.is("sort")) {
            self.templates(child, &SORT, env, general)?;
            let key = self.sort_key(child, items)?;
            general.push_higher(&key, Usage::Absorption);
        }
        Ok(())
    }

    fn sort_key(&mut self, elem: &Elem, items: &Env) -> Result<Props> {
        if elem.attr("select").is_none() && elem.children.is_empty() {
            return Ok(Self::context_item(items));
        }
        self.content(elem, items)
    }

    /// `xsl:fallback` children, if the instruction is not known.
    fn fallback(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        for child in elem.elements().filter(|c| c.is("fallback")) {
            let body = self.constructor(child, env)?;
            general.push(&body, Usage::Transmission);
        }
        Ok(self.result(elem, &general))
    }

    /// An instruction that is no part of a sequence constructor.
    pub(super) fn single(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut env = env.clone();
        env.constructor = true;
        self.instruction(elem, &env, false)
    }

    /// An instruction or literal result element.
    fn instruction(&mut self, elem: &Elem, env: &Env, in_fork: bool) -> Result<Props> {
        self.enter()?;
        if elem.xsl().is_some() && elem.scope.is_backwards() {
            return Ok(self.rejected(elem, "is processed with XSLT 1.0 behavior"));
        }
        let Some(name) = elem.xsl() else {
            if elem.name.namespace().is_some_and(|n| elem.scope.extensions.contains(n)) {
                return self.fallback(elem, env);
            }
            return self.literal(elem, env);
        };
        match name {
            "variable" => self.variable_instruction(elem, env),
            "apply-templates" => self.apply_templates(elem, env),
            "apply-imports" | "next-match" => self.next_rule(elem, env),
            "call-template" => self.call_template(elem, env),
            "for-each" => self.for_each(elem, env),
            "for-each-group" => self.for_each_group(elem, env, in_fork),
            "iterate" => self.iterate(elem, env),
            "next-iteration" => {
                let mut general = General::default();
                let usages = self.iterations.last().cloned().unwrap_or_default();
                let known = |_: &Self, name: &QName| usages.get(name).copied().unwrap_or(Usage::Navigation);
                self.with_params(elem, env, &known, &mut general)?;
                Ok(self.result(elem, &general))
            }
            "choose" => self.choose(elem, env),
            "try" => self.try_catch(elem, env),
            "copy" => self.copy(elem, env),
            "fork" => self.fork(elem, env),
            "map" => self.map(elem, env),
            "merge" => self.merge(elem, env),
            "number" => self.number(elem, env),
            "source-document" => self.source_document(elem, env),
            "analyze-string" => self.analyze_string(elem, env),
            "evaluate" => self.evaluate(elem, env),
            "perform-sort" => self.perform_sort(elem, env),
            "result-document" => self.result_document(elem, env),
            "where-populated" => self.constructor(elem, env),
            _ => self.simple(name, elem, env),
        }
    }

    /// Instructions that only follow the general rules.
    fn simple(&mut self, name: &str, elem: &Elem, env: &Env) -> Result<Props> {
        use Usage::{Absorption, Inspection, Navigation, Transmission};
        let (templates, expression, content): (&[&str], _, _) = match name {
            "attribute" => (&["name", "namespace", "separator"], None, Absorption),
            "element" => (&["name", "namespace"], None, Absorption),
            "namespace" | "processing-instruction" => (&["name"], None, Absorption),
            "value-of" => (&["separator"], None, Absorption),
            "comment" | "copy-of" | "document" | "text" => (&[], None, Absorption),
            "message" => (&["terminate", "error-code"], None, Absorption),
            "assert" => (&["error-code"], Some(("test", Inspection)), Absorption),
            "if" => (&[], Some(("test", Inspection)), Transmission),
            "map-entry" => (&[], Some(("key", Absorption)), Navigation),
            "break" | "on-empty" | "on-non-empty" | "sequence" => (&[], None, Transmission),
            _ => return self.fallback(elem, env),
        };
        let mut general = General::default();
        self.templates(elem, templates, env, &mut general)?;
        if let Some((name, usage)) = expression {
            self.select(elem, name, usage, env, &mut general)?;
        }
        if name == "element" {
            self.sets(elem, elem.attr("use-attribute-sets"), &mut general)?;
        }
        self.select(elem, "select", content, env, &mut general)?;
        let body = self.constructor(elem, env)?;
        general.push(&body, content);
        Ok(self.result(elem, &general))
    }

    /// Literal result elements (§19.8.4.1).
    fn literal(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        for (name, value) in &elem.attributes {
            if name.is(Some(XSL), "use-attribute-sets") {
                self.sets(elem, Some(value), &mut general)?;
            } else if name.namespace() != Some(XSL) {
                let value = self.template(elem, value, env)?;
                general.push(&value, Usage::Absorption);
            }
        }
        let body = self.constructor(elem, env)?;
        general.push(&body, Usage::Absorption);
        Ok(self.result(elem, &general))
    }

    /// `xsl:variable` (§19.8.4.41). The variable is in scope after it.
    fn variable_instruction(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let declared = self.declared_type(elem)?;
        let value = self.content(elem, env)?;
        let usage = match (&declared, elem.attr("select")) {
            (None, Some(_)) => Usage::Navigation,
            (None, None) => Usage::Absorption,
            (ty, _) => Usage::of_type(ty.as_ref()),
        };
        let mut general = General::default();
        general.push(&value, usage);
        let name = elem.qname(elem.required("name")?)?;
        let mut ty = Type::declared(declared.as_ref());
        if declared.is_none() {
            ty.item = value.ty.item;
        }
        self.locals.push(Variable { name, ty, streamed: None });
        Ok(self.result(elem, &general))
    }

    /// `xsl:apply-templates` (§19.8.4.5).
    fn apply_templates(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let items = match self.attribute(elem, "select", env)? {
            Some(items) => items,
            None => self.expression(elem, "child::node()", env)?,
        };
        let mut general = General::default();
        general.push(&items, Usage::Absorption);
        self.with_params(elem, env, &|_, _| Usage::Navigation, &mut general)?;
        if items.posture == Posture::Grounded {
            self.sorts(elem, &env.focus_on(&items), env, &mut general)?;
            return Ok(self.result(elem, &general));
        }
        if elem.elements().any(|c| c.is("sort")) {
            return Ok(self.rejected(elem, "sorts streamed nodes"));
        }
        let mode = match elem.attr("mode").map(str::trim) {
            Some("#current") => None,
            Some("#unnamed") => Some(None),
            None | Some("#default") => Some(elem.scope.default_mode.clone()),
            Some(name) => Some(Some(elem.qname(name)?)),
        };
        if mode.is_some_and(|name| !self.is_streamable_mode(&name)) {
            return Ok(self.rejected(elem, "applies a mode that is not streamable to streamed nodes"));
        }
        match items.posture {
            Posture::Climbing => Ok(self.rejected(elem, "applies templates to ancestors")),
            Posture::Crawling => Ok(self.rejected(elem, "applies templates to nodes that can be in each other")),
            _ => Ok(self.result(elem, &general)),
        }
    }

    fn is_streamable_mode(&self, name: &Option<QName>) -> bool {
        let program = &self.compiler.shared.program;
        self.compiler.package.modes.get(name).and_then(|i| program.modes.get(*i)).is_some_and(|m| m.streamable)
    }

    /// `xsl:apply-imports` and `xsl:next-match` (§19.8.4.4).
    fn next_rule(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        general.push(&Self::context_item(env), Usage::Absorption);
        self.with_params(elem, env, &|_, _| Usage::Navigation, &mut general)?;
        Ok(self.result(elem, &general))
    }

    /// `xsl:call-template` (§19.8.4.9).
    fn call_template(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let name = elem.qname(elem.required("name")?)?;
        let symbol = if name.is(Some(XSL), "original") {
            self.compiler.original.as_ref().map(|o| o.symbol)
        } else {
            self.compiler.package.templates.get(&name).map(|(symbol, _)| *symbol)
        };
        let index = symbol.and_then(|s| self.compiler.shared.program.template_symbols.get(s)).copied();
        let mut general = General::default();
        let target = index.and_then(|i| self.compiler.shared.program.templates.get(i));
        let context = target.map(|t| (t.context.usage, Usage::of_type(t.context.ty.as_ref())));
        match context {
            Some((crate::ir::Usage::Absent, _)) => {}
            Some((_, usage)) => general.push(&Self::context_item(env), usage),
            None => general.push(&Self::context_item(env), Usage::Navigation),
        }
        let known = |this: &Self, name: &QName| {
            let target = index.and_then(|i| this.compiler.shared.program.templates.get(i));
            let param = target.and_then(|t| t.params.iter().find(|p| p.name == *name));
            Usage::of_type(param.and_then(|p| p.ty.as_ref()))
        };
        self.with_params(elem, env, &known, &mut general)?;
        Ok(self.result(elem, &general))
    }

    /// The result of an instruction that evaluates its content for each of
    /// several streamed items. The union of nodes that are equally deep is
    /// crawling, but the content can read each of them as a whole.
    fn repeated(&mut self, elem: &Elem, items: &Props, body: &Props) -> Props {
        if items.posture == Posture::Crawling && !items.separate && body.sweep == Sweep::Consuming {
            return self.rejected(elem, "reads nodes that can be in each other one after the other");
        }
        Props::new(body.posture, items.sweep.max(body.sweep), Kinds::ANY)
    }

    /// `xsl:for-each` (§19.8.4.18).
    fn for_each(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let items = self.expression(elem, elem.required("select")?, env)?;
        let inner = env.focus_on(&items);
        let body = self.constructor(elem, &inner)?;
        if items.posture == Posture::Grounded {
            let mut general = General::default();
            general.push(&items, Usage::Inspection);
            general.push_higher(&body, Usage::Transmission);
            self.sorts(elem, &inner, env, &mut general)?;
            return Ok(self.result(elem, &general));
        }
        if elem.elements().any(|c| c.is("sort")) {
            return Ok(self.rejected(elem, "sorts streamed nodes"));
        }
        Ok(self.repeated(elem, &items, &body))
    }

    /// `xsl:for-each-group` (§19.8.4.19).
    fn for_each_group(&mut self, elem: &Elem, env: &Env, in_fork: bool) -> Result<Props> {
        let items = self.expression(elem, elem.required("select")?, env)?;
        let single = env.focus_on(&items);
        let mut key = None;
        for name in ["group-by", "group-adjacent"] {
            if let Some(value) = self.attribute(elem, name, &single)? {
                key = Some(value.adjusted(Usage::Absorption));
            }
        }
        let mut still = true;
        for name in ["group-starting-with", "group-ending-with"] {
            if let Some(source) = elem.attr(name) {
                still = self.pattern(elem, source, env)?.0;
            }
        }
        let mut inner = single;
        inner.group = Some(Group { posture: items.posture, sweep: items.sweep, direct: true, beyond: false });
        let body = self.constructor(elem, &inner)?;
        if items.posture == Posture::Grounded {
            let mut general = General::default();
            general.push(&items, Usage::Inspection);
            general.push_higher(&body, Usage::Transmission);
            self.templates(elem, &["collation"], env, &mut general)?;
            if let Some(key) = &key {
                general.push_higher(key, Usage::Absorption);
            }
            self.sorts(elem, &inner, env, &mut general)?;
            return Ok(self.result(elem, &general));
        }
        if elem.attr("group-by").is_some() && !in_fork {
            return Ok(self.rejected(elem, "groups streamed nodes by a key outside of xsl:fork"));
        }
        if key.is_some_and(|k| !k.is_still()) {
            return Ok(self.rejected(elem, "reads the streamed nodes for the keys of groups"));
        }
        if !still {
            return Ok(self.rejected(elem, "has a pattern that is not motionless"));
        }
        for child in elem.elements().filter(|c| c.is("sort")) {
            if !in_fork {
                return Ok(self.rejected(elem, "sorts streamed groups"));
            }
            // The specification says nothing about the keys, but a group
            // cannot be read both for them and for the content.
            if !self.sort_key(child, &inner)?.adjusted(Usage::Absorption).is_still() {
                return Ok(self.rejected(elem, "reads the streamed groups for sorting"));
            }
        }
        Ok(self.repeated(elem, &items, &body))
    }

    /// `xsl:iterate` (§19.8.4.22).
    fn iterate(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let items = self.expression(elem, elem.required("select")?, env)?;
        let locals = self.locals.len();
        let mut usages = HashMap::new();
        let mut general = General::default();
        let mut fixed = true;
        for param in elem.elements().filter(|c| c.is("param")) {
            let ty = self.declared_type(param)?;
            let value = self.content(param, env)?;
            fixed &= value.is_fixed();
            general.push(&value, Usage::Navigation);
            let name = param.qname(param.required("name")?)?;
            usages.insert(name.clone(), Usage::of_type(ty.as_ref()));
            self.locals.push(Variable { name, ty: Type::declared(ty.as_ref()), streamed: None });
        }
        let completion = match elem.elements().find(|c| c.is("on-completion")) {
            Some(child) => Some(self.content(child, &env.unfocused())?),
            None => None,
        };
        self.iterations.push(usages);
        let body = self.constructor(elem, &env.focus_on(&items));
        self.iterations.pop();
        self.locals.truncate(locals);
        let body = body?;
        if items.posture == Posture::Grounded {
            general.push(&items, Usage::Inspection);
            general.push_higher(&body, Usage::Transmission);
            if let Some(completion) = &completion {
                general.push(completion, Usage::Transmission);
            }
            return Ok(self.result(elem, &general));
        }
        if !fixed || completion.is_some_and(|c| !c.is_fixed()) {
            return Ok(self.rejected(elem, "reads the streamed document for a parameter or at the end"));
        }
        Ok(self.repeated(elem, &items, &body))
    }

    fn choose(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        for child in elem.elements() {
            self.select(child, "test", Usage::Inspection, env, &mut general)?;
            let body = self.constructor(child, env)?;
            general.push_choice(&body, Usage::Transmission);
        }
        Ok(self.result(elem, &general))
    }

    fn try_catch(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        let content = self.content(elem, env)?;
        general.push(&content, Usage::Transmission);
        for child in elem.elements().filter(|c| c.is("catch")) {
            let content = self.content(child, env)?;
            general.push_choice(&content, Usage::Transmission);
        }
        Ok(self.result(elem, &general))
    }

    /// `xsl:copy` (§19.8.4.12). With `select`, the content has its focus.
    /// By the letter of the specification it is then taken to be evaluated
    /// repeatedly. As there is at most one item, the content can read it.
    fn copy(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        self.sets(elem, elem.attr("use-attribute-sets"), &mut general)?;
        match self.attribute(elem, "select", env)? {
            Some(item) => {
                let body = self.constructor(elem, &env.focus_on(&item))?;
                if item.posture == Posture::Striding {
                    general.push(&body, Usage::Absorption);
                    let mut result = self.result(elem, &general);
                    if !result.is_roaming() {
                        result.sweep = result.sweep.max(item.sweep);
                    }
                    return Ok(result);
                }
                general.push(&item, Usage::Inspection);
                general.push_higher(&body, Usage::Absorption);
            }
            None => {
                general.push(&Self::context_item(env), Usage::Inspection);
                let body = self.constructor(elem, env)?;
                general.push(&body, Usage::Absorption);
            }
        }
        Ok(self.result(elem, &general))
    }

    /// `xsl:fork` (§19.8.4.20). A branch can return streamed nodes if it is
    /// the only one that needs the streamed document, which the
    /// specification does not mention.
    fn fork(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut sweep = Sweep::Motionless;
        let mut branches = Vec::new();
        for child in elem.elements() {
            if child.is("for-each-group") {
                return self.instruction(child, env, true);
            }
            if !child.is("sequence") {
                continue;
            }
            let branch = self.instruction(child, env, false)?;
            if !branch.is_fixed() {
                sweep = sweep.max(branch.sweep);
                branches.push(branch);
            }
        }
        if let [only] = branches.as_slice() {
            return Ok(only.clone());
        }
        if branches.iter().any(|b| b.posture != Posture::Grounded) {
            return Ok(self.rejected(elem, "has a branch that returns streamed nodes"));
        }
        Ok(Props::new(Posture::Grounded, sweep, Kinds::ANY))
    }

    /// `xsl:map` (§19.8.4.23): the entries can all read the document.
    fn map(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        if elem.children.iter().any(|c| !matches!(c, Child::Elem(e) if e.is("map-entry") || e.is("fallback"))) {
            return self.constructor(elem, env);
        }
        let mut sweep = Sweep::Motionless;
        for child in elem.elements().filter(|c| c.is("map-entry")) {
            sweep = sweep.max(self.single(child, env)?.sweep);
        }
        Ok(Props::new(Posture::Grounded, sweep, Type::of_item(&ItemType::AnyMap)))
    }

    /// `xsl:merge` (§19.8.4.25), and its sources that are declared to be
    /// streamable (§15.4).
    fn merge(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut fixed = true;
        for source in elem.elements().filter(|c| c.is("merge-source")) {
            let items = self.attribute(source, "for-each-item", env)?;
            let uris = self.attribute(source, "for-each-source", env)?;
            fixed &= items.as_ref().or(uris.as_ref()).is_none_or(Props::is_fixed);
            let select = source.required("select")?;
            let selected = match (&items, &uris) {
                (Some(items), _) => self.expression(source, select, &env.focus_on(items))?,
                (None, Some(_)) => self.merged_document(source, select, env)?,
                (None, None) => {
                    let selected = self.expression(source, select, env)?;
                    fixed &= selected.is_fixed();
                    selected
                }
            };
            let items = env.focus(Posture::Grounded, selected.ty);
            for key in source.elements().filter(|c| c.is("merge-key")) {
                self.templates(key, &SORT, env, &mut General::default())?;
                self.sort_key(key, &items)?;
            }
        }
        if let Some(action) = elem.elements().find(|c| c.is("merge-action")) {
            let mut inner = env.focus(Posture::Grounded, Kinds::ANY.into());
            inner.merge = Some(false);
            self.constructor(action, &inner)?;
        }
        if !fixed {
            return Ok(self.rejected(elem, "gets its input from the streamed document"));
        }
        Ok(Props::grounded(Kinds::ANY))
    }

    /// The selection from a document of `for-each-source`.
    fn merged_document(&mut self, source: &Elem, select: &str, env: &Env) -> Result<Props> {
        let streamable = source.flag("streamable") == Some(true);
        let posture = if streamable { Posture::Striding } else { Posture::Grounded };
        let outer = self.reason.take();
        let selected = self.expression(source, select, &env.focus(posture, Kinds::DOCUMENT.into()))?;
        if streamable {
            if !matches!(selected.posture, Posture::Striding | Posture::Grounded) {
                return Err(self.failure(source, "the selected nodes can be in each other or anywhere"));
            }
            if source.flag("sort-before-merge") == Some(true) {
                return Err(self.failure(source, "the nodes are sorted"));
            }
        }
        self.reason = outer;
        Ok(selected)
    }

    /// `xsl:number` (§19.8.4.30).
    fn number(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        if elem.attr("value").is_some() {
            self.select(elem, "value", Usage::Absorption, env, &mut general)?;
        } else if elem.attr("select").is_some() {
            self.select(elem, "select", Usage::Navigation, env, &mut general)?;
        } else {
            general.push(&Self::context_item(env), Usage::Navigation);
        }
        let templates =
            ["format", "lang", "letter-value", "ordinal", "start-at", "grouping-separator", "grouping-size"];
        self.templates(elem, &templates, env, &mut general)?;
        for name in ["count", "from"] {
            if let Some(source) = elem.attr(name) {
                if !self.pattern(elem, source, env)?.0 {
                    general.push_higher(&Props::roaming(Kinds::BOOLEAN), Usage::Inspection);
                }
            }
        }
        Ok(self.result(elem, &general))
    }

    /// `xsl:source-document`, both as a part of what is around it
    /// (§19.8.4.37) and as a construct of its own (§18.1).
    fn source_document(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let streamable = elem.flag("streamable") == Some(true);
        let posture = if streamable { Posture::Striding } else { Posture::Grounded };
        let mut inner = env.focus(posture, Kinds::DOCUMENT.into());
        inner.rule = None;
        inner.read = false;
        if let Some(group) = &mut inner.group {
            group.beyond = true;
        }
        inner.merge = env.merge.map(|_| true);
        let reason = self.reason.take();
        let escaped = std::mem::replace(&mut self.escaped, false);
        let body = self.constructor(elem, &inner)?;
        if streamable && body.posture != Posture::Grounded {
            let message = if body.is_roaming() { "its content" } else { "it returns streamed nodes" };
            return Err(self.failure(elem, message));
        }
        self.reason = reason;
        let beyond = std::mem::replace(&mut self.escaped, escaped);
        if beyond {
            // The group may belong to a construct further out.
            self.escaped |= env.group.as_ref().is_some_and(|g| g.beyond) || env.merge == Some(true);
            return Ok(self.rejected(elem, "refers to the group of an instruction around it"));
        }
        let mut general = General::default();
        self.templates(elem, &["href"], env, &mut general)?;
        Ok(self.result(elem, &general))
    }

    /// `xsl:analyze-string` (§19.8.4.3).
    fn analyze_string(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        self.select(elem, "select", Usage::Absorption, env, &mut general)?;
        self.templates(elem, &["regex", "flags"], env, &mut general)?;
        let inner = env.focus(Posture::Grounded, Kinds::STRING.into());
        for child in elem.elements().filter(|c| c.is("matching-substring") || c.is("non-matching-substring")) {
            let body = self.constructor(child, &inner)?;
            general.push_higher(&body, Usage::Navigation);
        }
        Ok(self.result(elem, &general))
    }

    /// `xsl:evaluate` (§19.8.4.16).
    fn evaluate(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        self.select(elem, "xpath", Usage::Absorption, env, &mut general)?;
        self.select(elem, "context-item", Usage::Navigation, env, &mut general)?;
        self.select(elem, "with-params", Usage::Navigation, env, &mut general)?;
        self.select(elem, "namespace-context", Usage::Inspection, env, &mut general)?;
        self.templates(elem, &["base-uri", "schema-aware"], env, &mut general)?;
        self.with_params(elem, env, &|_, _| Usage::Navigation, &mut general)?;
        Ok(self.result(elem, &general))
    }

    /// `xsl:perform-sort` (§19.8.4.33).
    fn perform_sort(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let items = self.content(elem, env)?;
        let mut general = General::default();
        general.push(&items, Usage::Navigation);
        self.sorts(elem, &env.focus_on(&items), env, &mut general)?;
        Ok(self.result(elem, &general))
    }

    /// `xsl:result-document` (§19.8.4.35): all attributes are templates
    /// except for a few.
    fn result_document(&mut self, elem: &Elem, env: &Env) -> Result<Props> {
        let mut general = General::default();
        for (name, value) in elem.attributes.iter().filter(|(n, _)| n.namespace().is_none()) {
            let fixed = ["type", "validation", "use-character-maps", "use-when", "expand-text"];
            let name = name.local_name();
            if fixed.contains(&name) || name.starts_with("default-") || name.starts_with("xpath-default-") {
                continue;
            }
            let value = self.template(elem, value, env)?;
            general.push(&value, Usage::Absorption);
        }
        let body = self.constructor(elem, env)?;
        general.push(&body, Usage::Absorption);
        Ok(self.result(elem, &general))
    }
}
