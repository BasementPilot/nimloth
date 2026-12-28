//! Compilation of the expressions that only XQuery has.

use std::collections::HashSet;
use std::sync::Arc;

use nimloth_functions::Collation;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{AtomicType, Error, NodeKind, QName, Result, namespaces};

use super::infer::Inference;
use super::ir::{Ir, IrKind, Lookup};
use super::types::{ItemKind, Max, StaticType};
use super::{Compiler, boxed};
use crate::ast::query::{
    Clause, ConstructorName, GroupingKey, Namespace, OrderKey, Part, QueryExpr, TypeCase, ValidationMode, Window,
    WindowCondition,
};
use crate::ast::{Expr, NodeTest};
use crate::eval::StaticPart;

/// More namespaces around a constructor take steps of their own.
pub(crate) const MANY_NAMESPACES: usize = 64;

/// A compiled expression of XQuery.
#[derive(Debug)]
pub(crate) enum QueryIr {
    /// A type error that is certain, in an expression whose errors are
    /// caught.
    Raise(Box<Error>),
    Flwor {
        clauses: Vec<ClauseIr>,
        body: Ir,
    },
    /// The same value each time that it is evaluated with the same start of its path, and the same variables. That
    /// expression is repeated here, so it is no child.
    Kept {
        id: u64,
        start: Ir,
        /// The variables that it has as well.
        variables: Vec<Ir>,
        expr: Ir,
        /// Whether evaluating it takes the same steps as without this.
        free: bool,
    },
    /// A comparison with nodes beside the context node.
    Beside(Box<BesideIr>),
    Checked {
        expr: Ir,
        ty: SequenceType,
        each: bool,
    },
    Switch {
        operand: Ir,
        cases: Vec<(Vec<Ir>, Ir)>,
        default: Ir,
    },
    Typeswitch {
        operand: Ir,
        cases: Vec<TypeCaseIr>,
    },
    Try {
        body: Ir,
        catches: Vec<CatchIr>,
    },
    Validate {
        how: ValidationMode,
        expr: Ir,
    },
    Element(Box<ElementIr>),
    Attribute {
        name: NameIr,
        value: Ir,
    },
    Document(Ir),
    Text(Ir),
    Comment(Ir),
    ProcessingInstruction {
        name: NameIr,
        value: Ir,
    },
    Namespace {
        prefix: NameIr,
        uri: Ir,
    },
    String(Vec<PartIr>),
}

/// `@id = preceding-sibling::a/@id`, where an index of the siblings can tell.
#[derive(Debug)]
pub(crate) struct BesideIr {
    pub key: super::ir::StepKey,
    pub axis: nimloth_xdm::node::Axis,
    pub test: NodeTest,
    /// What is compared of the other nodes, and with what.
    pub sides: super::ir::Sides,
    /// The comparison itself, of which the rest is a part.
    pub plain: Ir,
}

#[derive(Debug)]
pub(crate) struct TypeCaseIr {
    pub slot: Option<usize>,
    pub types: Option<Vec<SequenceType>>,
    pub body: Ir,
}

#[derive(Debug)]
pub(crate) struct CatchIr {
    pub names: Vec<NodeTest>,
    /// The slots of the variables in [`ERROR_VARIABLES`].
    pub slots: Vec<usize>,
    pub body: Ir,
}

/// What `catch` binds, in the namespace for errors (§3.17).
pub(crate) const ERROR_VARIABLES: [&str; 7] =
    ["code", "description", "value", "module", "line-number", "column-number", "additional"];

#[derive(Debug)]
pub(crate) struct ElementIr {
    pub name: NameIr,
    pub namespaces: Vec<Namespace>,
    /// The declarations around the constructor.
    pub offered: Arc<[Namespace]>,
    pub attributes: Vec<(QName, Vec<PartIr>)>,
    pub content: Vec<PartIr>,
    /// The static context of what is in it, if it declares namespaces.
    pub stat: Option<Arc<StaticPart>>,
}

#[derive(Debug)]
pub(crate) enum NameIr {
    Fixed(Box<QName>),
    Computed(Box<Ir>),
}

#[derive(Debug)]
pub(crate) enum PartIr {
    Text(Arc<str>),
    Enclosed(Ir),
    Node(Ir),
}

