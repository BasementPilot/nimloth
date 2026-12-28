//! `xsl:number` (§12).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use nimloth_functions::format_numeral;
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicType, AtomicValue, Error, Integer, Item, Node, NodeKind, QName, Result};

use super::tree::Out;
use super::{Cx, Frame, Runtime};
use crate::ir::*;

/// The numbers of nodes by their own number, for an instruction and a
/// parent or a whole tree. Without this, numbering all nodes of a document
/// would take a time that grows with the square of its size.
#[derive(Default)]
pub(crate) struct Counted(HashMap<u64, HashMap<CountedKey, Rc<HashMap<u32, usize>>>>);

/// The address of the instruction, and the parent or root in its tree.
type CountedKey = (usize, u32);

impl Counted {
    fn get(&self, tree: &Node, key: CountedKey) -> Option<Rc<HashMap<u32, usize>>> {
        self.0.get(&tree.identity().0)?.get(&key).cloned()
    }

    pub fn forget(&mut self, trees: &HashSet<u64>) {
        for tree in trees {
            self.0.remove(tree);
        }
    }
}

/// How many nodes of each kind and name there were. Without `count`, these are what counts, and one pass
/// is enough for the nodes of all names.
#[derive(Default)]
struct Alike(HashMap<(NodeKind, Option<QName>), usize>);

impl Alike {
    fn next(&mut self, node: &Node) -> usize {
        let number = self.0.entry((node.kind(), node.name().cloned())).or_default();
        *number += 1;
        *number
    }
}

/// What is counted.
struct Counting<'a, 'f> {
    number: &'a Number,
    selected: &'a Node,
    frame: &'a Frame<'f>,
}

/// What a format string consists of (§12.4).
struct Format {
    before: String,
    /// The tokens with the separator before each.
    tokens: Vec<(String, String)>,
    after: String,
}

impl Format {
    fn parse(format: &str) -> Self {
        let mut parts: Vec<(bool, String)> = Vec::new();
        for c in format.chars() {
            let token = nimloth_functions::is_alphanumeric(c);
            match parts.last_mut() {
                Some((kind, part)) if *kind == token => part.push(c),
                _ => parts.push((token, c.to_string())),
            }
        }
        let mut out = Format { before: String::new(), tokens: Vec::new(), after: String::new() };
        let mut separator = String::new();
        for (token, part) in parts {
            if !token {
                separator = part;
            } else if out.tokens.is_empty() {
                out.before = std::mem::take(&mut separator);
                out.tokens.push((String::new(), part));
            } else {
                out.tokens.push((std::mem::take(&mut separator), part));
            }
        }
        if out.tokens.is_empty() {
            // Only punctuation goes before and after the number.
            out.before = separator.clone();
            out.tokens.push((String::new(), "1".to_owned()));
        }
        out.after = separator;
        out
    }
}

/// A number, or a value that is none.
enum Place {
    Number(Integer),
    NotANumber,
}

impl Runtime {
    #[inline(never)]
    pub(super) fn number(self: &Rc<Self>, i: &Number, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let mut places = match &i.value {
            Some(value) => {
                let value = self.eval(value, cx, frame)?;
                self.supplied(i, self.atomize(&value)?.into_iter().collect())?
            }
            None => {
                let selected = self.numbered(i, cx, frame)?;
                let counting = Counting { number: i, selected: &selected, frame };
                let numbers = self.count(&counting)?;
                numbers.into_iter().map(|n| Place::Number(Integer::from(n as i64))).collect()
            }
        };
        if let Some(start) = self.optional_avt(&i.start_at, cx, frame)? {
            rebase(&mut places, &start)?;
        }
        let text = self.format(i, &places, cx, frame)?;
        out.text(&text, None)
    }

