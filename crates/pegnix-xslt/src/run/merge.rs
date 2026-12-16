//! `xsl:merge` (§15).

use std::cmp::Ordering;
use std::rc::Rc;

use pegnix_xdm::types::{ItemType, Occurrence, SequenceType};
use pegnix_xdm::{AtomicType, Error, Item, Result, Sequence};

use super::group::{Order, SortValue};
use super::tree::Out;
use super::{Cx, Frame, MergeGroup, Runtime};
use crate::functions::snapshots;
use crate::ir::*;

/// An item with the index of its source and its merge key.
struct Entry {
    source: usize,
    item: Item,
    key: Vec<Sequence>,
}

type Row = (Vec<SortValue>, Entry);

/// The context for a group.
#[inline(never)]
fn within_group(i: &Merge, group: Vec<Row>, position: usize, size: usize, outer: &Cx) -> Option<Cx> {
    let mut sources: Vec<Vec<Item>> = i.sources.iter().map(|_| Vec::new()).collect();
    let mut key = None;
    let mut focus = None;
    for (_, entry) in group {
        focus.get_or_insert_with(|| entry.item.clone());
        key.get_or_insert_with(|| entry.key.iter().flat_map(|v| v.iter().cloned()).collect::<Sequence>());
        if let Some(items) = sources.get_mut(entry.source) {
            items.push(entry.item);
        }
    }
    let names = i.sources.iter().map(|s| s.name.clone());
    let sources = names.zip(sources.into_iter().map(Sequence::from_vec)).collect();
    let cx = outer.with(|d| {
        d.merge_group = Some(Rc::new(MergeGroup { sources }));
        d.merge_key = key;
    });
    Some(cx.focused(focus?, position, size))
}

impl Runtime {
    #[inline(never)]
    pub(super) fn merge(self: &Rc<Self>, i: &Merge, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let groups = self.merge_groups(i, cx, frame)?;
        let outer = cx.without_rule();
        let size = groups.len();
        for (position, group) in groups.into_iter().enumerate() {
            let Some(cx) = within_group(i, group, position + 1, size, &outer) else { continue };
            self.exec(&i.action, &cx, frame, out)?;
        }
        Ok(())
    }

    /// The groups of items with the same key, in their order.
    #[inline(never)]
    fn merge_groups(self: &Rc<Self>, i: &Merge, cx: &Cx, frame: &mut Frame) -> Result<Vec<Vec<Row>>> {
        let mut rows: Vec<Row> = Vec::new();
        let mut first: Option<Vec<Order>> = None;
        for source in &i.sources {
            let orders: Vec<Order> = source.keys.iter().map(|k| self.order(k, cx, frame)).collect::<Result<_>>()?;
            let same = |a: &[Order]| a.iter().zip(&orders).all(|(a, b)| a.description == b.description);
            if first.as_deref().is_some_and(|first| !same(first)) {
                return Err(Error::new("XTDE2210", "the keys of the sources have different attributes"));
            }
            first.get_or_insert(orders);
        }
        let orders = first.unwrap_or_default();
        for (index, source) in i.sources.iter().enumerate() {
            self.merge_source(index, source, &orders, cx, frame, &mut rows)?;
        }
        // Equal rows stay in the order of the sources.
        rows = self.sort_rows(rows, &orders, "XTTE2230")?;
        let mut groups: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            match groups.last_mut() {
                Some(group) if self.same_key(group, &row, &orders)? => group.push(row),
                _ => groups.push(vec![row]),
            }
        }
        Ok(groups)
    }

    fn same_key(&self, group: &[Row], row: &Row, orders: &[Order]) -> Result<bool> {
        let Some((key, _)) = group.first() else { return Ok(false) };
        for ((a, b), order) in key.iter().zip(&row.0).zip(orders) {
            if self.sort_compare(a, b, order, "XTTE2230")? != Ordering::Equal {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Adds the items of a source (§15.3).
    fn merge_source(
        self: &Rc<Self>,
        index: usize,
        source: &MergeSource,
        orders: &[Order],
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Vec<Row>,
    ) -> Result<()> {
        let outer = cx.temporary().without_rule();
        let mut inputs = Vec::new();
        if let Some(anchors) = &source.for_each_item {
            let anchors = self.eval(anchors, cx, frame)?;
            let size = anchors.len();
            for (i, anchor) in anchors.iter().enumerate() {
                inputs.push(self.eval(&source.select, &outer.focused(anchor.clone(), i + 1, size), frame)?);
            }
        } else if let Some(uris) = &source.for_each_source {
            let strings =
                SequenceType { item: Some(ItemType::Atomic(AtomicType::String)), occurrence: Occurrence::ZeroOrMore };
            let uris = self.atomize(&self.convert(self.eval(uris, cx, frame)?, &strings, "XPTY0004")?)?;
            let size = uris.len();
            for (i, uri) in uris.iter().enumerate() {
                let node =
                    self.read_document(&uri.string_value(), source.base.as_deref(), self.main, &source.validate)?;
                self.accumulators.borrow_mut().restrict(&node, &source.accumulators);
                inputs.push(self.eval(&source.select, &outer.focused(Item::Node(node), i + 1, size), frame)?);
            }
        } else {
            inputs.push(self.eval(&source.select, cx, frame)?);
        }
        for mut input in inputs {
            self.budget().spend_items(input.len())?;
            if source.snapshots {
                input = snapshots(self, input.as_slice(), self.budget())?;
            }
            let size = input.len();
            let mut rows: Vec<Row> = Vec::with_capacity(size);
            for item in input.iter() {
                let cx = outer.focused(item.clone(), 1, 1);
                let mut values = Vec::with_capacity(orders.len());
                let mut key = Vec::with_capacity(orders.len());
                for (definition, order) in source.keys.iter().zip(orders) {
                    let (value, original) = self.sort_value(definition, order, &cx, frame, "XTTE1020")?;
                    values.push(value);
                    key.push(original);
                }
                rows.push((values, Entry { source: index, item: item.clone(), key }));
            }
            if source.sort_before {
                rows = self.sort_rows(rows, orders, "XTTE2230")?;
            } else {
                self.check_order(&rows, orders)?;
            }
            out.extend(rows);
        }
        Ok(())
    }

    fn check_order(&self, rows: &[Row], orders: &[Order]) -> Result<()> {
        for pair in rows.windows(2) {
            let [(a, _), (b, _)] = pair else { continue };
            for ((a, b), order) in a.iter().zip(b).zip(orders) {
                match self.sort_compare(a, b, order, "XTTE2230")? {
                    Ordering::Less => break,
                    Ordering::Equal => {}
                    Ordering::Greater => {
                        return Err(Error::new("XTDE2220", "the input of xsl:merge is not in the order of its keys"));
                    }
                }
            }
        }
        Ok(())
    }
}
