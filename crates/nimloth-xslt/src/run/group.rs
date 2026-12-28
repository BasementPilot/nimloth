//! Sorting (§13) and grouping (§14).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use nimloth_functions::Collation;
use nimloth_xdm::atomic::{ComparisonOp, cast, common_numeric_type, compare, value_compare};
use nimloth_xdm::budget::number_cost;
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::{AtomicType, AtomicValue, Error, Item, Result, Sequence, namespaces, uri};

use super::tree::Out;
use super::{Cx, Frame, Runtime};
use crate::ir::*;
use nimloth_functions::{Interner, merge_sort};

/// A sort key with the values of its attributes.
#[derive(Clone, Debug)]
pub(super) struct Order {
    descending: bool,
    number: bool,
    text: bool,
    collation: Collation,
    compatible: bool,
    /// What the values of the attributes are, to compare sort keys.
    pub description: String,
}

/// The value of a sort key for an item.
#[derive(Clone, Debug)]
pub(super) enum SortValue {
    Empty,
    /// A string as its collation key.
    Text(String),
    Value(AtomicValue),
}

/// Casts the numbers in a column to the type in which all of them are compared (§13.1.2).
fn promote_values<T>(rows: &mut [(Vec<SortValue>, T)], column: usize) -> Result<()> {
    let number = |value: &SortValue| matches!(value, SortValue::Value(value) if value.is_numeric());
    let values = rows.iter().filter_map(|(keys, _)| match keys.get(column)? {
        SortValue::Value(value) => Some(value),
        _ => None,
    });
    let Some(target) = common_numeric_type(values) else { return Ok(()) };
    for (keys, _) in rows {
        if let Some(SortValue::Value(value)) = keys.get_mut(column).filter(|value| number(value)) {
            *value = cast(value, target)?;
        }
    }
    Ok(())
}

/// The collation of an instruction.
pub(super) fn collation(uri: &str, base: Option<&str>, code: &str) -> Result<Collation> {
    let absolute = match base {
        Some(base) if !uri::is_absolute(uri) => uri::resolve(base, uri).unwrap_or_else(|| uri.to_owned()),
        _ => uri.to_owned(),
    };
    Collation::from_uri(&absolute).map_err(|_| Error::new(code, format!("there is no collation '{uri}'")))
}

/// The collation of `xsl:for-each-group`.
pub(super) fn collation_of(rt: &Rc<Runtime>, i: &ForEachGroup, cx: &Cx, frame: &Frame) -> Result<Collation> {
    let uri = rt.optional_avt(&i.collation, cx, frame)?;
    match (&uri, &i.default_collation) {
        (Some(uri), _) => collation(uri, i.base.as_deref(), "XTDE1110"),
        (None, Some(uri)) => collation(uri, None, "XTDE1110"),
        (None, None) => Ok(Collation::Codepoint),
    }
}

/// Whether an item can have this key if adjacent items are grouped.
pub(super) fn check_adjacent(i: &ForEachGroup, key: &[AtomicValue]) -> Result<()> {
    if i.composite || key.len() == 1 {
        return Ok(());
    }
    Err(Error::new("XTTE1100", format!("the key of an item has {} values, not one", key.len())))
}

/// A part of a key as `current-grouping-key` and `current-merge-key` yield it (§14.2.2, §15.6.2).
pub(super) fn as_key(atom: AtomicValue) -> Item {
    Item::Atomic(match atom {
        AtomicValue::UntypedAtomic(text) => AtomicValue::string(text),
        other => other,
    })
}

/// The context for a group.
#[inline(never)]
pub(super) fn within_group(group: &Group, position: usize, size: usize, outer: &Cx) -> Cx {
    let cx = outer.with(|d| {
        d.group = Some(group.items.iter().cloned().collect());
        d.group_key = group.key.clone();
    });
    match group.items.first() {
        Some(first) => cx.focused(first.clone(), position, size),
        None => cx,
    }
}

