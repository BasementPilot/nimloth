//! Remaining F&O 3.1 functions: URI escaping (§6), `fn:contains-token`
//! (§5.5.6), `fn:collation-key` (§5.3.5), `fn:random-number-generator`
//! (§16.3), node functions `fn:generate-id`, `fn:id`, `fn:idref`,
//! `fn:element-with-id`, `fn:nilled`, `fn:path` (§14) and
//! `fn:default-language` (§15.2).

use std::sync::Arc;

use nimloth_xdm::{AtomicType, AtomicValue, Error, Item, Node, NodeKind, QName, Result, Sequence, XdmMap, namespaces};

use super::Registrar;
use super::util::{collation, context_item, opt_node, string_arg, string_result};
use crate::context::FunctionContext;
use crate::library::NativeClosure;
use crate::signature::parse_sequence_type;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("encode-for-uri", &["xs:string?"], "xs:string", |ctx, a| {
        string_result(ctx, percent_encode(&string_arg(&a[0]), |c| c.is_ascii_alphanumeric() || "-_.~".contains(c)))
    });
    r.add("iri-to-uri", &["xs:string?"], "xs:string", |ctx, a| {
        string_result(
            ctx,
            percent_encode(&string_arg(&a[0]), |c| {
                (' '..='~').contains(&c) && !matches!(c, ' ' | '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
            }),
        )
    });
    r.add("escape-html-uri", &["xs:string?"], "xs:string", |ctx, a| {
        string_result(ctx, percent_encode(&string_arg(&a[0]), |c| (' '..='~').contains(&c)))
    });
    r.add_context("contains-token", &["xs:string*", "xs:string"], "xs:boolean", fn_contains_token);
    r.add_context("contains-token", &["xs:string*", "xs:string", "xs:string"], "xs:boolean", fn_contains_token);
    r.add_context("collation-key", &["xs:string"], "xs:base64Binary", fn_collation_key);
    r.add_context("collation-key", &["xs:string", "xs:string"], "xs:base64Binary", fn_collation_key);
    r.add_context("random-number-generator", &[], "map(xs:string, item())", fn_random_number_generator);
    r.add_context(
        "random-number-generator",
        &["xs:anyAtomicType?"],
        "map(xs:string, item())",
        fn_random_number_generator,
    );
    r.add_focus("generate-id", &[], "xs:string", |ctx, _| generate_id(Some(&node_of(context_item(ctx)?)?)));
    r.add("generate-id", &["node()?"], "xs:string", |_, a| generate_id(opt_node(&a[0])));
    r.add_focus("id", &["xs:string*"], "element()*", |ctx, a| ids(&a[0], &target(ctx, None)?, false));
    r.add("id", &["xs:string*", "node()"], "element()*", |ctx, a| ids(&a[0], &target(ctx, a.get(1))?, false));
    r.add_focus("element-with-id", &["xs:string*"], "element()*", |ctx, a| ids(&a[0], &target(ctx, None)?, true));
    r.add("element-with-id", &["xs:string*", "node()"], "element()*", |ctx, a| {
        ids(&a[0], &target(ctx, a.get(1))?, true)
    });
    r.add_focus("idref", &["xs:string*"], "node()*", |ctx, a| idrefs(ctx, &a[0], &target(ctx, None)?));
    r.add("idref", &["xs:string*", "node()"], "node()*", |ctx, a| idrefs(ctx, &a[0], &target(ctx, a.get(1))?));
    r.add_focus("nilled", &[], "xs:boolean?", |ctx, _| Ok(nilled(Some(&node_of(context_item(ctx)?)?))));
    r.add("nilled", &["node()?"], "xs:boolean?", |_, a| Ok(nilled(opt_node(&a[0]))));
    r.add_focus("path", &[], "xs:string?", |ctx, _| path(ctx, Some(&node_of(context_item(ctx)?)?)));
    r.add("path", &["node()?"], "xs:string?", |ctx, a| path(ctx, opt_node(&a[0])));
    // The host decides whether there is an XQuery processor (§16.3.1) and
    // an XSLT processor (§16.3.2).
    for params in [&["xs:string"][..], &["xs:string", "map(*)"][..]] {
        r.add_context("load-xquery-module", params, "map(*)", |ctx, a| {
            let uri = string_arg(&a[0]);
            let options = a.get(1).cloned().unwrap_or_else(|| Sequence::one(Item::Map(XdmMap::new())));
            match ctx.module_loader() {
                Some(loader) => loader.load(ctx, &uri, &options),
                None => Err(Error::new("FOQM0006", "no XQuery processor is available")),
            }
        });
    }
    r.add_context("transform", &["map(*)"], "map(*)", |ctx, a| match ctx.transformer() {
        Some(transformer) => transformer.transform(ctx, &a[0]),
        None => Err(Error::new("FOXT0004", "fn:transform is not enabled")),
    });
    r.add_context("default-language", &[], "xs:language", |ctx, _| {
        Ok(Sequence::from(Item::Atomic(AtomicValue::String(ctx.default_language().into(), AtomicType::Language))))
    });
}

