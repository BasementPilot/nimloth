//! Serialization options in a prolog (XQuery 3.1 §2.2.4).

use nimloth_functions::{Resources, complete_output, read_output_parameters};
use nimloth_xdm::node::construct::{Tree, XQUERY};
use nimloth_xdm::{Error, ErrorCategory, Node, NodeKind, QName, Result, Span, WorkBudget, XmlVersion, namespaces, uri};
use nimloth_xml::{Method, OutputParams, ParseOptions};
use nimloth_xpath::StaticContext;

/// The names of the parameters that options can set (Serialization 3.1 §3).
const PARAMETERS: [&str; 20] = [
    "allow-duplicate-names",
    "byte-order-mark",
    "cdata-section-elements",
    "doctype-public",
    "doctype-system",
    "encoding",
    "escape-uri-attributes",
    "html-version",
    "include-content-type",
    "indent",
    "item-separator",
    "json-node-output-method",
    "media-type",
    "method",
    "normalization-form",
    "omit-xml-declaration",
    "standalone",
    "suppress-indentation",
    "undeclare-prefixes",
    "version",
];

/// The parameters that the options `output:*` describe. What they leave out
/// is as in `defaults`, where `None` stands for those of [`OutputParams`].
pub(crate) fn output_params(
    defaults: Option<&OutputParams>,
    options: &[(QName, String, Span)],
    context: &StaticContext,
    resources: &Resources,
    budget: &WorkBudget,
) -> Result<OutputParams> {
    let mut params = defaults.cloned().unwrap_or_default();
    let mut omits = defaults.is_some();
    complete_output(&mut params);
    let mut own: Vec<&(QName, String, Span)> = Vec::new();
    let mut document = None;
    for option in options.iter().filter(|(name, ..)| name.namespace() == Some(namespaces::OUTPUT)) {
        let (name, value, span) = option;
        let error = |code, message: String| Err(Error::new(code, message).with_span(*span));
        let local = name.local_name();
        let is_document = local == "parameter-document";
        if !is_document && !PARAMETERS.contains(&local) {
            return error("XQST0109", format!("there is no serialization parameter '{local}'"));
        }
        if own.iter().any(|(other, ..)| other.local_name() == local) || is_document && document.is_some() {
            return error("XQST0110", format!("the serialization parameter '{local}' is there twice"));
        }
        if is_document {
            document = Some((value, *span));
        } else {
            own.push(option);
        }
    }
    if let Some((location, span)) = document {
        let element = parameter_document(location, context, resources, budget).map_err(|e| e.with_span(span))?;
        let names = read_output_parameters(&element, &mut params).map_err(|e| match e.category() {
            ErrorCategory::Limit => e,
            _ => Error::new("XQST0115", e.message().to_owned()).with_span(span).with_cause(e),
        })?;
        omits |= names.iter().any(|n| n == "omit-xml-declaration");
    }
    // Each option is read by itself, so that errors have its place.
    for (name, value, span) in own {
        omits |= name.local_name() == "omit-xml-declaration";
        let element = parameter_element(name.local_name(), value, context)?;
        read_output_parameters(&element, &mut params)
            .map_err(|e| if e.is("SESU0011") { e } else { Error::new("SEPM0016", e.message().to_owned()) })
            .map_err(|e| e.with_span(*span))?;
    }
    // What a query can make, its output should have as well.
    // For HTML the parameter is the version of HTML.
    if params.version.is_none() && context.xml_version() == XmlVersion::V1_1 && params.method != Method::Html {
        params.version = Some("1.1".to_owned());
        // Such a document type declaration needs an XML declaration.
        if params.doctype_system.as_ref().is_some_and(|uri| !uri.is_empty()) && !omits {
            params.omit_xml_declaration = false;
        }
    }
    // `standalone` is a part of the XML declaration.
    if params.standalone.is_some() && !omits {
        params.omit_xml_declaration = false;
    }
    let absent = |v: &mut Option<String>| *v = v.take().filter(|v| !v.is_empty());
    absent(&mut params.doctype_public);
    absent(&mut params.doctype_system);
    Ok(params)
}

/// The element of a parameter document.
fn parameter_document(
    location: &str,
    context: &StaticContext,
    resources: &Resources,
    budget: &WorkBudget,
) -> Result<Node> {
    let absolute = match context.base_uri() {
        Some(base) => uri::resolve(base, location).unwrap_or_else(|| location.to_owned()),
        None => location.to_owned(),
    };
    let unreadable = |message: String| Error::new("XQST0119", format!("cannot read '{absolute}': {message}"));
    let root = match resources.document(&absolute) {
        Some(document) => document,
        None => {
            let bytes = resources.bytes(&absolute).ok_or_else(|| unreadable("there is no such resource".into()))?;
            let bytes = bytes.map_err(unreadable)?;
            let options = ParseOptions { document_uri: Some(absolute.clone()), ..resources.parse_options() };
            let document = nimloth_xml::parse_document_within(&bytes, &options, budget);
            document.map_err(|e| if is_limit(&e) { e } else { unreadable(e.message().to_owned()) })?.root()
        }
    };
    let element = root.children().find(|n| n.kind() == NodeKind::Element);
    element.ok_or_else(|| unreadable("it has no element".into()))
}

pub(crate) fn is_limit(error: &Error) -> bool {
    error.category() == ErrorCategory::Limit
}

/// The value of an option as it is in a parameter document, with the
/// namespaces of the module.
fn parameter_element(name: &str, value: &str, context: &StaticContext) -> Result<Node> {
    let mut prefix = "output".to_owned();
    while context.resolve_prefix(&prefix).is_some_and(|uri| uri != namespaces::OUTPUT) {
        prefix.push('_');
    }
    let of_output = |local: &str| QName::with_prefix(Some(&prefix), Some(namespaces::OUTPUT), local);
    let mut tree = Tree::new(None, false, &XQUERY);
    tree.start(&of_output("serialization-parameters"), true, true)?;
    for (prefix, uri) in context.namespaces().iter().filter(|(p, _)| *p != "xml") {
        tree.namespace(Some(prefix), uri)?;
    }
    if let Some(uri) = context.default_element_namespace() {
        tree.namespace(None, uri)?;
    }
    tree.start(&of_output(name), true, true)?;
    tree.attribute(&QName::local("value"), value, None, (false, false))?;
    tree.end()?;
    tree.end()?;
    tree.finish()
}