impl Runtime {
    pub(super) fn order(self: &Rc<Self>, key: &SortKey, cx: &Cx, frame: &Frame) -> Result<Order> {
        let attribute = |avt| self.optional_avt(avt, cx, frame);
        let wrong = |name: &str, value: &str| Error::new("XTDE0030", format!("'{value}' is not permitted for {name}"));
        let descending = match attribute(&key.order)?.as_deref().map(str::trim) {
            None | Some("ascending") => false,
            Some("descending") => true,
            Some(other) => return Err(wrong("order", other)),
        };
        let (text, number) = match attribute(&key.data_type)?.as_deref().map(str::trim) {
            None => (false, false),
            Some("text") => (true, false),
            Some("number") => (false, true),
            Some(other) if other.contains(':') || other.contains('{') => (false, false),
            Some(other) => return Err(wrong("data-type", other)),
        };
        if let Some(stable) = attribute(&key.stable)? {
            if crate::syntax::boolean(&stable).is_none() {
                return Err(wrong("stable", &stable));
            }
        }
        let case_order = attribute(&key.case_order)?;
        let case_first = match case_order.as_deref().map(str::trim) {
            None => None,
            Some("upper-first") => Some("upper"),
            Some("lower-first") => Some("lower"),
            Some(other) => return Err(wrong("case-order", other)),
        };
        let lang = attribute(&key.lang)?.filter(|l| !l.trim_matches(is_xml_whitespace).is_empty());
        if let Some(lang) = &lang {
            if nimloth_xdm::atomic::cast_from_str(lang, AtomicType::Language).is_err() {
                return Err(wrong("lang", lang));
            }
        }
        let uri = attribute(&key.collation)?;
        let collation = match &uri {
            Some(uri) => collation(uri, key.base.as_deref(), "XTDE1035")?,
            None if lang.is_some() || case_first.is_some() => {
                let mut uri = format!("{}?", "http://www.w3.org/2013/collation/UCA");
                if let Some(lang) = &lang {
                    uri.push_str(&format!("lang={}", lang.trim_matches(is_xml_whitespace)));
                }
                if let Some(first) = case_first {
                    uri.push_str(&format!("{}caseFirst={first}", if lang.is_some() { ";" } else { "" }));
                }
                Collation::from_uri(&uri)?
            }
            None => collation(
                key.default_collation.as_deref().unwrap_or(namespaces::CODEPOINT_COLLATION),
                None,
                "XTDE1035",
            )?,
        };
        // Whether the attributes are there matters as well.
        let description = format!(
            "{descending} {text} {number} {:?} {lang:?} {case_first:?} {:?}",
            uri.as_ref().map(|_| &collation),
            key.order.is_some()
        );
        Ok(Order { descending, number, text, collation, compatible: key.compatible, description })
    }

    /// The value of a sort key for the context item.
    pub(super) fn sort_value(
        self: &Rc<Self>,
        key: &SortKey,
        order: &Order,
        cx: &Cx,
        frame: &mut Frame,
        code: &str,
    ) -> Result<(SortValue, Sequence)> {
        let value = self.content(&key.content, cx, frame)?;
        let atoms = self.atomize(&value)?;
        let atom = match &*atoms {
            [] if order.number => return Ok((SortValue::Value(AtomicValue::Double(f64::NAN)), Sequence::empty())),
            [] => return Ok((SortValue::Empty, Sequence::empty())),
            [one] => one.clone(),
            [first, ..] if order.compatible => first.clone(),
            _ => return Err(Error::new(code, "the value of a sort key is more than one item")),
        };
        let original = Sequence::one(Item::Atomic(atom.clone()));
        if order.number {
            let number = match atom.plain() {
                AtomicValue::Double(_) => atom,
                AtomicValue::Boolean(b) => AtomicValue::Double(f64::from(u8::from(*b))),
                other => nimloth_xdm::atomic::cast(other, AtomicType::Double).unwrap_or(AtomicValue::Double(f64::NAN)),
            };
            return Ok((SortValue::Value(number), original));
        }
        let text = if order.text { Some(atom.string_value_cow()) } else { atom.plain().as_str().map(Cow::Borrowed) };
        Ok(match text {
            Some(text) => {
                order.collation.charge(text.len(), self.budget())?;
                (SortValue::Text(order.collation.key(&text).into_owned()), original)
            }
            None => (SortValue::Value(atom.into_plain()), original),
        })
    }

