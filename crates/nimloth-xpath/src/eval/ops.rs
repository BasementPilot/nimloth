//! Evaluation of individual expression kinds (one method per IR variant).

use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp, arithmetic, cast, cast_from_str, negate, value_compare};
use nimloth_xdm::budget::number_cost;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{AtomicType, AtomicValue, Error, ErrorCategory, Item, Node, Result, Sequence, WorkBudget};

use super::{Evaluator, Focus, compare, index, path};
use crate::ast::CastTarget;
use crate::compile::infer::reads_size;
use crate::compile::ir::{Compatibility, Ir, IrKind, Lookup, NodeComparison, SetOp, StepKey};
use crate::compile::keys::goes_beside;

type Value = Result<Sequence>;

/// Operands of `,` with so many items are not copied.
const LONG: usize = 64;

/// `fn:number`
pub(super) fn number(value: &AtomicValue) -> AtomicValue {
    cast(value.plain(), AtomicType::Double).unwrap_or(AtomicValue::Double(f64::NAN))
}

/// The same for a node without type. Its value needs no memory.
pub(super) fn number_of_node(node: &Node, budget: &WorkBudget) -> Result<AtomicValue> {
    let text = node.string_value_cow_within(budget)?;
    budget.spend(1)?;
    budget.spend_text(text.len())?;
    Ok(cast_from_str(&text, AtomicType::Double).unwrap_or(AtomicValue::Double(f64::NAN)))
}

