//! `xsl:merge` (§15).

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::rc::Rc;

use nimloth_xdm::types::{ItemType, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, AtomicValue, Error, Item, Result, Sequence};

use nimloth_xpath::{Focus, PathReader};

use super::exec::absolute;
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

/// One of the sequences that are merged.
struct Input<'p> {
    source: usize,
    /// The rows that are known. If the sequence is read from a document, at most
    /// the next one.
    rows: VecDeque<Row>,
    reader: Option<(PathReader<'p>, Cx)>,
}

/// The context for a group.
#[inline(never)]
fn within_group(i: &Merge, group: Vec<Row>, position: usize, size: usize, outer: &Cx) -> Option<Cx> {
    let mut sources: Vec<Vec<Item>> = i.sources.iter().map(|_| Vec::new()).collect();
    let mut key = None;
    let mut focus = None;
    for (_, entry) in group {
        focus.get_or_insert_with(|| entry.item.clone());
        key.get_or_insert_with(|| {
            let items = entry.key.iter().flat_map(|v| v.iter().cloned());
            let named = |item| if let Item::Atomic(atom) = item { super::group::as_key(atom) } else { item };
            items.map(named).collect::<Sequence>()
        });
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
        let orders = self.merge_orders(i, cx, frame)?;
        let reads = i.sources.iter().any(reads_documents);
        if reads && !self.needs_size(i.size) && !self.program.not_streamable {
            return self.merge_reading(i, &orders, cx, frame, out);
        }
        let groups = self.merge_groups(i, &orders, cx, frame)?;
        let outer = cx.without_rule();
        let size = groups.len();
        for (position, group) in groups.into_iter().enumerate() {
            let Some(cx) = within_group(i, group, position + 1, size, &outer) else { continue };
            self.exec(&i.action, &cx, frame, out)?;
        }
        Ok(())
    }

    /// The order of the keys, which is the same for all sources.
    fn merge_orders(self: &Rc<Self>, i: &Merge, cx: &Cx, frame: &mut Frame) -> Result<Vec<Order>> {
        let mut first: Option<Vec<Order>> = None;
        for source in &i.sources {
            let orders: Vec<Order> = source.keys.iter().map(|k| self.order(k, cx, frame)).collect::<Result<_>>()?;
            let same = |a: &[Order]| a.iter().zip(&orders).all(|(a, b)| a.description == b.description);
            if first.as_deref().is_some_and(|first| !same(first)) {
                return Err(Error::new("XTDE2210", "the keys of the sources have different attributes"));
            }
            first.get_or_insert(orders);
        }
        Ok(first.unwrap_or_default())
    }

    /// Merges with documents that are read at the same time, so that only the
    /// items of one group are in memory.
    #[inline(never)]
    fn merge_reading(
        self: &Rc<Self>,
        i: &Merge,
        orders: &[Order],
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        // The sources without a document that can be read that way, and the
        // others with their streams.
        let mut prepared: Vec<(usize, std::result::Result<Vec<Row>, Focus>)> = Vec::new();
        let mut streams = Vec::new();
        for (index, source) in i.sources.iter().enumerate() {
            let before = prepared.len();
            let uris = self.merge_uris(source, cx, frame)?;
            for (i, uri) in uris.iter().enumerate().filter(|_| reads_documents(source)) {
                let (uri, fragment) = absolute(uri, source.base.as_deref())?;
                let options = self.xpath.resources.parse_options();
                let stream = match fragment.filter(|f| !f.is_empty()) {
                    Some(_) => None,
                    None => {
                        self.open_stream(&uri, source.package, &source.accumulators, Some(&source.validate), options)?
                    }
                };
                let Some(stream) = stream else { break };
                let item = Item::Node(stream.root().clone());
                prepared.push((index, Err(Focus { item, position: i + 1, size: uris.len() })));
                streams.push(stream);
            }
            let count = prepared.len() - before;
            if count == 0 || count < uris.len() {
                prepared.truncate(before);
                streams.truncate(streams.len() - count);
                let inputs = self.merge_source(index, source, orders, cx, frame)?;
                prepared.extend(inputs.into_iter().map(|rows| (index, Ok(rows))));
            }
        }
        let outer = cx.temporary().without_rule();
        self.with_streams(&streams, || {
            let mut inputs = Vec::with_capacity(prepared.len());
            for (source, rows) in prepared {
                let mut input = Input { source, rows: VecDeque::new(), reader: None };
                match rows {
                    Ok(rows) => input.rows = rows.into(),
                    Err(focus) => {
                        let Some(declared) = i.sources.get(source) else { continue };
                        let cx = outer.focused(focus.item, focus.position, focus.size);
                        match self.path_reader(&declared.select, &cx, frame)? {
                            Some(reader) => input.reader = Some((reader, cx)),
                            None => {
                                let items = self.eval(&declared.select, &cx, frame)?;
                                input.rows = self.merge_rows(source, declared, orders, &items, &outer, frame)?.into();
                            }
                        }
                    }
                }
                self.advance(i, &mut input, None, orders, &outer, frame)?;
                inputs.push(input);
            }
            let action = cx.without_rule();
            let mut position = 0;
            while let Some(group) = self.next_group(i, &mut inputs, orders, &outer, frame)? {
                position += 1;
                let Some(cx) = within_group(i, group, position, position, &action) else { continue };
                self.exec(&i.action, &cx, frame, out)?;
            }
            Ok(())
        })
    }

    /// Reads the next row of an input if it has none.
    fn advance(
        self: &Rc<Self>,
        i: &Merge,
        input: &mut Input<'_>,
        last: Option<&[SortValue]>,
        orders: &[Order],
        outer: &Cx,
        frame: &mut Frame,
    ) -> Result<()> {
        let (true, Some((reader, cx)), Some(source)) =
            (input.rows.is_empty(), &mut input.reader, i.sources.get(input.source))
        else {
            return Ok(());
        };
        let Some(node) = self.read_node(reader, &source.select, cx, frame)? else { return Ok(()) };
        let items = Sequence::one(Item::Node(node));
        let rows = self.merge_rows(input.source, source, orders, &items, outer, frame)?;
        if let (Some(last), Some((key, _))) = (last, rows.first()) {
            if self.compare_keys(last, key, orders)? == Ordering::Greater {
                return Err(not_in_order());
            }
        }
        input.rows.extend(rows);
        Ok(())
    }

    /// The rows with the first of the keys that are left, in the order of the
    /// sources.
    fn next_group(
        self: &Rc<Self>,
        i: &Merge,
        inputs: &mut [Input<'_>],
        orders: &[Order],
        outer: &Cx,
        frame: &mut Frame,
    ) -> Result<Option<Vec<Row>>> {
        let mut first: Option<&[SortValue]> = None;
        for (key, _) in inputs.iter().filter_map(|input| input.rows.front()) {
            let is_first = match first {
                Some(first) => self.compare_keys(key, first, orders)? == Ordering::Less,
                None => true,
            };
            if is_first {
                first = Some(key);
            }
        }
        let Some(first) = first.map(<[SortValue]>::to_vec) else { return Ok(None) };
        let mut group: Vec<Row> = Vec::new();
        for input in inputs {
            while let Some((key, _)) = input.rows.front() {
                if self.compare_keys(key, &first, orders)? != Ordering::Equal {
                    break;
                }
                self.budget().spend(1)?;
                group.extend(input.rows.pop_front());
                self.xpath.limits.check_sequence_length(group.len())?;
                self.advance(i, input, Some(&first), orders, outer, frame)?;
            }
        }
        Ok(Some(group))
    }

    fn compare_keys(&self, a: &[SortValue], b: &[SortValue], orders: &[Order]) -> Result<Ordering> {
        for ((a, b), order) in a.iter().zip(b).zip(orders) {
            match self.sort_compare(a, b, order, "XTTE2230")? {
                Ordering::Equal => {}
                other => return Ok(other),
            }
        }
        Ok(Ordering::Equal)
    }

    /// The groups of items with the same key, in their order.
    #[inline(never)]
    fn merge_groups(self: &Rc<Self>, i: &Merge, orders: &[Order], cx: &Cx, frame: &mut Frame) -> Result<Vec<Vec<Row>>> {
        let mut rows: Vec<Row> = Vec::new();
        for (index, source) in i.sources.iter().enumerate() {
            rows.extend(self.merge_source(index, source, orders, cx, frame)?.into_iter().flatten());
        }
        // Equal rows stay in the order of the sources.
        rows = self.sort_rows(rows, orders, "XTTE2230")?;
        let mut groups: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            match groups.last_mut() {
                Some(group) if self.same_key(group, &row, orders)? => group.push(row),
                _ => groups.push(vec![row]),
            }
        }
        Ok(groups)
    }

    fn same_key(&self, group: &[Row], row: &Row, orders: &[Order]) -> Result<bool> {
        match group.first() {
            Some((key, _)) => Ok(self.compare_keys(key, &row.0, orders)? == Ordering::Equal),
            None => Ok(false),
        }
    }

    /// The URIs of `for-each-source`.
    fn merge_uris(self: &Rc<Self>, source: &MergeSource, cx: &Cx, frame: &Frame) -> Result<Vec<String>> {
        let Some(uris) = &source.for_each_source else { return Ok(Vec::new()) };
        let strings =
            SequenceType { item: Some(ItemType::Atomic(AtomicType::String)), occurrence: Occurrence::ZeroOrMore };
        let uris = self.atomize(&self.convert(self.eval(uris, cx, frame)?, &strings, "XPTY0004")?)?;
        Ok(uris.iter().map(AtomicValue::string_value).collect())
    }

    /// The items of a source (§15.3), for each of its inputs.
    fn merge_source(
        self: &Rc<Self>,
        index: usize,
        source: &MergeSource,
        orders: &[Order],
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<Vec<Vec<Row>>> {
        let outer = cx.temporary().without_rule();
        let mut inputs = Vec::new();
        if let Some(anchors) = &source.for_each_item {
            let anchors = self.eval(anchors, cx, frame)?;
            let size = anchors.len();
            for (i, anchor) in anchors.iter().enumerate() {
                inputs.push(self.eval(&source.select, &outer.focused(anchor.clone(), i + 1, size), frame)?);
            }
        } else if source.for_each_source.is_some() {
            let uris = self.merge_uris(source, cx, frame)?;
            let size = uris.len();
            for (i, uri) in uris.iter().enumerate() {
                let node = self.read_document(
                    uri,
                    source.base.as_deref(),
                    source.package,
                    &source.validate,
                    &source.accumulators,
                )?;
                inputs.push(self.eval(&source.select, &outer.focused(Item::Node(node), i + 1, size), frame)?);
            }
        } else {
            inputs.push(self.eval(&source.select, cx, frame)?);
        }
        let rows = |input: &Sequence| self.merge_rows(index, source, orders, input, &outer, frame);
        inputs.iter().map(rows).collect()
    }

    /// The rows for the items of one input.
    fn merge_rows(
        self: &Rc<Self>,
        index: usize,
        source: &MergeSource,
        orders: &[Order],
        input: &Sequence,
        outer: &Cx,
        frame: &mut Frame,
    ) -> Result<Vec<Row>> {
        self.budget().spend_items(input.len())?;
        let mut rows: Vec<Row> = Vec::with_capacity(input.len());
        for item in input.iter() {
            let item = match source.snapshots {
                true => snapshots(self, std::slice::from_ref(item), self.budget())?.first().cloned(),
                false => Some(item.clone()),
            };
            let Some(item) = item else { continue };
            let cx = outer.focused(item.clone(), 1, 1);
            let mut values = Vec::with_capacity(orders.len());
            let mut key = Vec::with_capacity(orders.len());
            for (definition, order) in source.keys.iter().zip(orders) {
                let (value, original) = self.sort_value(definition, order, &cx, frame, "XTTE1020")?;
                values.push(value);
                key.push(original);
            }
            rows.push((values, Entry { source: index, item, key }));
        }
        if source.sort_before {
            rows = self.sort_rows(rows, orders, "XTTE2230")?;
        } else {
            self.check_order(&rows, orders)?;
        }
        Ok(rows)
    }

    fn check_order(&self, rows: &[Row], orders: &[Order]) -> Result<()> {
        for pair in rows.windows(2) {
            let [(a, _), (b, _)] = pair else { continue };
            if self.compare_keys(a, b, orders)? == Ordering::Greater {
                return Err(not_in_order());
            }
        }
        Ok(())
    }
}

/// Whether the documents of a source can be read while they are merged.
/// Validation needs them as a whole.
fn reads_documents(source: &MergeSource) -> bool {
    source.snapshots && source.for_each_source.is_some()
}

fn not_in_order() -> Error {
    Error::new("XTDE2220", "the input of xsl:merge is not in the order of its keys")
}