/// Percent-encodes (as UTF-8) every character for which `keep` is false.
fn percent_encode(s: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if keep(c) {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn fn_contains_token(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let collation = collation(ctx, a.get(2))?;
    let token = string_arg(&a[1]);
    let token = token.trim_matches(is_whitespace);
    if token.is_empty() {
        return Ok(Sequence::from(false));
    }
    for item in a[0].iter() {
        let s = item.string_value()?;
        for t in s.split(is_whitespace).filter(|t| !t.is_empty()) {
            collation.charge(t.len() + token.len(), ctx.budget())?;
            if collation.equal(t, token) {
                return Ok(Sequence::from(true));
            }
        }
    }
    Ok(Sequence::from(false))
}

fn fn_collation_key(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let collation = collation(ctx, a.get(1))?;
    // For the supported collations, ordering by the UTF-8 bytes of the
    // folded string is the collation order (UTF-8 preserves code point
    // order), and equal keys mean equal strings under the collation.
    let text = string_arg(&a[0]);
    collation.charge(text.len(), ctx.budget())?;
    let key = collation.key(&text).into_owned();
    let bytes: Arc<[u8]> = Arc::from(key.into_bytes());
    Ok(Sequence::from(Item::Atomic(AtomicValue::Binary(bytes, AtomicType::Base64Binary))))
}

/// SplitMix64 (Steele, Lea and Flood): a small, well-distributed generator.
fn split_mix(state: u64) -> (u64, u64) {
    let next = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = next;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (next, z ^ (z >> 31))
}

/// FNV-1a hash of the seed's type and value.
fn seed_hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn state_arg(seq: &Sequence) -> u64 {
    match seq.first() {
        Some(Item::Atomic(AtomicValue::Integer(i, _))) => i.to_i64().map_or(0, |v| v as u64),
        _ => 0,
    }
}

fn state_item(state: u64) -> Sequence {
    Sequence::from(Item::Atomic(AtomicValue::integer(state as i64)))
}

fn closure(params: &[&str], result: &str, state: u64, function: crate::NativeFunction) -> Result<Item> {
    let bad = || Error::new("FOER0000", "invalid internal signature");
    let params = params.iter().map(|p| parse_sequence_type(p).ok_or_else(bad)).collect::<Result<Vec<_>>>()?;
    Ok(Item::Function(Arc::new(NativeClosure {
        name: None,
        params,
        result: parse_sequence_type(result).ok_or_else(bad)?,
        captured: vec![state_item(state)],
        function,
    })))
}

/// The map returned by `fn:random-number-generator` for a state.
fn generator(state: u64) -> Result<Sequence> {
    let (next_state, bits) = split_mix(state);
    let number = (bits >> 11) as f64 / (1u64 << 53) as f64;
    let mut map = XdmMap::new();
    map.insert(AtomicValue::string("number"), Sequence::from(Item::Atomic(AtomicValue::Double(number))));
    map.insert(
        AtomicValue::string("next"),
        Sequence::from(closure(&[], "map(xs:string, item())", next_state, |_, a| generator(state_arg(&a[0])))?),
    );
    map.insert(
        AtomicValue::string("permute"),
        Sequence::from(closure(&["item()*"], "item()*", next_state, |ctx, a| {
            // Copying and shuffling.
            ctx.budget().spend_items(a[1].len().saturating_mul(2))?;
            let mut state = state_arg(&a[0]);
            let mut items = a[1].to_vec();
            // Fisher–Yates shuffle.
            for i in (1..items.len()).rev() {
                let (s, bits) = split_mix(state);
                state = s;
                let j = (bits % (i as u64 + 1)) as usize;
                items.swap(i, j);
            }
            Ok(Sequence::from_vec(items))
        })?),
    );
    Ok(Sequence::from(map))
}

fn fn_random_number_generator(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    // Without a seed the generator is still deterministic within one
    // evaluation (F&O §16.3.1): seed it from the stable current dateTime. The
    // numbers are the same in every evaluation if there is no clock.
    let seed = match a.first().and_then(|s| s.first()) {
        Some(Item::Atomic(v)) => format!("{}:{}", v.atomic_type().local_name(), v.string_value()),
        _ => ctx.clock().now().map(|now| now.format(AtomicType::DateTime)).unwrap_or_default(),
    };
    generator(seed_hash(&seed))
}

fn node_of(item: Item) -> Result<Node> {
    match item {
        Item::Node(n) => Ok(n),
        _ => Err(Error::new("XPTY0004", "the context item is not a node")),
    }
}

fn generate_id(node: Option<&Node>) -> Result<Sequence> {
    Ok(Sequence::from(match node {
        Some(n) => {
            let (_, _, namespace) = n.identity();
            let (tree, index) = n.lasting_identity();
            let namespace = if namespace == 0 { String::new() } else { format!("s{namespace}") };
            format!("d{tree}n{index}{namespace}")
        }
        None => String::new(),
    }))
}

/// The root of the tree searched by `fn:id` and `fn:idref`: it must be a
/// document node (`FODC0001`).
fn target(ctx: &dyn FunctionContext, arg: Option<&Sequence>) -> Result<Node> {
    let node = match arg {
        Some(seq) => opt_node(seq).cloned().ok_or_else(|| Error::new("XPTY0004", "expected a node"))?,
        None => node_of(context_item(ctx)?)?,
    };
    let root = node.root();
    if root.kind() != NodeKind::Document {
        return Err(Error::new("FODC0001", "the tree is not rooted at a document node"));
    }
    Ok(root)
}

fn tokens(arg: &Sequence) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in arg.iter() {
        out.extend(item.string_value()?.split(is_whitespace).filter(|t| !t.is_empty()).map(str::to_owned));
    }
    Ok(out)
}

/// `fn:id` and `fn:element-with-id` differ for elements whose own content is
/// the ID: the former returns the element itself, the latter its parent.
fn ids(arg: &Sequence, root: &Node, element_with_id: bool) -> Result<Sequence> {
    let document = root.document();
    let mut found = Vec::new();
    for t in tokens(arg)? {
        let owner = document.element_with_id(&t);
        if element_with_id {
            found.extend(owner);
            continue;
        }
        // An attribute of the owner, or an element with the ID as content;
        // the first in document order if there are both.
        let by_attribute =
            owner.filter(|o| o.attributes().any(|a| a.is_id() && a.string_value().trim_matches(is_whitespace) == t));
        found.extend([by_attribute, document.element_with_id_content(&t)].into_iter().flatten().min());
    }
    found.sort();
    found.dedup();
    Ok(found.into_iter().map(Item::Node).collect())
}

fn idrefs(ctx: &dyn FunctionContext, arg: &Sequence, root: &Node) -> Result<Sequence> {
    // Unlike those of fn:id, the strings are not split.
    let wanted: std::collections::HashSet<String> =
        arg.iter().filter_map(|i| Some(i.as_atomic()?.string_value().trim().to_owned())).collect();
    if wanted.is_empty() {
        return Ok(Sequence::empty());
    }
    let candidates = root.document().idref_attributes();
    ctx.budget().spend_items(candidates.len())?;
    let found: Vec<Item> = candidates
        .into_iter()
        .filter(|a| a.string_value().split(is_whitespace).any(|t| wanted.contains(t)))
        .map(Item::Node)
        .collect();
    Ok(Sequence::from_vec(found))
}

fn nilled(node: Option<&Node>) -> Sequence {
    match node {
        Some(n) if n.kind() == NodeKind::Element => Sequence::from(n.is_nilled()),
        _ => Sequence::empty(),
    }
}

fn eqname(q: &QName) -> String {
    format!("Q{{{}}}{}", q.namespace().unwrap_or(""), q.local_name())
}

/// The position of `node` among its preceding siblings of the same kind
/// (and name, for elements and processing instructions).
fn sibling_position(ctx: &dyn FunctionContext, node: &Node) -> Result<usize> {
    let mut n = 1;
    if let Some(parent) = node.parent() {
        for sibling in parent.children() {
            ctx.budget().spend(1)?;
            if sibling == *node {
                break;
            }
            if sibling.kind() == node.kind() && sibling.name() == node.name() {
                n += 1;
            }
        }
    }
    Ok(n)
}

fn path(ctx: &dyn FunctionContext, node: Option<&Node>) -> Result<Sequence> {
    let Some(node) = node else {
        return Ok(Sequence::empty());
    };
    let mut segments = Vec::new();
    let mut current = Some(node.clone());
    let mut root = node.clone();
    while let Some(n) = current {
        let segment = match n.kind() {
            NodeKind::Document => None,
            NodeKind::Element if n.parent().is_some() => {
                Some(format!("{}[{}]", n.name().map(eqname).unwrap_or_default(), sibling_position(ctx, &n)?))
            }
            NodeKind::Attribute => Some(match n.name() {
                Some(q) if q.namespace().is_some() => format!("@{}", eqname(q)),
                Some(q) => format!("@{}", q.local_name()),
                None => "@*".to_owned(),
            }),
            NodeKind::Text if n.parent().is_some() => Some(format!("text()[{}]", sibling_position(ctx, &n)?)),
            NodeKind::Comment if n.parent().is_some() => Some(format!("comment()[{}]", sibling_position(ctx, &n)?)),
            NodeKind::ProcessingInstruction if n.parent().is_some() => Some(format!(
                "processing-instruction({})[{}]",
                n.name().map(|q| q.local_name()).unwrap_or(""),
                sibling_position(ctx, &n)?
            )),
            NodeKind::Namespace => Some(match n.name() {
                Some(q) if !q.local_name().is_empty() => format!("namespace::{}", q.local_name()),
                _ => format!("namespace::*[Q{{{}}}local-name()=\"\"]", namespaces::FN),
            }),
            // A parentless element, text, comment or processing instruction.
            _ => None,
        };
        root = n.clone();
        current = n.parent();
        // The root of the tree has no step of its own.
        if let (Some(s), Some(_)) = (segment, &current) {
            segments.push(s);
        }
    }
    segments.reverse();
    let prefix =
        if root.kind() == NodeKind::Document { String::new() } else { format!("Q{{{}}}root()", namespaces::FN) };
    let text = if segments.is_empty() {
        if prefix.is_empty() { "/".to_owned() } else { prefix }
    } else {
        format!("{prefix}/{}", segments.join("/"))
    };
    Ok(Sequence::from(text.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(percent_encode("a b/é", |c| c.is_ascii_alphanumeric()), "a%20b%2F%C3%A9");
    }

    #[test]
    fn generator_is_deterministic() {
        let a = generator(42).unwrap();
        let b = generator(42).unwrap();
        let number = |s: &Sequence| match s.first() {
            Some(Item::Map(m)) => m.get(&AtomicValue::string("number")).and_then(|v| v.first().cloned()),
            _ => None,
        };
        assert_eq!(format!("{:?}", number(&a)), format!("{:?}", number(&b)));
    }
}