    /// The numbers in the attribute `value`.
    fn supplied(&self, i: &Number, mut atoms: Vec<AtomicValue>) -> Result<Vec<Place>> {
        if i.compatible {
            atoms.truncate(1);
            if atoms.is_empty() {
                return Ok(vec![Place::NotANumber]);
            }
        }
        atoms
            .iter()
            .map(|atom| {
                let integer = match atom.plain() {
                    AtomicValue::Integer(n, _) => Some(n.clone()),
                    AtomicValue::Boolean(b) => Some(Integer::from(i64::from(*b))),
                    other => {
                        let number = nimloth_xdm::atomic::cast(other, AtomicType::Double).ok().and_then(|v| v.to_f64());
                        number.filter(|n| n.is_finite()).and_then(|n| {
                            let rounded = AtomicValue::Double(nimloth_xdm::atomic::round_half_up(n));
                            match nimloth_xdm::atomic::cast(&rounded, AtomicType::Integer) {
                                Ok(AtomicValue::Integer(n, _)) => Some(n),
                                _ => None,
                            }
                        })
                    }
                };
                match integer {
                    Some(n) if n >= Integer::from(0) => Ok(Place::Number(n)),
                    _ if i.compatible => Ok(Place::NotANumber),
                    _ => Err(Error::new("XTDE0980", format!("'{}' cannot be numbered", atom.string_value()))),
                }
            })
            .collect()
    }

    /// The node that gets a number.
    fn numbered(self: &Rc<Self>, i: &Number, cx: &Cx, frame: &Frame) -> Result<Node> {
        match &i.select {
            Some(select) => match self.eval(select, cx, frame)?.as_slice() {
                [Item::Node(node)] => Ok(node.clone()),
                _ => Err(Error::new("XTTE1000", "xsl:number needs a single node")),
            },
            None => match cx.item() {
                Some(Item::Node(node)) => Ok(node.clone()),
                _ => Err(Error::new("XTTE0990", "the context item is not a node")),
            },
        }
    }

    fn counts(self: &Rc<Self>, c: &Counting<'_, '_>, node: &Node) -> Result<bool> {
        match &c.number.count {
            Some(pattern) => self.matches(pattern, &Item::Node(node.clone()), c.frame),
            None => Ok(node.kind() == c.selected.kind() && node.name() == c.selected.name()),
        }
    }

    fn starts(self: &Rc<Self>, c: &Counting<'_, '_>, node: &Node) -> Result<bool> {
        match &c.number.from {
            _ if node.parent().is_none() => Ok(true),
            Some(pattern) => self.matches(pattern, &Item::Node(node.clone()), c.frame),
            None => Ok(false),
        }
    }

    /// The place marker of the selected node (§12.3).
    fn count(self: &Rc<Self>, c: &Counting<'_, '_>) -> Result<Vec<usize>> {
        if c.number.level == Level::Any {
            return self.count_any(c);
        }
        let mut found = Vec::new();
        let mut place = Some(c.selected.clone());
        while let Some(node) = place {
            self.budget().spend(1)?;
            let done = found.is_empty() || c.number.level == Level::Multiple;
            if done && self.counts(c, &node)? {
                found.push(node.clone());
            }
            if self.starts(c, &node)? {
                break;
            }
            place = node.parent();
        }
        found.reverse();
        found.iter().map(|node| self.position(c, node)).collect()
    }

    fn cache_key(c: &Counting<'_, '_>, place: &Node) -> Option<CountedKey> {
        if [&c.number.count, &c.number.from].into_iter().flatten().any(|p| uses_locals(p)) {
            return None;
        }
        Some((std::ptr::from_ref(c.number) as usize, place.identity().1))
    }

    fn keep_counted(&self, tree: &Node, key: CountedKey, numbers: HashMap<u32, usize>) {
        self.counted.borrow_mut().0.entry(tree.identity().0).or_default().insert(key, Rc::new(numbers));
        self.computed_for(tree, 0);
    }

