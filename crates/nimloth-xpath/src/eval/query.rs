//! Evaluation of the expressions that only XQuery has, except constructors.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use nimloth_functions::{Collation, Interner, merge_sort};
use nimloth_xdm::atomic::{ComparisonOp, cast, common_numeric_type, compare, value_compare};
use nimloth_xdm::budget::number_cost;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{AtomicType, AtomicValue, Error, ErrorCategory, Item, QName, Result, Sequence};

use super::{Evaluator, Focus, StaticPart};
use crate::ast::NodeTest;
use crate::compile::ir::Ir;
use crate::compile::query::{CatchIr, ClauseIr, ConditionIr, GroupKeyIr, OrderKeyIr, QueryIr, TypeCaseIr, WindowIr};

type Value = Result<Sequence>;

/// The numbers of `count` clauses, by slot.
type Counts = HashMap<usize, i64>;

/// What happens with each tuple.
type Receiver<'s, 'a> = &'s mut dyn FnMut(&mut Evaluator<'a>) -> Result<()>;

/// A value to order by.
enum OrderValue {
    Empty,
    /// `NaN` of this type.
    NotANumber(AtomicType),
    /// The sort key of a string.
    Text(String),
    Value(AtomicValue),
}

/// Casts the numbers in a column of sort keys to the type in which all of them are compared (§3.12.8).
fn promote_keys(rows: &mut [(Vec<OrderValue>, Vec<Sequence>)], column: usize) -> Result<()> {
    let nans = [AtomicValue::Float(f32::NAN), AtomicValue::Double(f64::NAN)];
    let numbers = rows.iter().filter_map(|(keys, _)| match keys.get(column)? {
        OrderValue::Value(value) => Some(value),
        OrderValue::NotANumber(ty) => nans.get(usize::from(*ty != AtomicType::Float)),
        _ => None,
    });
    let Some(target) = common_numeric_type(numbers) else { return Ok(()) };
    for (keys, _) in rows {
        match keys.get_mut(column) {
            Some(OrderValue::Value(value)) if value.is_numeric() => *value = cast(value, target)?,
            _ => {}
        }
    }
    Ok(())
}

impl StaticPart {
    /// Adds the place of an error in its module, if it has none yet.
    pub(crate) fn locate(&self, error: Error) -> Error {
        match &self.module {
            Some(module) => error.in_module(&module.text, module.uri.as_ref()),
            None => error,
        }
    }
}

impl<'a> Evaluator<'a> {
    #[inline(never)]
    pub(super) fn query(&mut self, query: &QueryIr, focus: Option<&Focus>) -> Value {
        match query {
            QueryIr::Raise(error) => Err((**error).clone()),
            QueryIr::Flwor { clauses, body } => self.flwor(clauses, body, focus),
            QueryIr::Beside(beside) => self.compare_beside(beside, focus),
            QueryIr::Kept { .. } => self.kept(query, focus),
            QueryIr::Checked { expr, ty, each } => self.checked(expr, ty, *each, focus),
            QueryIr::Switch { .. } | QueryIr::Typeswitch { .. } => match self.chosen(query, focus)? {
                Some(body) => self.eval(body, focus),
                None => Ok(Sequence::empty()),
            },
            QueryIr::Try { body, catches } => self.try_catch(body, catches, focus),
            QueryIr::Validate { how, expr } => self.validate(how, expr, focus),
            QueryIr::String(parts) => Ok(Sequence::from(AtomicValue::string(self.text_of_parts(parts, focus)?))),
            _ => self.construct(query, focus),
        }
    }