    /// Compares two values of the same sort key.
    pub(super) fn sort_compare(&self, a: &SortValue, b: &SortValue, order: &Order, code: &str) -> Result<Ordering> {
        let shown = |value: &SortValue| match value {
            SortValue::Value(value) => Item::Atomic(value.clone()).describe(),
            _ => "a string".to_owned(),
        };
        let wrong = || Error::new(code, format!("{} cannot be compared with {} for sorting", shown(a), shown(b)));
        let ordering = match (a, b) {
            (SortValue::Empty, SortValue::Empty) => Ordering::Equal,
            (SortValue::Empty, _) => Ordering::Less,
            (_, SortValue::Empty) => Ordering::Greater,
            (SortValue::Text(a), SortValue::Text(b)) => a.cmp(b),
            (SortValue::Value(a), SortValue::Value(b)) => {
                if a.is_nan() || b.is_nan() {
                    if !a.is_numeric() || !b.is_numeric() {
                        return Err(wrong());
                    }
                    // Not a number comes before all numbers.
                    b.is_nan().cmp(&a.is_nan())
                } else {
                    let timezone = self.xpath.implicit_timezone;
                    self.budget().spend(number_cost(a, b))?;
                    if value_compare(a, b, ComparisonOp::Lt, timezone).map_err(|_| wrong())? {
                        Ordering::Less
                    } else {
                        compare(a, b, timezone)?.unwrap_or(Ordering::Equal)
                    }
                }
            }
            _ => return Err(wrong()),
        };
        Ok(if order.descending { ordering.reverse() } else { ordering })
    }

    /// Sorts items (§13.1).
    pub fn sort(self: &Rc<Self>, value: Sequence, keys: &[SortKey], cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        if keys.is_empty() {
            return Ok(value);
        }
        let orders: Vec<Order> = keys.iter().map(|k| self.order(k, cx, frame)).collect::<Result<_>>()?;
        let size = value.len();
        self.budget().spend_items(size)?;
        let outer = cx.temporary().for_sorting();
        let mut rows = Vec::with_capacity(size);
        for (index, item) in value.iter().enumerate() {
            let cx = outer.focused(item.clone(), index + 1, size);
            let mut row = Vec::with_capacity(keys.len());
            for (key, order) in keys.iter().zip(&orders) {
                row.push(self.sort_value(key, order, &cx, frame, "XTTE1020")?.0);
            }
            rows.push((row, item.clone()));
        }
        rows = self.sort_rows(rows, &orders, "XTDE1030")?;
        Ok(rows.into_iter().map(|(_, item)| item).collect())
    }

    /// Sorts rows by their values; those that are equal keep their order.
    pub(super) fn sort_rows<T>(
        &self,
        mut rows: Vec<(Vec<SortValue>, T)>,
        orders: &[Order],
        code: &str,
    ) -> Result<Vec<(Vec<SortValue>, T)>> {
        for column in 0..orders.len() {
            promote_values(&mut rows, column)?;
        }
        merge_sort(rows, &mut |a: &Vec<SortValue>, b: &Vec<SortValue>| {
            self.budget().spend(1)?;
            for ((a, b), order) in a.iter().zip(b).zip(orders) {
                let ordering = self.sort_compare(a, b, order, code)?;
                if ordering != Ordering::Equal {
                    return Ok(ordering);
                }
            }
            Ok(Ordering::Equal)
        })
    }

    #[inline(never)]
    pub(super) fn for_each_group(
        self: &Rc<Self>,
        i: &ForEachGroup,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let follows = !matches!(i.by, GroupBy::Key(_)) && i.sort.is_empty();
        if follows && self.may_read() && !self.needs_size(i.size) {
            return self.streamed_groups(i, cx, frame, out);
        }
        let outer = cx.without_rule();
        let groups = self.sorted_groups(i, cx, &outer, frame)?;
        let size = groups.len();
        for (index, group) in groups.into_iter().enumerate() {
            let cx = within_group(&group, index + 1, size, &outer);
            self.exec(&i.body, &cx, frame, out)?;
        }
        Ok(())
    }

