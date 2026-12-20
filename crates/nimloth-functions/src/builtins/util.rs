//! Helpers for argument access. Arguments have already passed the function
//! conversion rules, so their shapes match the declared signature.

use std::borrow::Cow;

use nimloth_xdm::{AtomicValue, Error, Item, Node, Result, Sequence, WorkBudget, namespaces};

use crate::context::FunctionContext;

/// The single optional atomic value of an argument.
pub(crate) fn opt_atomic(arg: &Sequence) -> Option<&AtomicValue> {
    arg.first().and_then(Item::as_atomic)
}

/// The string value of an `xs:string?` argument (`""` when empty).
/// Converted arguments of atomic type are always atomic values.
pub(crate) fn string_arg(arg: &Sequence) -> Cow<'_, str> {
    opt_string(arg).unwrap_or_default()
}

/// An `xs:string?` argument, `None` when empty.
pub(crate) fn opt_string(arg: &Sequence) -> Option<Cow<'_, str>> {
    arg.first().and_then(Item::as_atomic).map(AtomicValue::string_value_cow)
}

/// An `xs:integer` argument as `i128`.
pub(crate) fn integer_arg(arg: &Sequence) -> Result<i128> {
    match opt_atomic(arg) {
        Some(AtomicValue::Integer(i, _)) => {
            // Positions and precisions beyond i128 behave like the extreme
            // values, so saturating is exact for every caller.
            Ok(i.to_i128().unwrap_or(if i.signum() < 0 { i128::MIN } else { i128::MAX }))
        }
        _ => Err(Error::new("XPTY0004", "expected an xs:integer argument")),
    }
}

/// An `xs:double` argument.
pub(crate) fn double_arg(arg: &Sequence) -> f64 {
    opt_atomic(arg).and_then(AtomicValue::to_f64).unwrap_or(f64::NAN)
}

/// A `node()?` argument.
pub(crate) fn opt_node(arg: &Sequence) -> Option<&Node> {
    arg.first().and_then(Item::as_node)
}

/// The atomized value (`fn:data`) within the limits of the evaluation.
pub(crate) fn atomize(ctx: &dyn FunctionContext, value: &Sequence) -> Result<Vec<AtomicValue>> {
    value.atomize_within(ctx.budget(), ctx.limits().max_sequence_length)
}

/// The string value of the context item.
pub(crate) fn context_string(ctx: &dyn FunctionContext) -> Result<String> {
    context_item(ctx)?.string_value_within(ctx.budget())
}

/// Wraps a boolean result.
pub(crate) fn boolean(b: bool) -> Result<Sequence> {
    Ok(Sequence::from(AtomicValue::Boolean(b)))
}

/// Wraps a string result, checking the string-length limit.
pub(crate) fn string_result(ctx: &dyn FunctionContext, s: String) -> Result<Sequence> {
    ctx.limits().check_string_length(s.len())?;
    Ok(Sequence::from(AtomicValue::string(s)))
}

pub(crate) use crate::collation::Collation;

/// Resolves a collation argument (an absent argument means the default
/// collation). Unsupported collation URIs raise `FOCH0002`.
pub(crate) fn collation(ctx: &dyn FunctionContext, arg: Option<&Sequence>) -> Result<Collation> {
    let uri = match arg {
        Some(a) => string_arg(a),
        None => Cow::Borrowed(ctx.default_collation()),
    };
    if uri == namespaces::CODEPOINT_COLLATION && ctx.collation_alias(&uri).is_none() {
        return Ok(Collation::Codepoint);
    }
    // A relative collation URI is resolved against the static base URI
    // (F&O §5.3.1).
    let uri = if nimloth_xdm::uri::is_absolute(&uri) {
        uri
    } else {
        ctx.static_base_uri().and_then(|base| nimloth_xdm::uri::resolve(base, &uri)).map_or(uri, Cow::Owned)
    };
    crate::collation::by_uri(ctx.collation_alias(&uri).unwrap_or(&uri), namespaces::CODEPOINT_COLLATION)
}

/// Equality of atomic values for `fn:distinct-values`, `fn:index-of` and
/// `fn:deep-equal`: strings compare under the collation.
pub(crate) fn atomic_equal(
    c: &Collation,
    a: &AtomicValue,
    b: &AtomicValue,
    tz: i16,
    budget: &WorkBudget,
) -> Result<bool> {
    Ok(match (a.as_str(), b.as_str()) {
        (Some(x), Some(y)) if *c != Collation::Codepoint => {
            c.charge(x.len() + y.len(), budget)?;
            c.equal(x, y)
        }
        _ => nimloth_xdm::atomic::values_equal_for_grouping(a, b, tz),
    })
}

/// The context item as a node, for the zero-argument forms of node
/// functions (`XPDY0002` if absent, `XPTY0004` if not a node).
pub(crate) fn context_node(ctx: &dyn FunctionContext) -> Result<Node> {
    match crate::context::require_context_item(ctx)? {
        Item::Node(n) => Ok(n),
        _ => Err(Error::new("XPTY0004", "the context item is not a node")),
    }
}

/// The context item (`XPDY0002` if absent).
pub(crate) fn context_item(ctx: &dyn FunctionContext) -> Result<Item> {
    crate::context::require_context_item(ctx)
}

/// `fn:round` semantics on doubles (half towards positive infinity),
/// used for positions in `fn:substring` and `fn:subsequence`.
pub(crate) fn round_half_up(x: f64) -> f64 {
    if x.is_finite() { (x + 0.5).floor() } else { x }
}