#[derive(Debug)]
pub(crate) enum ClauseIr {
    For {
        slot: usize,
        ty: Option<SequenceType>,
        allow_empty: bool,
        position: Option<usize>,
        input: Ir,
        lookup: Option<Box<Lookup>>,
    },
    Let {
        slot: usize,
        value: Ir,
    },
    Window(Box<WindowIr>),
    Where(Ir),
    Count(usize),
    GroupBy {
        keys: Vec<GroupKeyIr>,
        /// All variables of the tuples before.
        bound: Vec<usize>,
    },
    OrderBy {
        keys: Vec<OrderKeyIr>,
        bound: Vec<usize>,
    },
}

#[derive(Debug)]
pub(crate) struct WindowIr {
    pub sliding: bool,
    pub slot: usize,
    pub ty: Option<SequenceType>,
    pub input: Ir,
    pub start: ConditionIr,
    pub end: Option<ConditionIr>,
    pub only_end: bool,
}

#[derive(Debug)]
pub(crate) struct ConditionIr {
    /// The variables for the item, its position, and the items before and
    /// after it.
    pub current: Option<usize>,
    pub position: Option<usize>,
    pub previous: Option<usize>,
    pub next: Option<usize>,
    pub when: Ir,
}

#[derive(Debug)]
pub(crate) struct GroupKeyIr {
    pub slot: usize,
    pub ty: Option<SequenceType>,
    pub value: Option<Ir>,
    pub collation: Collation,
    /// Whether a later key has the same variable. Then this one does not
    /// count, as its variable cannot be seen.
    pub hidden: bool,
}

#[derive(Debug)]
pub(crate) struct OrderKeyIr {
    pub value: Ir,
    pub descending: bool,
    pub empty_greatest: bool,
    pub collation: Collation,
}

fn name_child(name: &NameIr) -> Option<&Ir> {
    match name {
        NameIr::Fixed(_) => None,
        NameIr::Computed(ir) => Some(ir),
    }
}

fn part_child(part: &PartIr) -> Option<&Ir> {
    match part {
        PartIr::Text(_) => None,
        PartIr::Enclosed(ir) | PartIr::Node(ir) => Some(ir),
    }
}

impl QueryIr {
    /// The direct children.
    pub fn children(&self) -> Vec<&Ir> {
        match self {
            QueryIr::Raise(_) => Vec::new(),
            QueryIr::Flwor { clauses, body } => clauses.iter().flat_map(ClauseIr::children).chain([body]).collect(),
            QueryIr::Checked { expr, .. } | QueryIr::Validate { expr, .. } | QueryIr::Kept { expr, .. } => vec![expr],
            QueryIr::Beside(beside) => vec![&beside.plain],
            QueryIr::Switch { operand, cases, default } => std::iter::once(operand)
                .chain(cases.iter().flat_map(|(operands, body)| operands.iter().chain([body])))
                .chain([default])
                .collect(),
            QueryIr::Typeswitch { operand, cases } => {
                std::iter::once(operand).chain(cases.iter().map(|c| &c.body)).collect()
            }
            QueryIr::Try { body, catches } => std::iter::once(body).chain(catches.iter().map(|c| &c.body)).collect(),
            QueryIr::Element(e) => name_child(&e.name)
                .into_iter()
                .chain(e.attributes.iter().flat_map(|(_, parts)| parts).filter_map(part_child))
                .chain(e.content.iter().filter_map(part_child))
                .collect(),
            QueryIr::Attribute { name, value }
            | QueryIr::ProcessingInstruction { name, value }
            | QueryIr::Namespace { prefix: name, uri: value } => name_child(name).into_iter().chain([value]).collect(),
            QueryIr::Document(value) | QueryIr::Text(value) | QueryIr::Comment(value) => vec![value],
            QueryIr::String(parts) => parts.iter().filter_map(part_child).collect(),
        }
    }

