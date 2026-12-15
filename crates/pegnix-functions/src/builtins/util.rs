//! Helpers for argument access. Arguments have already passed the function
//! conversion rules, so their shapes match the declared signature.

use pegnix_xdm::{AtomicValue, Error, Item, Node, Result, Sequence, namespaces};

use crate::context::FunctionContext;

/// The single optional atomic value of an argument.
pub(crate) fn opt_atomic(arg: &Sequence) -> Option<&AtomicValue> {
    arg.first().and_then(Item::as_atomic)
}

/// The string value of an `xs:string?` argument (`""` when empty).
/// Converted arguments of atomic type are always atomic values.
pub(crate) fn string_arg(arg: &Sequence) -> String {
    opt_string(arg).unwrap_or_default()
}

/// An `xs:string?` argument, `None` when empty.
pub(crate) fn opt_string(arg: &Sequence) -> Option<String> {
    arg.first().and_then(Item::as_atomic).map(AtomicValue::string_value)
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

/// Wraps a boolean result.
pub(crate) fn boolean(b: bool) -> Result<Sequence> {
    Ok(Sequence::from(AtomicValue::Boolean(b)))
}

/// Wraps a string result, checking the string-length limit.
pub(crate) fn string_result(ctx: &dyn FunctionContext, s: String) -> Result<Sequence> {
    ctx.limits().check_string_length(s.len())?;
    Ok(Sequence::from(AtomicValue::string(s)))
}

/// The collations Pegnix supports (F&O 3.1 §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Collation {
    /// The Unicode codepoint collation (§5.3.2).
    Codepoint,
    /// The HTML ASCII case-insensitive collation (§5.3.5).
    HtmlAsciiCaseInsensitive,
}

/// URI of the HTML ASCII case-insensitive collation.
const HTML_ASCII_CASE_INSENSITIVE: &str =
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

impl Collation {
    /// Applies the collation's folding; both supported collations compare
    /// the folded strings by codepoint. ASCII case folding preserves byte
    /// offsets, so positions in the folded string are valid in the original.
    pub(crate) fn fold<'a>(self, s: &'a str) -> std::borrow::Cow<'a, str> {
        match self {
            Collation::Codepoint => std::borrow::Cow::Borrowed(s),
            Collation::HtmlAsciiCaseInsensitive => std::borrow::Cow::Owned(s.to_ascii_lowercase()),
        }
    }
}

/// Resolves a collation argument. Unsupported collation URIs (including the
/// optional UCA family) raise `FOCH0002`.
pub(crate) fn collation(ctx: &dyn FunctionContext, arg: Option<&Sequence>) -> Result<Collation> {
    let uri = match arg {
        Some(a) => string_arg(a),
        None => return Ok(Collation::Codepoint),
    };
    // A relative collation URI is resolved against the static base URI
    // (F&O §5.3.1).
    let uri = if pegnix_xdm::uri::is_absolute(&uri) {
        uri
    } else {
        ctx.static_base_uri().and_then(|base| pegnix_xdm::uri::resolve(base, &uri)).unwrap_or(uri)
    };
    if uri == namespaces::CODEPOINT_COLLATION || uri == ctx.default_collation() {
        Ok(Collation::Codepoint)
    } else if uri == HTML_ASCII_CASE_INSENSITIVE {
        Ok(Collation::HtmlAsciiCaseInsensitive)
    } else {
        Err(Error::new("FOCH0002", format!("unsupported collation '{uri}'")))
    }
}

/// Validates a collation argument for functions that only support the
/// codepoint collation semantics.
pub(crate) fn check_collation(ctx: &dyn FunctionContext, arg: Option<&Sequence>) -> Result<()> {
    match collation(ctx, arg)? {
        Collation::Codepoint => Ok(()),
        Collation::HtmlAsciiCaseInsensitive => {
            Err(Error::unsupported("the HTML ASCII case-insensitive collation is not supported by this function yet"))
        }
    }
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