    /// The number of a node among its siblings.
    fn position(self: &Rc<Self>, c: &Counting<'_, '_>, node: &Node) -> Result<usize> {
        let parent = match node.parent() {
            Some(parent) if !matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) => parent,
            _ => return Ok(1),
        };
        let key = Self::cache_key(c, &parent);
        let known = key.and_then(|key| self.counted.borrow().get(&parent, key));
        if let Some(number) = known.and_then(|k| k.get(&node.identity().1).copied()) {
            return Ok(number);
        }
        let mut numbers = HashMap::new();
        let mut number = 0;
        let mut alike = Alike::default();
        for child in parent.children() {
            self.budget().spend(1)?;
            if key.is_some() && c.number.count.is_none() {
                numbers.insert(child.identity().1, alike.next(&child));
                continue;
            }
            let is_last = key.is_none() && child == *node;
            if child == *node || self.counts(c, &child)? {
                number += 1;
                numbers.insert(child.identity().1, number);
            }
            if is_last {
                return Ok(number);
            }
        }
        let found = numbers.get(&node.identity().1).copied().unwrap_or(1);
        if let Some(key) = key {
            self.keep_counted(&parent, key, numbers);
        }
        Ok(found)
    }

    /// `level="any"`
    fn count_any(self: &Rc<Self>, c: &Counting<'_, '_>) -> Result<Vec<usize>> {
        let selected = c.selected.identity().1;
        // Attributes come after the element they belong to.
        let is_part = matches!(c.selected.kind(), NodeKind::Attribute | NodeKind::Namespace);
        let root = c.selected.root();
        let key = if is_part { None } else { Self::cache_key(c, &root) };
        if let Some(known) = key.and_then(|key| self.counted.borrow().get(&root, key)) {
            return Ok(known.get(&selected).copied().filter(|n| *n > 0).into_iter().collect());
        }
        let mut numbers = HashMap::new();
        let mut number = 0;
        let mut alike = Alike::default();
        for node in root.axis_within(Axis::DescendantOrSelf, self.budget())? {
            self.budget().spend(1)?;
            if key.is_none() && node > *c.selected {
                break;
            }
            if self.starts(c, &node)? {
                number = 0;
                alike = Alike::default();
            }
            if key.is_some() && c.number.count.is_none() {
                number = alike.next(&node);
            } else if self.counts(c, &node)? {
                number += 1;
            }
            numbers.insert(node.identity().1, number);
        }
        let Some(key) = key else {
            if is_part {
                if self.starts(c, c.selected)? {
                    number = 0;
                }
                if self.counts(c, c.selected)? {
                    number += 1;
                }
            }
            return Ok(Some(number).filter(|n| *n > 0).into_iter().collect());
        };
        let found = numbers.get(&selected).copied().filter(|n| *n > 0);
        self.keep_counted(&root, key, numbers);
        Ok(found.into_iter().collect())
    }

    /// Writes numbers as a string (§12.4).
    fn format(self: &Rc<Self>, i: &Number, places: &[Place], cx: &Cx, frame: &Frame) -> Result<String> {
        let get = |avt| self.optional_avt(avt, cx, frame);
        let format = Format::parse(&get(&i.format)?.unwrap_or(Cow::Borrowed("1")));
        let lang = get(&i.lang)?.filter(|l| !l.is_empty());
        let resources = &self.xpath.resources;
        if let Some(lang) = &lang {
            if nimloth_xdm::atomic::cast_from_str(lang, AtomicType::Language).is_err() {
                return Err(Error::new("XTDE0030", format!("'{lang}' is not a language")));
            }
        }
        if let Some(value) = get(&i.letter_value)? {
            if !matches!(value.trim_matches(is_xml_whitespace), "alphabetic" | "traditional") {
                return Err(Error::new("XTDE0030", format!("'{value}' is not permitted for letter-value")));
            }
        }
        let ordinal = get(&i.ordinal)?.filter(|o| !o.is_empty() && **o != *"no");
        let ordinal = ordinal.as_deref().map(|o| if o == "yes" { "" } else { o });
        let separator = get(&i.grouping_separator)?.filter(|s| !s.is_empty());
        let size = match get(&i.grouping_size)? {
            Some(size) if !size.trim_matches(is_xml_whitespace).is_empty() => Some(
                size.trim_matches(is_xml_whitespace)
                    .parse::<usize>()
                    .map_err(|_| Error::new("XTDE0030", format!("'{size}' is not permitted for grouping-size")))?,
            ),
            _ => None,
        };
        let grouping = separator.zip(size.filter(|s| *s > 0));
        let language = lang.as_deref().unwrap_or_else(|| resources.default_language());
        let mut out = format.before.clone();
        for (index, place) in places.iter().enumerate() {
            let (before, token) = match format.tokens.get(index) {
                Some((before, token)) => (before.as_str(), token.as_str()),
                // The last token and separator go on.
                None => match format.tokens.as_slice() {
                    [.., (before, token)] if format.tokens.len() > 1 => (before.as_str(), token.as_str()),
                    [(_, token)] => (".", token.as_str()),
                    _ => (".", "1"),
                },
            };
            if index > 0 {
                out.push_str(if before.is_empty() { "." } else { before });
            }
            match place {
                Place::NotANumber => out.push_str("NaN"),
                Place::Number(number) => {
                    let digits = number.to_string();
                    let (sign, digits) = match digits.strip_prefix('-') {
                        Some(digits) => ("-", digits),
                        None => ("", digits.as_str()),
                    };
                    // Tokens such as `1a` stand for no numbering that is known here.
                    let text = format_numeral(digits, token, language, ordinal).or_else(|e| match e.is("FODF1310") {
                        true => format_numeral(digits, "1", language, ordinal),
                        false => Err(e),
                    });
                    let mut text = text?;
                    if let Some((separator, size)) = &grouping {
                        text = grouped(&text, separator, *size);
                    }
                    out.push_str(sign);
                    out.push_str(&text);
                }
            }
        }
        out.push_str(&format.after);
        Ok(out)
    }
}