    /// What it is called in `--explain`.
    pub fn label(&self) -> String {
        match self {
            QueryIr::Raise(e) => format!("raise {}", e.code().local_name()),
            QueryIr::Flwor { clauses, .. } => {
                let names: Vec<&str> = clauses.iter().map(ClauseIr::label).collect();
                format!("flwor ({})", names.join(", "))
            }
            QueryIr::Kept { .. } => "kept".into(),
            QueryIr::Beside(_) => "beside".into(),
            QueryIr::Checked { ty, each, .. } => format!("{}type {ty}", if *each { "item " } else { "" }),
            QueryIr::Switch { cases, .. } => format!("switch ({} cases)", cases.len()),
            QueryIr::Typeswitch { cases, .. } => format!("typeswitch ({} cases)", cases.len()),
            QueryIr::Try { .. } => "try".into(),
            QueryIr::Validate { .. } => "validate".into(),
            QueryIr::Element(e) => format!("element{}", fixed_name(&e.name)),
            QueryIr::Attribute { name, .. } => format!("attribute{}", fixed_name(name)),
            QueryIr::ProcessingInstruction { name, .. } => format!("processing-instruction{}", fixed_name(name)),
            QueryIr::Namespace { prefix, .. } => format!("namespace{}", fixed_name(prefix)),
            QueryIr::Document(_) => "document".into(),
            QueryIr::Text(_) => "text".into(),
            QueryIr::Comment(_) => "comment".into(),
            QueryIr::String(_) => "string constructor".into(),
        }
    }
}

fn fixed_name(name: &NameIr) -> String {
    match name {
        NameIr::Fixed(name) => format!(" {}", name.lexical()),
        NameIr::Computed(_) => String::new(),
    }
}

impl ClauseIr {
    fn children(&self) -> Vec<&Ir> {
        match self {
            ClauseIr::For { input, .. } => vec![input],
            ClauseIr::Let { value, .. } => vec![value],
            ClauseIr::Window(w) => {
                [Some(&w.input), Some(&w.start.when), w.end.as_ref().map(|e| &e.when)].into_iter().flatten().collect()
            }
            ClauseIr::Where(condition) => vec![condition],
            ClauseIr::Count(_) => Vec::new(),
            ClauseIr::GroupBy { keys, .. } => keys.iter().filter_map(|k| k.value.as_ref()).collect(),
            ClauseIr::OrderBy { keys, .. } => keys.iter().map(|k| &k.value).collect(),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            ClauseIr::For { .. } => "for",
            ClauseIr::Let { .. } => "let",
            ClauseIr::Window(w) if w.sliding => "sliding window",
            ClauseIr::Window(_) => "tumbling window",
            ClauseIr::Where(_) => "where",
            ClauseIr::Count(_) => "count",
            ClauseIr::GroupBy { .. } => "group by",
            ClauseIr::OrderBy { .. } => "order by",
        }
    }
}