    /// The branch of `switch` or `typeswitch` that gives the value.
    pub(super) fn chosen<'q>(&mut self, query: &'q QueryIr, focus: Option<&Focus>) -> Result<Option<&'q Ir>> {
        match query {
            QueryIr::Switch { operand, cases, default } => self.switch(operand, cases, default, focus).map(Some),
            QueryIr::Typeswitch { operand, cases } => self.typeswitch(operand, cases, focus),
            _ => Ok(None),
        }
    }

    #[inline(never)]
    fn checked(&mut self, expr: &Ir, ty: &SequenceType, each: bool, focus: Option<&Focus>) -> Value {
        let value = self.eval(expr, focus)?;
        if each {
            for item in value.iter() {
                self.check_type(&Sequence::one(item.clone()), ty)?;
            }
        } else {
            self.check_type(&value, ty)?;
        }
        Ok(value)
    }

    /// Checks the declared type of a variable.
    fn check_type(&self, value: &Sequence, ty: &SequenceType) -> Result<()> {
        if ty.matches_within(value, self.env.budget)? {
            return Ok(());
        }
        Err(Error::new("XPTY0004", format!("the value of a variable does not have its type {ty}")))
    }

    #[inline(never)]
    fn switch<'q>(
        &mut self,
        operand: &Ir,
        cases: &'q [(Vec<Ir>, Ir)],
        default: &'q Ir,
        focus: Option<&Focus>,
    ) -> Result<&'q Ir> {
        let value = self.eval(operand, focus)?;
        let value = self.single_atomic(value, "switch")?;
        for (operands, body) in cases {
            for operand in operands {
                let other = self.eval(operand, focus)?;
                let other = self.single_atomic(other, "a case of switch")?;
                let same = match (&value, &other) {
                    (None, None) => true,
                    (Some(a), Some(b)) => self.same_value(a, b)?,
                    _ => false,
                };
                if same {
                    return Ok(body);
                }
            }
        }
        Ok(default)
    }

    /// Whether two values are the same for `fn:deep-equal`.
    fn same_value(&self, a: &AtomicValue, b: &AtomicValue) -> Result<bool> {
        let (a, b) = (a.plain(), b.plain());
        if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
            let Some(collation) = &self.stat.collation else { return Ok(a == b) };
            collation.charge(a.len() + b.len(), self.env.budget)?;
            return Ok(collation.compare_strings(a, b) == Ordering::Equal);
        }
        Ok((a.is_nan() && b.is_nan()) || matches!(compare(a, b, self.env.implicit_timezone), Ok(Some(Ordering::Equal))))
    }

    #[inline(never)]
    fn typeswitch<'q>(
        &mut self,
        operand: &Ir,
        cases: &'q [TypeCaseIr],
        focus: Option<&Focus>,
    ) -> Result<Option<&'q Ir>> {
        let value = self.eval(operand, focus)?;
        for case in cases {
            let mut fits = case.types.is_none();
            for ty in case.types.iter().flatten() {
                fits = fits || ty.matches_within(&value, self.env.budget)?;
            }
            if fits {
                if let Some(slot) = case.slot {
                    self.set_local(slot, value);
                }
                return Ok(Some(&case.body));
            }
        }
        Ok(None)
    }

    /// `try` (§3.17). Exceeded limits and missing features are not caught:
    /// they say nothing about the query.
    #[inline(never)]
    fn try_catch(&mut self, body: &Ir, catches: &[CatchIr], focus: Option<&Focus>) -> Value {
        let (depth, stat, initial) = (self.depth, Arc::clone(&self.stat), self.initial.clone());
        let error = match self.eval(body, focus) {
            Err(e) if !matches!(e.category(), ErrorCategory::Limit | ErrorCategory::Unsupported) => e,
            result => return result,
        };
        // Errors in the values of global variables are not caught.
        if error.is_global() {
            return Err(error);
        }
        self.depth = depth;
        self.stat = stat;
        self.initial = initial;
        for catch in catches {
            if catch.names.iter().any(|test| catches_code(test, error.code())) {
                self.bind_error(&catch.slots, error);
                return self.eval(&catch.body, focus);
            }
        }
        Err(error)
    }

    /// Sets the variables of `catch`.
    #[inline(never)]
    fn bind_error(&mut self, slots: &[usize], error: Error) {
        // One from an expression that is not in this module has a place there.
        let is_foreign = error.origin().is_none() && error.location().is_some();
        let error = self.stat.locate(error);
        let text = |s: &str| Sequence::from(AtomicValue::string(s.to_owned()));
        let number = |n: usize| Sequence::from(AtomicValue::integer(i64::try_from(n).unwrap_or(i64::MAX)));
        let module = error.origin().and_then(|o| o.module.as_deref());
        let module = module.or_else(|| {
            let own = self.stat.module.as_ref().filter(|_| !is_foreign);
            own.and_then(|m| m.uri.as_deref())
        });
        // In a stylesheet the location is only that in the expression, and the line is that of the element.
        let line = error.origin().and_then(|o| o.line).and_then(|line| usize::try_from(line).ok());
        let location = error.location().filter(|l| line.is_none_or(|line| line == l.line));
        let values = [
            Sequence::from(AtomicValue::QName(error.code().clone())),
            text(error.message()),
            error.value().cloned().unwrap_or_default(),
            module.map(text).unwrap_or_default(),
            line.or(location.map(|l| l.line)).map(number).unwrap_or_default(),
            location.map(|l| number(l.column)).unwrap_or_default(),
            Sequence::empty(),
        ];
        for (slot, value) in slots.iter().zip(values) {
            self.set_local(*slot, value);
        }
    }

    /// A FLWOR expression. Tuples run through the clauses one by one; only
    /// `group by` and `order by` collect them.
    #[inline(never)]
    fn flwor(&mut self, clauses: &[ClauseIr], body: &Ir, focus: Option<&Focus>) -> Value {
        let mut out: Vec<Item> = Vec::new();
        self.each_tuple(clauses, focus, &mut |ev| {
            let value = ev.eval(body, focus)?;
            ev.append(&mut out, &value)
        })?;
        Ok(Sequence::from_vec(out))
    }

    /// Calls `receive` for each tuple, whose values the variables have.
    #[inline(never)]
    pub(super) fn each_tuple(
        &mut self,
        clauses: &[ClauseIr],
        focus: Option<&Focus>,
        receive: Receiver<'_, 'a>,
    ) -> Result<()> {
        let mut counts = Counts::new();
        // The tuples after the last clause that collected them: the slots
        // and their values.
        let mut tuples: Option<(Vec<usize>, Vec<Vec<Sequence>>)> = None;
        let mut rest = clauses;
        loop {
            let blocking = |c: &ClauseIr| matches!(c, ClauseIr::GroupBy { .. } | ClauseIr::OrderBy { .. });
            let end = rest.iter().position(blocking).unwrap_or(rest.len());
            let (stage, after) = rest.split_at(end);
            let Some(clause) = after.first() else {
                return self.stage(tuples, stage, focus, &mut counts, receive);
            };
            tuples = Some(match clause {
                ClauseIr::GroupBy { keys, bound } => {
                    let mut groups = Groups::new(keys, bound, self.env.implicit_timezone);
                    self.stage(tuples, stage, focus, &mut counts, &mut |ev| ev.add_to_group(&mut groups, focus))?;
                    groups.finish()
                }
                ClauseIr::OrderBy { keys, bound } => {
                    let mut rows = Vec::new();
                    self.stage(tuples, stage, focus, &mut counts, &mut |ev| {
                        ev.spend(bound.len() + 1)?;
                        let values = keys.iter().map(|k| ev.order_value(k, focus)).collect::<Result<Vec<_>>>()?;
                        rows.push((values, ev.tuple(bound)));
                        ev.check_length(rows.len())
                    })?;
                    for column in 0..keys.len() {
                        promote_keys(&mut rows, column)?;
                    }
                    let sorted = merge_sort(rows, &mut |a, b| self.compare_rows(a, b, keys))?;
                    (bound.clone(), sorted.into_iter().map(|(_, tuple)| tuple).collect())
                }
                _ => return Err(Error::new("XPST0003", "internal error: unexpected clause")),
            });
            rest = &after[1..];
        }
    }

    /// The values of the variables in `slots`.
    fn tuple(&self, slots: &[usize]) -> Vec<Sequence> {
        slots.iter().map(|slot| self.locals.get(*slot).cloned().unwrap_or_default()).collect()
    }

    /// Runs the clauses between two that collect tuples.
    #[inline(never)]
    fn stage(
        &mut self,
        tuples: Option<(Vec<usize>, Vec<Vec<Sequence>>)>,
        clauses: &[ClauseIr],
        focus: Option<&Focus>,
        counts: &mut Counts,
        receive: Receiver<'_, 'a>,
    ) -> Result<()> {
        let Some((slots, tuples)) = tuples else { return self.clauses(clauses, focus, counts, receive) };
        for tuple in tuples {
            self.spend(slots.len() + 1)?;
            for (slot, value) in slots.iter().zip(tuple) {
                self.set_local(*slot, value);
            }
            self.clauses(clauses, focus, counts, receive)?;
        }
        Ok(())
    }

    /// Runs clauses for the current tuple.
    fn clauses(
        &mut self,
        clauses: &[ClauseIr],
        focus: Option<&Focus>,
        counts: &mut Counts,
        receive: Receiver<'_, 'a>,
    ) -> Result<()> {
        for (i, clause) in clauses.iter().enumerate() {
            match clause {
                ClauseIr::Let { slot, value } => {
                    let value = self.eval(value, focus)?;
                    self.set_local(*slot, value);
                }
                ClauseIr::Where(condition) => {
                    if !self.ebv(condition, focus)? {
                        return Ok(());
                    }
                }
                ClauseIr::Count(slot) => {
                    let count = counts.entry(*slot).or_default();
                    *count += 1;
                    let count = Sequence::from(AtomicValue::integer(*count));
                    self.set_local(*slot, count);
                }
                ClauseIr::For { slot, ty, allow_empty, position, input, lookup } => {
                    let rest = &clauses[i + 1..];
                    self.nested(input, |ev| {
                        let visited = ev.visit_input(lookup.as_deref(), input, focus, &mut |ev, item, at| {
                            let value = Sequence::one(item);
                            if let Some(ty) = ty {
                                ev.check_type(&value, ty)?;
                            }
                            ev.set_local(*slot, value);
                            if let Some(position) = position {
                                ev.set_local(*position, Sequence::from(AtomicValue::integer(at)));
                            }
                            ev.clauses(rest, focus, counts, receive).map(|()| false)
                        })?;
                        if !visited.is_empty || !allow_empty {
                            return Ok(());
                        }
                        if let Some(ty) = ty {
                            ev.check_type(&Sequence::empty(), ty)?;
                        }
                        ev.set_local(*slot, Sequence::empty());
                        if let Some(position) = position {
                            ev.set_local(*position, Sequence::from(AtomicValue::integer(0)));
                        }
                        ev.clauses(rest, focus, counts, receive)
                    })?;
                    return Ok(());
                }
                ClauseIr::Window(window) => {
                    let rest = &clauses[i + 1..];
                    return self.nested(&window.input, |ev| {
                        ev.window(window, focus, &mut |ev| ev.clauses(rest, focus, counts, receive))
                    });
                }
                ClauseIr::GroupBy { .. } | ClauseIr::OrderBy { .. } => {}
            }
        }
        receive(self)
    }

    /// Runs `work` one level deeper.
    fn nested(&mut self, ir: &Ir, work: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.enter(ir)?;
        let result = work(self);
        self.depth -= 1;
        result
    }

    /// Evaluates a condition of a window clause for the item at `at`.
    fn window_condition(
        &mut self,
        condition: &ConditionIr,
        items: &[Item],
        at: usize,
        focus: Option<&Focus>,
    ) -> Result<bool> {
        self.bind_window(condition, items, at);
        self.ebv(&condition.when, focus)
    }

    fn bind_window(&mut self, condition: &ConditionIr, items: &[Item], at: usize) {
        let item = |at: Option<usize>| at.and_then(|i| items.get(i)).cloned().map(Sequence::one).unwrap_or_default();
        if let Some(slot) = condition.current {
            self.set_local(slot, item(Some(at)));
        }
        if let Some(slot) = condition.position {
            let position = i64::try_from(at + 1).unwrap_or(i64::MAX);
            self.set_local(slot, Sequence::from(AtomicValue::integer(position)));
        }
        if let Some(slot) = condition.previous {
            self.set_local(slot, item(at.checked_sub(1)));
        }
        if let Some(slot) = condition.next {
            self.set_local(slot, item(at.checked_add(1)));
        }
    }

    /// A window clause (§3.12.4).
    fn window(&mut self, window: &WindowIr, focus: Option<&Focus>, receive: Receiver<'_, 'a>) -> Result<()> {
        let items = self.eval(&window.input, focus)?;
        let items = items.as_slice();
        let mut start = 0;
        while start < items.len() {
            self.env.budget.spend(1)?;
            if !self.window_condition(&window.start, items, start, focus)? {
                start += 1;
                continue;
            }
            // The window ends at the first item that satisfies the end
            // condition, or before the next start if there is none.
            let mut end = None;
            let mut next_start = None;
            match &window.end {
                Some(condition) => {
                    for at in start..items.len() {
                        self.env.budget.spend(1)?;
                        if self.window_condition(condition, items, at, focus)? {
                            end = Some(at);
                            break;
                        }
                    }
                    if end.is_none() {
                        self.bind_window(condition, items, items.len() - 1);
                    }
                }
                None => {
                    for at in start + 1..items.len() {
                        self.env.budget.spend(1)?;
                        if self.window_condition(&window.start, items, at, focus)? {
                            next_start = Some(at);
                            break;
                        }
                    }
                    self.bind_window(&window.start, items, start);
                }
            }
            let last = end.or(next_start.map(|at| at - 1)).unwrap_or(items.len() - 1);
            if end.is_some() || !window.only_end {
                self.spend(last + 1 - start)?;
                let value: Sequence = items[start..=last].iter().cloned().collect();
                if let Some(ty) = &window.ty {
                    self.check_type(&value, ty)?;
                }
                self.set_local(window.slot, value);
                receive(self)?;
            }
            start = if window.sliding { start + 1 } else { last + 1 };
        }
        Ok(())
    }

    /// The value of a key of `order by`.
    fn order_value(&mut self, key: &OrderKeyIr, focus: Option<&Focus>) -> Result<OrderValue> {
        let value = self.eval(&key.value, focus)?;
        let Some(value) = self.single_atomic(value, "a key of 'order by'")? else { return Ok(OrderValue::Empty) };
        let value = value.into_plain();
        if let Some(text) = value.as_str() {
            key.collation.charge(text.len(), self.env.budget)?;
            return Ok(OrderValue::Text(key.collation.key(text).into_owned()));
        }
        Ok(if value.is_nan() { OrderValue::NotANumber(value.atomic_type()) } else { OrderValue::Value(value) })
    }

    fn compare_rows(&self, a: &[OrderValue], b: &[OrderValue], keys: &[OrderKeyIr]) -> Result<Ordering> {
        self.env.budget.spend(1)?;
        for ((a, b), key) in a.iter().zip(b).zip(keys) {
            let ordering = self.compare_order(a, b, key.empty_greatest)?;
            if ordering != Ordering::Equal {
                return Ok(if key.descending { ordering.reverse() } else { ordering });
            }
        }
        Ok(Ordering::Equal)
    }

    /// Compares two values of the same key (§3.12.8). The empty sequence and
    /// `NaN` are both at the same end.
    fn compare_order(&self, a: &OrderValue, b: &OrderValue, empty_greatest: bool) -> Result<Ordering> {
        use OrderValue::{Empty, NotANumber, Text, Value};
        let rank = |v: &OrderValue| match v {
            Empty => 0,
            NotANumber(_) => 1,
            _ => 2,
        };
        let mixed = || Error::new("XPTY0004", "the values of a key of 'order by' cannot be compared");
        let text = |v: &OrderValue| matches!(v, Text(_));
        let number = |v: &OrderValue| matches!(v, NotANumber(_)) || matches!(v, Value(v) if v.is_numeric());
        // NaN is a number, so that it only goes with other numbers.
        if matches!((a, b), (NotANumber(_), _) | (_, NotANumber(_)))
            && rank(a) > 0
            && rank(b) > 0
            && !(number(a) && number(b))
        {
            return Err(mixed());
        }
        if rank(a) < 2 || rank(b) < 2 {
            let ordering = rank(a).cmp(&rank(b));
            return Ok(if empty_greatest { ordering.reverse() } else { ordering });
        }
        match (a, b) {
            (Text(a), Text(b)) => Ok(a.cmp(b)),
            (Value(x), Value(y)) => {
                let timezone = self.env.implicit_timezone;
                self.env.budget.spend(number_cost(x, y))?;
                if value_compare(x, y, ComparisonOp::Lt, timezone).map_err(|e| mixed().with_cause(e))? {
                    return Ok(Ordering::Less);
                }
                Ok(compare(x, y, timezone)?.unwrap_or(Ordering::Equal))
            }
            _ if text(a) || text(b) => Err(mixed()),
            _ => Ok(Ordering::Equal),
        }
    }

    /// Adds the current tuple to its group (§3.12.7).
    fn add_to_group(&mut self, groups: &mut Groups<'_>, focus: Option<&Focus>) -> Result<()> {
        let mut numbers = Vec::with_capacity(groups.keys.len());
        let mut values = Vec::with_capacity(groups.keys.len());
        for (i, key) in groups.keys.iter().enumerate() {
            let value = match &key.value {
                Some(value) => {
                    let value = self.eval(value, focus)?;
                    // The keys after it see the value as it is, like that of a `let` before the clause.
                    self.set_local(key.slot, value.clone());
                    value
                }
                None => self.locals.get(key.slot).cloned().unwrap_or_default(),
            };
            let atom = self.single_atomic(value, "a grouping key")?;
            let value: Sequence = atom.iter().cloned().map(Item::Atomic).collect();
            if let Some(ty) = &key.ty {
                self.check_type(&value, ty)?;
            }
            numbers.push(match &atom {
                Some(atom) if !key.hidden => {
                    if let Some(text) = atom.as_str() {
                        key.collation.charge(text.len(), self.env.budget)?;
                    }
                    Some(groups.interners[i].intern(atom))
                }
                _ => None,
            });
            values.push(value);
        }
        let group = match groups.index.get(&numbers) {
            Some(group) => *group,
            None => {
                groups.index.insert(numbers, groups.groups.len());
                groups.groups.push((values, vec![Vec::new(); groups.others.len()]));
                self.check_length(groups.groups.len())?;
                groups.groups.len() - 1
            }
        };
        for (slot, items) in groups.others.iter().zip(&mut groups.groups[group].1) {
            if let Some(value) = self.locals.get(*slot) {
                self.append(items, value)?;
            }
        }
        self.env.budget.spend(1)
    }
}