/// Puts a separator between groups of digits.
fn grouped(text: &str, separator: &str, size: usize) -> String {
    let digits = text.chars().take_while(|c| c.is_numeric()).count();
    if digits == 0 {
        return text.to_owned();
    }
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && i < digits && (digits - i) % size == 0 {
            out.push_str(separator);
        }
        out.push(c);
    }
    out
}

/// `start-at` (§12.1)
fn rebase(places: &mut [Place], start: &str) -> Result<()> {
    let starts: Vec<Integer> = start
        .split(is_xml_whitespace)
        .filter(|s| !s.is_empty())
        // Each is -?[0-9]+, without the plus sign of xs:integer.
        .map(|s| {
            match nimloth_xdm::atomic::cast_from_str(if s.starts_with('+') { "" } else { s }, AtomicType::Integer) {
                Ok(AtomicValue::Integer(n, _)) => Ok(n),
                _ => Err(Error::new("XTDE0030", format!("'{start}' is not a list of integers"))),
            }
        })
        .collect::<Result<_>>()?;
    let Some(last) = starts.last() else {
        return Err(Error::new("XTDE0030", "start-at is empty"));
    };
    for (index, place) in places.iter_mut().enumerate() {
        if let Place::Number(number) = place {
            let start = starts.get(index).unwrap_or(last);
            let shifted = number.checked_add(start).and_then(|n| n.checked_sub(&Integer::from(1)));
            *number = shifted.ok_or_else(|| Error::new("FOAR0002", "the number is too large"))?;
        }
    }
    Ok(())
}

/// Whether a pattern refers to local variables, whose values change.
fn uses_locals(pattern: &Pattern) -> bool {
    let xp = |xp: &Xp| match xp {
        Xp::Expression(_, variables, _) => variables.iter().any(|v| matches!(v, VarRef::Local(_))),
        Xp::Failure(_) => false,
    };
    let any = |predicates: &[Predicate]| predicates.iter().any(|p| xp(&p.expression));
    match pattern {
        Pattern::Item(predicates) => any(predicates),
        Pattern::Union(all) => all.iter().any(uses_locals),
        Pattern::Intersect(a, b) | Pattern::Except(a, b) | Pattern::Path(a, b) => uses_locals(a) || uses_locals(b),
        Pattern::Root => false,
        Pattern::Nodes(nodes) => xp(nodes),
        Pattern::Step(step) => any(&step.predicates),
        Pattern::Filter(base, predicates) => uses_locals(base) || any(predicates),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let parts = |f: &str| {
            let f = Format::parse(f);
            (f.before, f.tokens, f.after)
        };
        let s = str::to_owned;
        assert_eq!(parts("(1)"), (s("("), vec![(s(""), s("1"))], s(")")));
        assert_eq!(parts("1.a"), (s(""), vec![(s(""), s("1")), (s("."), s("a"))], s("")));
        assert_eq!(parts("*"), (s("*"), vec![(s(""), s("1"))], s("*")));
        assert_eq!(parts(""), (s(""), vec![(s(""), s("1"))], s("")));
        assert_eq!(grouped("1234567", ",", 3), "1,234,567");
    }
}