impl Compiler<'_> {
    #[inline(never)]
    pub(super) fn query(&mut self, expr: &QueryExpr) -> Result<IrKind> {
        let ir = match expr {
            QueryExpr::Flwor { clauses, body } => self.flwor(clauses, body)?,
            QueryExpr::Checked { expr, ty, each } => {
                QueryIr::Checked { expr: self.compile(expr)?, ty: ty.clone(), each: *each }
            }
            QueryExpr::Switch { operand, cases, default } => self.switch(operand, cases, default)?,
            QueryExpr::Typeswitch { operand, cases } => self.typeswitch(operand, cases)?,
            QueryExpr::Try { body, catches } => self.try_catch(body, catches)?,
            QueryExpr::Validate { how, expr } => QueryIr::Validate { how: how.clone(), expr: self.compile(expr)? },
            QueryExpr::Element { name, namespaces, attributes, content } => {
                self.element(name, namespaces, attributes, content)?
            }
            QueryExpr::Attribute { name, value } => {
                QueryIr::Attribute { name: self.constructor_name(name)?, value: self.compile(value)? }
            }
            QueryExpr::Document(value) => QueryIr::Document(self.compile(value)?),
            QueryExpr::Text(value) => QueryIr::Text(self.compile(value)?),
            QueryExpr::Comment(value) => QueryIr::Comment(self.compile(value)?),
            QueryExpr::ProcessingInstruction { name, value } => {
                QueryIr::ProcessingInstruction { name: self.constructor_name(name)?, value: self.compile(value)? }
            }
            QueryExpr::Namespace { prefix, uri } => {
                QueryIr::Namespace { prefix: self.constructor_name(prefix)?, uri: self.compile(uri)? }
            }
            QueryExpr::String(parts) => QueryIr::String(self.parts(parts)?),
        };
        Ok(IrKind::Query(Box::new(ir)))
    }

    fn compile_all(&mut self, exprs: &[Expr]) -> Result<Vec<Ir>> {
        exprs.iter().map(|e| self.compile(e)).collect()
    }

    fn parts(&mut self, parts: &[Part]) -> Result<Vec<PartIr>> {
        parts
            .iter()
            .map(|part| {
                Ok(match part {
                    Part::Text(text) => PartIr::Text(Arc::clone(text)),
                    Part::Enclosed(expr) => PartIr::Enclosed(self.compile(expr)?),
                    Part::Node(expr) => PartIr::Node(self.compile(expr)?),
                })
            })
            .collect()
    }

    fn constructor_name(&mut self, name: &ConstructorName) -> Result<NameIr> {
        Ok(match name {
            ConstructorName::Fixed(name) => NameIr::Fixed(name.clone()),
            ConstructorName::Computed(expr) => NameIr::Computed(boxed(self.compile(expr)?)),
        })
    }

    /// An element constructor. Its namespace declarations count for all
    /// expressions in it (§3.9.1.2).
    fn element(
        &mut self,
        name: &ConstructorName,
        namespaces: &[Namespace],
        attributes: &[(QName, Vec<Part>)],
        content: &[Part],
    ) -> Result<QueryIr> {
        let name = self.constructor_name(name)?;
        let before = self.declared.len();
        if self.declared.len() > MANY_NAMESPACES {
            self.budget.spend_items(self.declared.len())?;
        }
        let offered = match &self.offered {
            Some(offered) if namespaces.is_empty() => Arc::clone(offered),
            _ => self.offered_beside(namespaces),
        };
        self.offered = namespaces.is_empty().then(|| Arc::clone(&offered));
        let mut outer = None;
        if !namespaces.is_empty() {
            self.declared.extend(namespaces.iter().cloned());
            let mut part = (*self.stat).clone();
            for (prefix, uri) in namespaces {
                match prefix {
                    Some(prefix) if uri.is_empty() => {
                        part.namespaces.remove(&**prefix);
                    }
                    Some(prefix) => {
                        part.namespaces.insert(prefix.to_string(), uri.to_string());
                    }
                    None => part.default_element_namespace = Some(uri.to_string()).filter(|u| !u.is_empty()),
                }
            }
            outer = Some(std::mem::replace(&mut self.stat, Arc::new(part)));
        }
        let result = self.element_parts(attributes, content);
        if !namespaces.is_empty() {
            self.declared.truncate(before);
            self.offered = None;
        }
        let stat = outer.map(|outer| std::mem::replace(&mut self.stat, outer));
        let (attributes, content) = result?;
        let namespaces = namespaces.to_vec();
        Ok(QueryIr::Element(Box::new(ElementIr { name, namespaces, offered, attributes, content, stat })))
    }

    /// The namespaces of the constructors around an element, except for the prefixes that it declares itself.
    fn offered_beside(&self, namespaces: &[Namespace]) -> Arc<[Namespace]> {
        let mut offered: Vec<Namespace> = Vec::new();
        let mut known: HashSet<&Option<Arc<str>>> = namespaces.iter().map(|(p, _)| p).collect();
        for (prefix, uri) in self.declared.iter().rev() {
            if known.insert(prefix) {
                offered.push((prefix.clone(), Arc::clone(uri)));
            }
        }
        offered.retain(|(_, uri)| !uri.is_empty());
        offered.into()
    }

    #[allow(clippy::type_complexity)]
    fn element_parts(
        &mut self,
        attributes: &[(QName, Vec<Part>)],
        content: &[Part],
    ) -> Result<(Vec<(QName, Vec<PartIr>)>, Vec<PartIr>)> {
        let attributes = attributes
            .iter()
            .map(|(name, parts)| Ok((name.clone(), self.parts(parts)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok((attributes, self.parts(content)?))
    }

    fn switch(&mut self, operand: &Expr, cases: &[(Vec<Expr>, Expr)], default: &Expr) -> Result<QueryIr> {
        let operand = self.compile(operand)?;
        let cases = cases
            .iter()
            .map(|(operands, body)| Ok((self.compile_all(operands)?, self.compile(body)?)))
            .collect::<Result<_>>()?;
        Ok(QueryIr::Switch { operand, cases, default: self.compile(default)? })
    }

    fn typeswitch(&mut self, operand: &Expr, cases: &[TypeCase]) -> Result<QueryIr> {
        let operand = self.compile(operand)?;
        let mut out = Vec::with_capacity(cases.len());
        for case in cases {
            let types = case.types.clone();
            out.push(match &case.var {
                Some(var) => {
                    self.bind(var, |c, slot| Ok(TypeCaseIr { slot: Some(slot), types, body: c.compile(&case.body)? }))?
                }
                None => TypeCaseIr { slot: None, types, body: self.compile(&case.body)? },
            });
        }
        Ok(QueryIr::Typeswitch { operand, cases: out })
    }

    fn try_catch(&mut self, body: &Expr, catches: &[(Vec<NodeTest>, Expr)]) -> Result<QueryIr> {
        let body = self.compile(body)?;
        let mut out = Vec::with_capacity(catches.len());
        for (names, handler) in catches {
            let scopes = self.frame().scopes.len();
            let variable = |name: &&str| QName::with_prefix(Some("err"), Some(namespaces::ERR), name);
            let slots = ERROR_VARIABLES.iter().map(|name| self.declare(&variable(name))).collect();
            let body = self.compile(handler);
            self.frame().scopes.truncate(scopes);
            out.push(CatchIr { names: names.clone(), slots, body: body? });
        }
        Ok(QueryIr::Try { body, catches: out })
    }

    fn flwor(&mut self, clauses: &[Clause], body: &Expr) -> Result<QueryIr> {
        let scopes = self.frame().scopes.len();
        let result = self.flwor_parts(clauses, body, scopes);
        self.frame().scopes.truncate(scopes);
        let (clauses, body) = result?;
        Ok(QueryIr::Flwor { clauses, body })
    }

    /// The slots of the variables that were declared since `scopes`.
    fn bound(&mut self, scopes: usize) -> Vec<usize> {
        self.frame().scopes.iter().skip(scopes).map(|(_, slot)| *slot).collect()
    }

    fn flwor_parts(&mut self, clauses: &[Clause], body: &Expr, scopes: usize) -> Result<(Vec<ClauseIr>, Ir)> {
        let mut out = Vec::with_capacity(clauses.len());
        for clause in clauses {
            out.push(match clause {
                Clause::For { var, ty, allow_empty, position, input } => {
                    let input = self.compile(input)?;
                    let slot = self.declare(var);
                    let position = position.as_ref().map(|p| self.declare(p));
                    ClauseIr::For { slot, ty: ty.clone(), allow_empty: *allow_empty, position, input, lookup: None }
                }
                Clause::Let { var, value } => {
                    let value = self.compile(value)?;
                    ClauseIr::Let { slot: self.declare(var), value }
                }
                Clause::Window(window) => ClauseIr::Window(Box::new(self.window(window)?)),
                Clause::Where(condition) => ClauseIr::Where(self.compile(condition)?),
                Clause::Count(var) => ClauseIr::Count(self.declare(var)),
                Clause::GroupBy(keys) => {
                    let bound = self.bound(scopes);
                    let mut compiled = Vec::with_capacity(keys.len());
                    for (i, key) in keys.iter().enumerate() {
                        let hidden = keys[i + 1..].iter().any(|later| later.var == key.var);
                        compiled.push(GroupKeyIr { hidden, ..self.group_key(key, scopes)? });
                    }
                    let keys = compiled;
                    ClauseIr::GroupBy { keys, bound }
                }
                Clause::OrderBy(keys) => {
                    let bound = self.bound(scopes);
                    ClauseIr::OrderBy { keys: keys.iter().map(|k| self.order_key(k)).collect::<Result<_>>()?, bound }
                }
            });
        }
        super::keys::join_clauses(&mut out);
        Ok((out, self.compile(body)?))
    }

    fn collation(&self, uri: Option<&Arc<str>>) -> Result<Collation> {
        match uri {
            Some(uri) => self.context.collation(uri).map_err(|e| Error::new("XQST0076", e.message().to_owned())),
            None => Ok(self.stat.collation.clone().unwrap_or(Collation::Codepoint)),
        }
    }

    /// A grouping key. Its variable is one of the same expression, or a new
    /// one (§3.12.7).
    fn group_key(&mut self, key: &GroupingKey, scopes: usize) -> Result<GroupKeyIr> {
        let collation = self.collation(key.collation.as_ref())?;
        let (slot, value) = match &key.value {
            Some(value) => {
                let value = self.compile(value)?;
                (self.declare(&key.var), Some(value))
            }
            None => {
                let own = self.frame().scopes.iter().enumerate().rev().find(|(_, (name, _))| *name == key.var);
                match own {
                    Some((i, (_, slot))) if i >= scopes => (*slot, None),
                    _ => {
                        let message = format!("the grouping variable ${} is not one of the expression", key.var);
                        return Err(Error::new("XQST0094", message));
                    }
                }
            }
        };
        Ok(GroupKeyIr { slot, ty: key.ty.clone(), value, collation, hidden: false })
    }

    fn order_key(&mut self, key: &OrderKey) -> Result<OrderKeyIr> {
        Ok(OrderKeyIr {
            value: self.compile(&key.value)?,
            descending: key.descending,
            empty_greatest: key.empty_greatest,
            collation: self.collation(key.collation.as_ref())?,
        })
    }

    /// A window clause. The variables of its start are in scope for its end,
    /// and that of the window itself only after the clause.
    fn window(&mut self, window: &Window) -> Result<WindowIr> {
        let input = self.compile(&window.input)?;
        let start = self.window_condition(&window.start)?;
        let end = window.end.as_ref().map(|end| self.window_condition(end)).transpose()?;
        Ok(WindowIr {
            sliding: window.sliding,
            slot: self.declare(&window.var),
            ty: window.ty.clone(),
            input,
            start,
            end,
            only_end: window.only_end,
        })
    }

    fn window_condition(&mut self, condition: &WindowCondition) -> Result<ConditionIr> {
        let mut slot = |name: &Option<QName>| name.as_ref().map(|name| self.declare(name));
        let current = slot(&condition.current);
        let position = slot(&condition.position);
        let previous = slot(&condition.previous);
        let next = slot(&condition.next);
        Ok(ConditionIr { current, position, previous, next, when: self.compile(&condition.when)? })
    }
}

impl Inference<'_> {
    /// Infers the types in an expression of XQuery.
    #[inline(never)]
    pub(super) fn query(&mut self, ir: &mut QueryIr, focus: Option<&ItemKind>) -> Result<StaticType> {
        let node = |kind| StaticType::one(ItemKind::Node(kind));
        Ok(match ir {
            QueryIr::Raise(_) => StaticType::any(),
            QueryIr::Flwor { clauses, body } => {
                let loops = self.loops;
                let clauses = clauses.iter_mut().try_for_each(|clause| self.clause(clause, focus));
                let visited = clauses.and_then(|()| self.visit(body, focus));
                self.loops = loops;
                visited?;
                StaticType::many(body.ty.item.clone())
            }
            // Made here, when the types in it were known.
            QueryIr::Beside(_) => StaticType::boolean(),
            QueryIr::Kept { start, expr, .. } => {
                self.visit(start, focus)?;
                self.visit(expr, focus)?;
                expr.ty.clone()
            }
            QueryIr::Checked { expr, ty, each } => {
                self.visit(expr, focus)?;
                let declared = StaticType::of_sequence_type(ty);
                if *each { StaticType { item: declared.item, ..expr.ty.clone() } } else { declared }
            }
            QueryIr::Switch { operand, cases, default } => {
                self.visit(operand, focus)?;
                for (operands, body) in cases.iter_mut() {
                    for operand in operands {
                        self.visit(operand, focus)?;
                    }
                    self.visit(body, focus)?;
                }
                self.visit(default, focus)?;
                cases.iter().fold(default.ty.clone(), |ty, (_, body)| ty.union(&body.ty))
            }
            QueryIr::Typeswitch { operand, cases } => {
                self.visit(operand, focus)?;
                let mut result: Option<StaticType> = None;
                for case in cases {
                    if let Some(slot) = case.slot {
                        let ty = match case.types.as_deref() {
                            Some([ty]) => StaticType::of_sequence_type(ty),
                            Some(_) => StaticType::any(),
                            None => operand.ty.clone(),
                        };
                        self.set_variable(slot, ty);
                    }
                    self.visit(&mut case.body, focus)?;
                    let ty = case.body.ty.clone();
                    result = Some(result.map_or(ty.clone(), |r| r.union(&ty)));
                }
                result.unwrap_or_else(StaticType::any)
            }
            QueryIr::Try { body, catches } => {
                self.deferred += 1;
                let result = self.visit(body, focus);
                self.deferred -= 1;
                result?;
                let mut ty = body.ty.clone();
                for catch in catches {
                    for slot in &catch.slots {
                        self.set_variable(*slot, StaticType::any());
                    }
                    self.visit(&mut catch.body, focus)?;
                    ty = ty.union(&catch.body.ty);
                }
                ty
            }
            QueryIr::Validate { expr, .. } => {
                self.visit(expr, focus)?;
                StaticType::one(ItemKind::AnyNode)
            }
            QueryIr::Element(element) => {
                self.name(&mut element.name, focus)?;
                for (_, parts) in &mut element.attributes {
                    self.parts(parts, focus)?;
                }
                self.parts(&mut element.content, focus)?;
                node(NodeKind::Element)
            }
            QueryIr::Attribute { name, value } => {
                self.name(name, focus)?;
                self.visit(value, focus)?;
                node(NodeKind::Attribute)
            }
            QueryIr::ProcessingInstruction { name, value } => {
                self.name(name, focus)?;
                self.visit(value, focus)?;
                node(NodeKind::ProcessingInstruction)
            }
            QueryIr::Namespace { prefix, uri } => {
                self.name(prefix, focus)?;
                self.visit(uri, focus)?;
                node(NodeKind::Namespace)
            }
            QueryIr::Document(value) => {
                self.visit(value, focus)?;
                node(NodeKind::Document)
            }
            QueryIr::Text(value) => {
                self.visit(value, focus)?;
                StaticType::optional(ItemKind::Node(NodeKind::Text))
            }
            QueryIr::Comment(value) => {
                self.visit(value, focus)?;
                node(NodeKind::Comment)
            }
            QueryIr::String(parts) => {
                self.parts(parts, focus)?;
                StaticType::atomic(AtomicType::String)
            }
        })
    }

    fn name(&mut self, name: &mut NameIr, focus: Option<&ItemKind>) -> Result<()> {
        match name {
            NameIr::Fixed(_) => Ok(()),
            NameIr::Computed(ir) => self.visit(ir, focus),
        }
    }

    fn parts(&mut self, parts: &mut [PartIr], focus: Option<&ItemKind>) -> Result<()> {
        for part in parts {
            if let PartIr::Enclosed(ir) | PartIr::Node(ir) = part {
                self.visit(ir, focus)?;
            }
        }
        Ok(())
    }

    fn clause(&mut self, clause: &mut ClauseIr, focus: Option<&ItemKind>) -> Result<()> {
        let integer = || StaticType::atomic(AtomicType::Integer);
        match clause {
            ClauseIr::For { slot, allow_empty, position, input, lookup, .. } => {
                self.visit(input, focus)?;
                let item = input.ty.item.clone();
                self.lookup(lookup, &item, focus);
                self.loops += 1;
                self.set_variable(*slot, if *allow_empty { StaticType::optional(item) } else { StaticType::one(item) });
                if let Some(position) = position {
                    self.set_variable(*position, integer());
                }
            }
            ClauseIr::Let { slot, value } => {
                self.visit(value, focus)?;
                self.set_variable(*slot, value.ty.clone());
            }
            ClauseIr::Window(window) => {
                self.visit(&mut window.input, focus)?;
                let item = window.input.ty.item.clone();
                self.loops += 1;
                for condition in std::iter::once(&mut window.start).chain(&mut window.end) {
                    for slot in [condition.current, condition.previous, condition.next].into_iter().flatten() {
                        self.set_variable(slot, StaticType::optional(item.clone()));
                    }
                    if let Some(slot) = condition.position {
                        self.set_variable(slot, integer());
                    }
                    self.visit(&mut condition.when, focus)?;
                }
                self.set_variable(window.slot, StaticType::many(item));
            }
            ClauseIr::Where(condition) => self.visit(condition, focus)?,
            ClauseIr::Count(slot) => self.set_variable(*slot, integer()),
            ClauseIr::GroupBy { keys, bound } => {
                for key in keys.iter_mut() {
                    if let Some(value) = &mut key.value {
                        self.visit(value, focus)?;
                        self.set_variable(key.slot, value.ty.clone());
                    }
                }
                // Up to here, the variables have the values before the clause.
                for key in keys.iter() {
                    self.set_variable(key.slot, StaticType::optional(ItemKind::AnyAtomic));
                }
                // The other variables have the values of all tuples of their
                // group.
                for slot in bound.iter().filter(|slot| keys.iter().all(|k| k.slot != **slot)) {
                    if let Some(ty) = self.variables.get_mut(*slot).filter(|ty| ty.max != Max::Zero) {
                        ty.max = Max::Many;
                    }
                }
            }
            ClauseIr::OrderBy { keys, .. } => {
                for key in keys {
                    self.visit(&mut key.value, focus)?;
                }
            }
        }
        Ok(())
    }
}