/// The groups of a `group by` clause.
struct Groups<'k> {
    keys: &'k [GroupKeyIr],
    interners: Vec<Interner>,
    /// The variables that are not keys.
    others: Vec<usize>,
    index: HashMap<Vec<Option<u32>>, usize>,
    /// The values of the keys and the items of the other variables.
    groups: Vec<(Vec<Sequence>, Vec<Vec<Item>>)>,
}

impl<'k> Groups<'k> {
    fn new(keys: &'k [GroupKeyIr], bound: &[usize], timezone: i16) -> Self {
        let interner = |key: &GroupKeyIr| Interner::new(Collation::clone(&key.collation), timezone);
        Self {
            keys,
            interners: keys.iter().map(interner).collect(),
            others: bound.iter().copied().filter(|slot| keys.iter().all(|k| k.slot != *slot)).collect(),
            index: HashMap::new(),
            groups: Vec::new(),
        }
    }

    /// The tuples after the clause.
    fn finish(self) -> (Vec<usize>, Vec<Vec<Sequence>>) {
        let slots = self.keys.iter().map(|k| k.slot).chain(self.others).collect();
        let tuple = |(keys, others): (Vec<Sequence>, Vec<Vec<Item>>)| {
            keys.into_iter().chain(others.into_iter().map(Sequence::from_vec)).collect()
        };
        (slots, self.groups.into_iter().map(tuple).collect())
    }
}

/// Whether a name in `catch` fits the code of an error.
fn catches_code(test: &NodeTest, code: &QName) -> bool {
    match test {
        NodeTest::Name(name) => name == code,
        NodeTest::AnyName => true,
        NodeTest::Namespace(uri) => uri.as_deref() == code.namespace(),
        NodeTest::LocalName(local) => **local == *code.local_name(),
        NodeTest::Kind(_) => false,
    }
}