impl Evaluator<'_> {
    #[inline(never)]
    pub(super) fn context_item(focus: Option<&Focus>) -> Value {
        focus.map(|f| Sequence::one(f.item.clone())).ok_or_else(|| Error::new("XPDY0002", "the context item is absent"))
    }

    #[inline(never)]
    pub(super) fn sequence(&mut self, items: &[Ir], focus: Option<&Focus>) -> Value {
        let mut long = Sequence::empty();
        let mut out = Vec::new();
        for item in items {
            let value = self.eval(item, focus)?;
            if value.len() < LONG {
                self.append(&mut out, &value)?;
                self.check_length(long.len() + out.len())?;
                continue;
            }
            self.spend(value.len())?;
            long = long.followed_by(Sequence::from_vec(std::mem::take(&mut out))).followed_by(value);
            self.check_length(long.len())?;
        }
        Ok(long.followed_by(Sequence::from_vec(out)))
    }

    #[inline(never)]
    pub(super) fn call_expression(
        &mut self,
        function: &std::sync::Arc<nimloth_functions::FunctionDefinition>,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Value {
        if let Some(result) = self.call_on_range(function, args, focus)? {
            return Ok(result);
        }
        if let ([arg], Some(nimloth_xdm::namespaces::FN)) = (args, function.name().namespace()) {
            if let Some(result) = self.call_without_all(function, arg, focus)? {
                return Ok(result);
            }
        }
        self.call(function, args, focus)
    }

    /// The results of functions that do not need all items of their argument at
    /// the same time. It is apart from the above, so that nested calls of
    /// functions need less of the stack.
    #[inline(never)]
    fn call_without_all(
        &mut self,
        function: &std::sync::Arc<nimloth_functions::FunctionDefinition>,
        arg: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Sequence>> {
        // exists/empty stop at the first item, boolean/not over a path at the
        // first node.
        let known = match function.name().local_name() {
            "exists" => self.nonempty(arg, focus)?,
            "empty" => self.nonempty(arg, focus)?.map(|b| !b),
            "boolean" => self.nonempty_path(arg, focus)?,
            "not" => self.nonempty_path(arg, focus)?.map(|b| !b),
            "count" => match self.count_nodes(arg, focus)? {
                Some(count) => return Ok(Some(Sequence::from(AtomicValue::from(count)))),
                None => None,
            },
            "head" => match self.first_items(arg, focus, 1)? {
                Some(items) => return Ok(Some(Sequence::from_vec(items))),
                None => None,
            },
            _ => None,
        };
        match known {
            Some(known) => Ok(Some(Sequence::from(known))),
            None if self.reads(arg, focus)? => self.aggregate(function, arg, focus),
            None => Ok(None),
        }
    }

    #[inline(never)]
    pub(super) fn filter(&mut self, base: &Ir, predicate: &Ir, key: Option<&StepKey>, focus: Option<&Focus>) -> Value {
        if let Some(found) = self.keyed_items(base, predicate, key, focus)? {
            return self.all_filtered(found);
        }
        if let Some(item) = self.item_of_range(base, predicate, focus)? {
            return Ok(item);
        }
        if let Some(items) = self.selected_items(base, predicate, focus)? {
            return Ok(items);
        }
        // `(path)[3]` and `(path)[position() < 4]` need only a prefix.
        let needed = match predicate.kind {
            IrKind::LocalVar { .. } => path::selected_position(&self.eval(predicate, None)?).flatten(),
            // What is behind the place is not read.
            IrKind::ExternalVar { .. } if self.may_read() => self.position_in(predicate)?.flatten(),
            _ => path::needed_prefix(predicate),
        };
        if let Some(needed) = needed {
            if let Some(items) = self.first_items(base, focus, needed)? {
                return Ok(Sequence::from_vec(self.apply_predicate(items, predicate)?));
            }
        }
        if matches!(base.kind, IrKind::Range(..)) && !path::selects_position(predicate) {
            let mut out = Vec::new();
            self.visit_filtered(base, predicate, focus, &mut |ev, item| {
                out.push(item);
                ev.check_length(out.len()).map(|()| false)
            })?;
            return Ok(Sequence::from_vec(out));
        }
        let items = self.eval(base, focus)?;
        if let Some(part) = self.part(&items, predicate)? {
            return Ok(part);
        }
        let items = items.to_vec();
        self.spend(items.len())?;
        Ok(Sequence::from_vec(self.apply_predicate(items, predicate)?))
    }

    /// The number of nodes that a path selects, without collecting them.
    #[inline(never)]
    fn count_nodes(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<usize>> {
        if let IrKind::Path { lhs, rhs } = &ir.kind {
            if let Some(count) = self.count_behind(lhs, rhs, focus)? {
                return Ok(Some(count));
            }
        }
        if let Some(count) = self.count_preceding(ir, focus)? {
            return Ok(Some(count));
        }
        if let Some(count) = self.count_beside(ir, focus)? {
            return Ok(Some(count));
        }
        let before = self.env.budget.spent();
        let mut count = 0;
        let visited = self.visit_path(ir, focus, path::Visit::Distinct, &mut |_, _| {
            count += 1;
            Ok(false)
        })?;
        if visited.is_none() {
            if !self.reads(ir, focus)? {
                return Ok(None);
            }
            self.visit_items(ir, focus, &mut |_, _| {
                count += 1;
                Ok(false)
            })?;
        }
        self.note_count(ir, focus, self.env.budget.spent() - before);
        self.check_length(count)?;
        Ok(Some(count))
    }

    /// The same for `$node/preceding-sibling::*` and other steps beside a node, which there are lists for.
    #[inline(never)]
    fn count_behind(&mut self, lhs: &Ir, step: &Ir, focus: Option<&Focus>) -> Result<Option<usize>> {
        let fits = match &step.kind {
            IrKind::Step { axis, predicates, .. } => goes_beside(*axis) && predicates.is_empty(),
            _ => false,
        };
        if !fits || !matches!(lhs.kind, IrKind::LocalVar { .. }) || self.may_read() {
            return Ok(None);
        }
        match self.eval(lhs, focus)?.as_slice() {
            [item @ Item::Node(_)] => self.count_nodes(step, Some(&Focus { item: item.clone(), position: 1, size: 1 })),
            _ => Ok(None),
        }
    }

    /// The items at the places that a predicate names without a look at the items.
    #[inline(never)]
    fn part(&mut self, items: &Sequence, predicate: &Ir) -> Result<Option<Sequence>> {
        // `$items[$i]`: the value does not depend on the item.
        let position = match path::position_variable(predicate) {
            Some(variable) => self.position_in(variable)?,
            None => path::constant_position(predicate),
        };
        if let Some(position) = position {
            return Ok(Some(position.map_or_else(Sequence::empty, |p| items.slice(p - 1, p))));
        }
        if path::is_last(predicate) {
            // The steps for asking for each item.
            self.spend(items.len().saturating_mul(3))?;
            return Ok(Some(items.last().map_or_else(Sequence::empty, |item| Sequence::one(item.clone()))));
        }
        // `$items[position() > 1]`
        if let Some((skip, take)) = path::position_window(predicate) {
            let part = items.slice(skip, take.map_or(usize::MAX, |take| skip.saturating_add(take)));
            if part.len() < items.len() && part.identity().is_some() {
                self.spend(part.len())?;
            }
            return Ok(Some(part));
        }
        Ok(None)
    }

    #[inline(never)]
    pub(super) fn simple_map(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Value {
        let mut out = Vec::new();
        let needs_size = !self.may_read() || reads_size(rhs);
        self.visit_focused(lhs, focus, needs_size, &mut |ev, f| {
            let value = ev.eval(rhs, Some(&f))?;
            ev.append(&mut out, &value).map(|()| false)
        })?;
        Ok(Sequence::from_vec(out))
    }

    #[inline(never)]
    pub(super) fn or(&mut self, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        Ok(Sequence::from(self.ebv(a, focus)? || self.ebv(b, focus)?))
    }

    #[inline(never)]
    pub(super) fn and(&mut self, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        Ok(Sequence::from(self.ebv(a, focus)? && self.ebv(b, focus)?))
    }

    /// The namespace for a prefix, or for names without one.
    pub(super) fn namespace(&self, prefix: Option<&str>) -> Option<String> {
        match prefix {
            Some(p) => self.stat.namespaces.get(p).cloned(),
            None => self.stat.default_element_namespace.clone(),
        }
    }

    fn comparison_limits(&self) -> compare::Limits<'_> {
        compare::Limits { budget: self.env.budget, max_sequence_length: self.env.limits.max_sequence_length }
    }

    #[inline(never)]
    pub(super) fn general_comparison(&mut self, op: ComparisonOp, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        // What is read is compared while it is read.
        let (a, b) = if self.may_read() { (a.unkept(), b.unkept()) } else { (a, b) };
        if let Some(result) = self.compare_with_range(op, a, b, focus)? {
            return Ok(Sequence::from(result));
        }
        if self.reads(a, focus)? {
            let r = self.eval(b, focus)?;
            return self.compare_reading(a, focus, &mut |ev, l| ev.compare_all(op, l, &r)).map(Sequence::from);
        }
        let l = self.eval_operand(a, focus)?;
        if l.is_empty() {
            return Ok(Sequence::from(false));
        }
        if self.reads(b, focus)? {
            return self.compare_reading(b, focus, &mut |ev, r| ev.compare_all(op, &l, r)).map(Sequence::from);
        }
        let r = self.eval_operand(b, focus)?;
        if op == ComparisonOp::Eq && self.stat.collation.is_none() {
            if let Some(result) = self.look_up(&l, &r)? {
                return Ok(Sequence::from(result));
            }
        }
        self.compare_all(op, &l, &r).map(Sequence::from)
    }

    /// Whether a comparison holds for any pair of items.
    fn compare_all(&self, op: ComparisonOp, l: &Sequence, r: &Sequence) -> Result<bool> {
        compare::general(
            op,
            l,
            r,
            self.env.implicit_timezone,
            self.stat.collation.as_ref(),
            self.comparison_limits(),
            &|prefix| self.namespace(prefix),
        )
    }

    /// `=` for a short and a long operand, if there is an index for the long one.
    #[inline(never)]
    fn look_up(&self, l: &Sequence, r: &Sequence) -> Result<Option<bool>> {
        let (short, long) = if l.len() <= r.len() { (l, r) } else { (r, l) };
        if short.is_empty() || long.len() < index::MIN_LENGTH {
            return Ok(None);
        }
        let limits = self.comparison_limits();
        let many = short.len() >= index::MIN_LENGTH;
        self.env.documents.indexes.contains(long, many, || limits.atomize(short), self.env.budget)
    }

    /// A general comparison with the rules of XPath 1.0 (§3.7.2).
    #[inline(never)]
    pub(super) fn compatible_comparison(&mut self, op: ComparisonOp, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let l = self.eval(a, focus)?;
        let r = self.eval(b, focus)?;
        let boolean =
            |s: &Sequence| matches!(s.as_slice(), [Item::Atomic(a)] if matches!(a.plain(), AtomicValue::Boolean(_)));
        if boolean(&l) || boolean(&r) {
            let truth = |s: &Sequence| s.effective_boolean_value().map(|b| AtomicValue::Double(f64::from(u8::from(b))));
            let (l, r) = (truth(&l)?, truth(&r)?);
            return value_compare(&l, &r, op, 0).map(Sequence::from);
        }
        if op == ComparisonOp::Eq && self.stat.collation.is_none() && !self.may_read() {
            if let Some(result) = self.look_up(&l, &r)? {
                return Ok(Sequence::from(result));
            }
        }
        let equality = matches!(op, ComparisonOp::Eq | ComparisonOp::Ne);
        let (left, right) = (self.atomize(&l)?, self.atomize(&r)?);
        let tz = self.env.implicit_timezone;
        // Most comparisons are of two values.
        if let ([a], [b]) = (&*left, &*right) {
            if !equality || a.is_numeric() || b.is_numeric() {
                self.spend(1)?;
                let (a, b) = (number(a), number(b));
                self.env.budget.spend(number_cost(&a, &b))?;
                return value_compare(&a, &b, op, tz).map(Sequence::from);
            }
        }
        // Each value is converted once, if at all.
        let mut numbers = None;
        for a in &left {
            let mut converted = None;
            for (i, b) in right.iter().enumerate() {
                self.spend(1)?;
                let numeric = !equality || a.is_numeric() || b.is_numeric();
                let holds = if numeric {
                    let a = converted.get_or_insert_with(|| number(a));
                    let numbers = numbers.get_or_insert_with(|| right.iter().map(number).collect::<Vec<_>>());
                    let Some(b) = numbers.get(i) else { continue };
                    self.env.budget.spend(number_cost(a, b))?;
                    value_compare(a, b, op, tz)?
                } else {
                    let (a, b) = (Sequence::from(a.clone()), Sequence::from(b.clone()));
                    let resolve = |prefix: Option<&str>| self.namespace(prefix);
                    compare::general(op, &a, &b, tz, self.stat.collation.as_ref(), self.comparison_limits(), &resolve)?
                };
                if holds {
                    return Ok(Sequence::from(true));
                }
            }
        }
        Ok(Sequence::from(false))
    }

    /// The conversions of operands in the mode for XPath 1.0.
    #[inline(never)]
    pub(super) fn compatible(&mut self, rule: Compatibility, operand: &Ir, focus: Option<&Focus>) -> Value {
        let value = self.eval(operand, focus)?;
        let first = value.first().cloned();
        Ok(match (rule, first) {
            (Compatibility::First, first) => first.map(Sequence::one).unwrap_or_default(),
            (Compatibility::String, None) => Sequence::from(""),
            (Compatibility::String, Some(Item::Atomic(value))) => {
                let value = value.to_xs_string();
                self.env.budget.spend_text(value.as_str().map_or(0, str::len))?;
                Sequence::from(value)
            }
            (Compatibility::String, Some(item)) => Sequence::from(&*item.string_value_cow_within(self.env.budget)?),
            (Compatibility::Number, Some(Item::Node(node)))
                if self.env.limits.max_sequence_length > 0 && !node.document().is_typed() =>
            {
                Sequence::from(number_of_node(&node, self.env.budget)?)
            }
            (Compatibility::Number, first) => {
                let atom = match first {
                    Some(item) => self.atomize(&Sequence::one(item))?.into_iter().next(),
                    None => None,
                };
                Sequence::from(atom.as_ref().map_or(AtomicValue::Double(f64::NAN), number))
            }
        })
    }

    #[inline(never)]
    pub(super) fn value_comparison(&mut self, op: ComparisonOp, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let (a, b) = if self.may_read() { (a.unkept(), b.unkept()) } else { (a, b) };
        let l = self.eval_operand(a, focus)?;
        let r = self.eval_operand(b, focus)?;
        compare::value(op, &l, &r, self.env.implicit_timezone, self.stat.collation.as_ref(), self.comparison_limits())
    }

    #[inline(never)]
    pub(super) fn node_comparison(&mut self, op: NodeComparison, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let l = self.eval(a, focus)?;
        let r = self.eval(b, focus)?;
        compare::node(op, &l, &r)
    }

    #[inline(never)]
    pub(super) fn concat(&mut self, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let mut s = String::new();
        for operand in [a, b] {
            let value = self.eval_operand(operand, focus)?;
            if let Some(v) = self.single_atomic(value, "the || operator")? {
                s.push_str(&v.string_value_cow());
            }
        }
        self.env.limits.check_string_length(s.len())?;
        Ok(Sequence::from(AtomicValue::string(s)))
    }

    #[inline(never)]
    pub(super) fn range_expression(&mut self, ir: &Ir, focus: Option<&Focus>) -> Value {
        let bounds = self.range_of(ir, focus)?.flatten();
        self.materialize(bounds)
    }

    #[inline(never)]
    pub(super) fn arithmetic(&mut self, op: ArithmeticOp, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let l = match self.at_hand(a) {
            Some((l, steps)) => {
                self.env.budget.spend(steps)?;
                if let Some((r, steps)) = self.at_hand(b) {
                    self.env.budget.spend(steps)?;
                    return self.calculated(op, l, r);
                }
                Some(l.clone())
            }
            None => {
                let l = self.eval_operand(a, focus)?;
                // The operand is atomized before the other one is evaluated, for the
                // order of errors.
                self.operand(l)?
            }
        };
        if let Some((r, steps)) = self.at_hand(b) {
            self.env.budget.spend(steps)?;
            return match &l {
                Some(l) => self.calculated(op, l, r),
                None => Ok(Sequence::empty()),
            };
        }
        let r = self.eval_operand(b, focus)?;
        match (&l, self.operand(r)?) {
            (Some(l), Some(r)) => self.calculated(op, l, &r),
            _ => Ok(Sequence::empty()),
        }
    }

    /// The step for this expression is that of `first`, so that there are as many as if the links were
    /// nested.
    #[inline(never)]
    pub(super) fn calculation(&mut self, first: &Ir, slot: usize, links: &[Ir], focus: Option<&Focus>) -> Value {
        let mut value = self.eval_inner(first, focus).map_err(|e| e.with_span(first.span))?;
        for link in links {
            self.set_local(slot, value);
            value = self.eval_inner(link, focus).map_err(|e| e.with_span(link.span))?;
        }
        Ok(value)
    }

    /// An operand of an arithmetic operator as one atomic value, if any.
    #[inline(never)]
    fn operand(&self, value: Sequence) -> Result<Option<AtomicValue>> {
        self.single_atomic(value, "an arithmetic operator")
    }

    #[inline(never)]
    fn calculated(&self, op: ArithmeticOp, l: &AtomicValue, r: &AtomicValue) -> Value {
        Ok(Sequence::from(arithmetic(op, l, r, self.env.implicit_timezone)?))
    }

    #[inline(never)]
    pub(super) fn set(&mut self, op: SetOp, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Value {
        let l = self.eval(a, focus)?;
        let r = self.eval(b, focus)?;
        self.spend(l.len() + r.len())?;
        path::set_operation(op, &l, &r)
    }

    #[inline(never)]
    pub(super) fn unary(&mut self, minus: bool, operand: &Ir, focus: Option<&Focus>) -> Value {
        let value = self.eval_operand(operand, focus)?;
        let Some(v) = self.single_atomic(value, "a unary operator")? else {
            return Ok(Sequence::empty());
        };
        if minus {
            return Ok(Sequence::from(negate(&v)?));
        }
        // Unary plus: like `0 + $v` but preserving the type.
        let v = match v.into_plain() {
            AtomicValue::UntypedAtomic(s) => nimloth_xdm::atomic::cast_from_str(&s, AtomicType::Double)?,
            other => other,
        };
        if !v.is_numeric() {
            return Err(Error::new(
                "XPTY0004",
                format!("unary plus is not defined for xs:{}", v.atomic_type().local_name()),
            ));
        }
        Ok(Sequence::from(v))
    }

    #[inline(never)]
    pub(super) fn conditional(&mut self, condition: &Ir, then: &Ir, otherwise: &Ir, focus: Option<&Focus>) -> Value {
        if self.ebv(condition, focus)? { self.eval(then, focus) } else { self.eval(otherwise, focus) }
    }

    #[inline(never)]
    pub(super) fn for_expression(
        &mut self,
        slot: usize,
        input: &Ir,
        body: &Ir,
        lookup: Option<&Lookup>,
        focus: Option<&Focus>,
    ) -> Value {
        if let Some(bounds) = self.range_of(input, focus)? {
            return self.for_over_range(slot, bounds, body, focus);
        }
        let mut out = Vec::new();
        if lookup.is_some() || self.reads(input, focus)? {
            self.visit_input(lookup, input, focus, &mut |ev, item, _| {
                ev.set_local(slot, Sequence::one(item));
                let value = ev.eval(body, focus)?;
                ev.append(&mut out, &value).map(|()| false)
            })?;
            return Ok(Sequence::from_vec(out));
        }
        let input = self.eval(input, focus)?;
        for item in input.iter() {
            self.set_local(slot, Sequence::one(item.clone()));
            let value = self.eval(body, focus)?;
            self.append(&mut out, &value)?;
        }
        Ok(Sequence::from_vec(out))
    }

    #[inline(never)]
    pub(super) fn let_expression(&mut self, slot: usize, value: &Ir, body: &Ir, focus: Option<&Focus>) -> Value {
        let v = self.eval(value, focus)?;
        self.set_local(slot, v);
        self.eval(body, focus)
    }

    #[inline(never)]
    pub(super) fn quantified(
        &mut self,
        every: bool,
        slot: usize,
        (input, lookup): (&Ir, Option<&Lookup>),
        body: &Ir,
        focus: Option<&Focus>,
    ) -> Value {
        if let Some(lookup) = lookup {
            return self.quantified_looked_up(every, slot, (input, lookup), body, focus);
        }
        // Over a path of axis steps the bound nodes are visited without
        // building the sequence; their order does not change the result of
        // `some`/`every`.
        let mut decisive = |ev: &mut Self, node: &nimloth_xdm::Node| -> Result<bool> {
            ev.set_local(slot, Sequence::one(nimloth_xdm::Item::Node(node.clone())));
            Ok(ev.ebv(body, focus)? != every)
        };
        if let Some(stopped) = self.visit_path(input, focus, super::path::Visit::Distinct, &mut decisive)? {
            return Ok(Sequence::from(if stopped { !every } else { every }));
        }
        let stopped = self.visit_items(input, focus, &mut |ev, item| {
            ev.set_local(slot, Sequence::one(item));
            Ok(ev.ebv(body, focus)? != every)
        })?;
        Ok(Sequence::from(stopped != every))
    }

    /// The same with a lookup for a condition that decisive items satisfy.
    #[inline(never)]
    fn quantified_looked_up(
        &mut self,
        every: bool,
        slot: usize,
        (input, lookup): (&Ir, &Lookup),
        body: &Ir,
        focus: Option<&Focus>,
    ) -> Value {
        let (found, known) = self.find_input(Some(lookup), input, focus)?;
        if let Some(found) = found {
            let stopped = self.visit_found(found, &mut |ev, item, _| {
                ev.set_local(slot, Sequence::one(item));
                Ok(ev.ebv(body, focus)? != every)
            })?;
            return Ok(Sequence::from(stopped != every));
        }
        let before = self.env.budget.spent();
        let result = self.quantified(every, slot, (input, None), body, focus)?;
        self.note_work(known, self.env.budget.spent() - before);
        Ok(result)
    }

    #[inline(never)]
    pub(super) fn instance_of(&mut self, expr: &Ir, ty: &SequenceType, focus: Option<&Focus>) -> Value {
        let v = self.eval(expr, focus)?;
        Ok(Sequence::from(ty.matches_within(&v, self.env.budget)?))
    }

    #[inline(never)]
    pub(super) fn treat_as(&mut self, expr: &Ir, ty: &SequenceType, focus: Option<&Focus>) -> Value {
        let v = self.eval(expr, focus)?;
        if ty.matches_within(&v, self.env.budget)? {
            Ok(v)
        } else {
            Err(Error::new("XPDY0050", format!("the value does not match the required type {ty}")))
        }
    }

    #[inline(never)]
    pub(super) fn cast_expression(
        &mut self,
        expr: &Ir,
        target: &CastTarget,
        optional: bool,
        focus: Option<&Focus>,
    ) -> Value {
        let v = self.eval_operand(expr, focus)?;
        self.cast(v, target, optional)
    }

    #[inline(never)]
    pub(super) fn castable(&mut self, expr: &Ir, target: &CastTarget, optional: bool, focus: Option<&Focus>) -> Value {
        let v = self.eval_operand(expr, focus)?;
        // Errors of the operand, atomization included, are not caught.
        let v: Sequence = self.atomize(&v)?.into_iter().map(Item::Atomic).collect();
        match self.cast(v, target, optional) {
            Ok(_) => Ok(Sequence::from(true)),
            Err(e) if matches!(e.category(), ErrorCategory::Limit | ErrorCategory::Unsupported) => Err(e),
            Err(_) => Ok(Sequence::from(false)),
        }
    }
}