    /// The groups in the order in which they are processed.
    #[inline(never)]
    fn sorted_groups(self: &Rc<Self>, i: &ForEachGroup, cx: &Cx, outer: &Cx, frame: &mut Frame) -> Result<Vec<Group>> {
        let value = self.eval(&i.select, cx, frame)?;
        self.budget().spend_items(value.len())?;
        let mut groups = match &i.by {
            GroupBy::Key(key) | GroupBy::Adjacent(key) => {
                let adjacent = matches!(i.by, GroupBy::Adjacent(_));
                self.keyed_groups(i, key, adjacent, &value, cx, frame)?
            }
            GroupBy::StartingWith(pattern) => self.pattern_groups(pattern, true, &value, frame)?,
            GroupBy::EndingWith(pattern) => self.pattern_groups(pattern, false, &value, frame)?,
        };
        if !i.sort.is_empty() {
            let orders: Vec<Order> = i.sort.iter().map(|k| self.order(k, cx, frame)).collect::<Result<_>>()?;
            let outer = outer.temporary().for_sorting();
            let size = groups.len();
            let mut rows = Vec::with_capacity(size);
            for (index, group) in groups.into_iter().enumerate() {
                let cx = within_group(&group, index + 1, size, &outer);
                let mut row = Vec::with_capacity(orders.len());
                for (key, order) in i.sort.iter().zip(&orders) {
                    row.push(self.sort_value(key, order, &cx, frame, "XTTE1020")?.0);
                }
                rows.push((row, group));
            }
            rows = self.sort_rows(rows, &orders, "XTDE1030")?;
            groups = rows.into_iter().map(|(_, group)| group).collect();
        }
        Ok(groups)
    }

    /// Groups by the values of a key (§14.1).
    fn keyed_groups(
        self: &Rc<Self>,
        i: &ForEachGroup,
        key: &Xp,
        adjacent: bool,
        value: &Sequence,
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<Vec<Group>> {
        let mut interner = Interner::new(collation_of(self, i, cx, frame)?, self.xpath.implicit_timezone);
        let mut groups: Vec<Group> = Vec::new();
        let mut places: HashMap<Vec<u32>, usize> = HashMap::new();
        let mut last: Option<Vec<u32>> = None;
        let outer = cx.temporary().without_rule();
        let size = value.len();
        for (index, item) in value.iter().enumerate() {
            let cx = outer.focused(item.clone(), index + 1, size);
            let atoms = self.atomize(&self.eval(key, &cx, frame)?)?;
            if adjacent {
                check_adjacent(i, &atoms)?;
            }
            self.budget().spend_items(atoms.len())?;
            let atoms: Vec<AtomicValue> = atoms.into_iter().collect();
            let numbers: Vec<u32> = atoms.iter().map(|a| interner.intern(a)).collect();
            let key_of = |atoms: &[AtomicValue]| -> Sequence { atoms.iter().cloned().map(as_key).collect() };
            if adjacent {
                match groups.last_mut().filter(|_| last.as_ref() == Some(&numbers)) {
                    Some(group) => group.items.push(item.clone()),
                    None => groups.push(Group { items: vec![item.clone()], key: Some(key_of(&atoms)) }),
                }
                last = Some(numbers);
                continue;
            }
            let keys: Vec<(Vec<u32>, Sequence)> = if i.composite {
                vec![(numbers, key_of(&atoms))]
            } else {
                numbers.iter().zip(&atoms).map(|(n, a)| (vec![*n], key_of(std::slice::from_ref(a)))).collect()
            };
            let mut seen: HashSet<usize> = HashSet::new();
            for (numbers, key) in keys {
                let place = *places.entry(numbers).or_insert_with(|| {
                    groups.push(Group { items: Vec::new(), key: Some(key) });
                    groups.len() - 1
                });
                // An item is only once in each group.
                if seen.insert(place) {
                    if let Some(group) = groups.get_mut(place) {
                        group.items.push(item.clone());
                    }
                }
            }
        }
        Ok(groups)
    }

    /// Groups that start or end with items that match a pattern.
    fn pattern_groups(
        self: &Rc<Self>,
        pattern: &Pattern,
        starting: bool,
        value: &Sequence,
        frame: &Frame,
    ) -> Result<Vec<Group>> {
        let mut groups: Vec<Group> = Vec::new();
        let mut fresh = true;
        for item in value.iter() {
            let matches = self.matches(pattern, item, frame)?;
            if fresh || starting && matches {
                groups.push(Group { items: Vec::new(), key: None });
            }
            if let Some(group) = groups.last_mut() {
                group.items.push(item.clone());
            }
            fresh = !starting && matches;
        }
        Ok(groups)
    }
}

/// A group of `xsl:for-each-group`.
pub(super) struct Group {
    pub items: Vec<Item>,
    pub key: Option<Sequence>,
}
