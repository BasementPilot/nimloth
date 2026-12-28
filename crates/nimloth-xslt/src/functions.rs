//! The functions that XSLT adds to those of XPath (§20).

use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use nimloth_functions::{FunctionContext, FunctionDefinition, FunctionLibrary, FunctionSignature, parse_sequence_type};
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::chars::trim_xml_whitespace;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{
    AtomicValue, Error, Item, Node, NodeKind, QName, Result, SchemaType, Sequence, WorkBudget, namespaces, uri,
};

use crate::ir::{Program, Visibility};
use crate::run::tree::{CopyMode, Tree, XSLT, check_copy, copy_alone};
use crate::run::{Dynamic, Runtime, runtime};
use crate::tree::{XSL, expand};

type Context<'a> = &'a mut dyn FunctionContext;

/// Adds a function in the namespace of functions.
fn add(
    library: &mut FunctionLibrary,
    name: &str,
    params: &[&str],
    result: &str,
    implementation: impl Fn(Context<'_>, &[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
) -> Result<()> {
    library.register(define(name, params, result, implementation)?)
}

/// The same for a function that reads the part of the dynamic context that
/// XSLT adds.
fn add_contextual(
    library: &mut FunctionLibrary,
    name: &str,
    params: &[&str],
    result: &str,
    implementation: impl Fn(&Dynamic, &[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
) -> Result<()> {
    let definition = define(name, params, result, move |ctx, args| {
        let dynamic = runtime(ctx)?.current.borrow().clone();
        implementation(&dynamic, args)
    })?;
    // The value is there already.
    library.register(definition.constant_time())
}

/// The same for a function that reads the context item.
fn add_focused(
    library: &mut FunctionLibrary,
    name: &str,
    params: &[&str],
    result: &str,
    implementation: impl Fn(Context<'_>, &[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
) -> Result<()> {
    library.register(define(name, params, result, implementation)?.focus_dependent())
}

fn define(
    name: &str,
    params: &[&str],
    result: &str,
    implementation: impl Fn(Context<'_>, &[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
) -> Result<FunctionDefinition> {
    let ty =
        |text: &str| parse_sequence_type(text).ok_or_else(|| Error::new("XPST0051", format!("'{text}' is not a type")));
    let params = params.iter().map(|p| ty(p)).collect::<Result<_>>()?;
    let name = QName::with_prefix(Some("fn"), Some(namespaces::FN), name);
    let signature = FunctionSignature::new(name, params, ty(result)?);
    Ok(FunctionDefinition::of_host(signature, Arc::new(implementation)))
}

/// The functions for expressions that are evaluated statically (§9.7).
/// `streaming` says whether the processor has the streaming feature (§27.5).
pub(crate) fn static_library(streaming: bool) -> Result<Arc<FunctionLibrary>> {
    static LIBRARIES: [OnceLock<Arc<FunctionLibrary>>; 2] = [OnceLock::new(), OnceLock::new()];
    let known = if streaming { &LIBRARIES[1] } else { &LIBRARIES[0] };
    if let Some(library) = known.get() {
        return Ok(Arc::clone(library));
    }
    let mut library = (*FunctionLibrary::standard()).clone();
    let l = &mut library;
    add(l, "system-property", &["xs:string"], "xs:string", move |ctx, args| system_property(ctx, args, streaming))?;
    add(l, "available-system-properties", &[], "xs:QName*", |_, _| {
        let name = |local: &str| Item::Atomic(AtomicValue::QName(QName::with_prefix(Some("xsl"), Some(XSL), local)));
        Ok(PROPERTIES.iter().map(|(local, _)| name(local)).collect())
    })?;
    add(l, "element-available", &["xs:string"], "xs:boolean", element_available)?;
    add(l, "function-available", &["xs:string"], "xs:boolean", function_available)?;
    add(l, "function-available", &["xs:string", "xs:integer"], "xs:boolean", function_available)?;
    add(l, "type-available", &["xs:string"], "xs:boolean", type_available)?;
    Ok(Arc::clone(known.get_or_init(|| Arc::new(library))))
}

/// The functions for the expressions of a package, without its own.
pub(crate) fn library(package: usize, streaming: bool) -> Result<FunctionLibrary> {
    let mut library = (*static_library(streaming)?).clone();
    let l = &mut library;
    add(l, "current", &[], "item()", |ctx, _| {
        ctx.initial_item()
            .cloned()
            .map(Sequence::one)
            .ok_or_else(|| Error::new("XTDE1360", "fn:current is called without context item"))
    })?;
    add_dynamic(l)?;
    add_node_set(l)?;
    add(l, "document", &["item()*"], "node()*", document)?;
    add(l, "document", &["item()*", "node()"], "node()*", document)?;
    // They take the steps for what they go through: the result is usually there already.
    let params = ["xs:string", "xs:anyAtomicType*", "node()"];
    let of_tree = define("key", &params[..2], "node()*", move |ctx, args| key(ctx, args, package))?;
    let of_node = define("key", &params, "node()*", move |ctx, args| key(ctx, args, package))?;
    for (definition, params) in [(of_tree.focus_dependent(), &params[..2]), (of_node, &params[..])] {
        // Dynamic calls do not see the names of the keys (§5.3.2).
        let unknown = || Error::new("XTDE1260", "fn:key does not know the names of keys in a dynamic call");
        let refused = define("key", params, "node()*", move |_, _| Err(unknown()))?;
        l.register(definition.constant_time().when_looked_up(refused.clone()).when_referred(refused))?;
    }
    for (name, public, code) in
        [("unparsed-entity-uri", false, "XTDE1370"), ("unparsed-entity-public-id", true, "XTDE1380")]
    {
        let result = if public { "xs:string" } else { "xs:anyURI" };
        add_focused(l, name, &["xs:string"], result, move |ctx, args| unparsed_entity(ctx, args, public, code))?;
        add(l, name, &["xs:string", "node()"], result, move |ctx, args| unparsed_entity(ctx, args, public, code))?;
    }
    add_focused(l, "copy-of", &[], "item()", |ctx, _| {
        let item = focus(ctx)?;
        copy_of(ctx, &item)
    })?;
    add(l, "copy-of", &["item()*"], "item()*", |ctx, args| copy_of(ctx, first(args)))?;
    add_focused(l, "snapshot", &[], "item()", |ctx, _| {
        let item = focus(ctx)?;
        snapshots(&runtime(ctx)?, &item, ctx.budget())
    })?;
    add(l, "snapshot", &["item()*"], "item()*", |ctx, args| snapshots(&runtime(ctx)?, first(args), ctx.budget()))?;
    add(l, "stream-available", &["xs:string?"], "xs:boolean", |ctx, args| {
        let uri = text(args, 0);
        let base = ctx.static_base_uri().map(str::to_owned);
        let found = !uri.is_empty()
            && (matches!(read(ctx, &uri, base.as_deref()), Ok(Some(_))) || starts_well(ctx, &uri, base.as_deref()));
        Ok(atom(AtomicValue::Boolean(found)))
    })?;
    add_accumulators(l, package)?;
    Ok(library)
}

/// Functions for the parts of the dynamic context that XSLT adds.
fn add_dynamic(l: &mut FunctionLibrary) -> Result<()> {
    add_contextual(l, "current-group", &[], "item()*", |dynamic, _| {
        let group = dynamic.group.clone();
        group.ok_or_else(|| Error::new("XTDE1061", "there is no current group"))
    })?;
    add_contextual(l, "current-grouping-key", &[], "xs:anyAtomicType*", |dynamic, _| {
        let key = dynamic.group_key.clone();
        key.ok_or_else(|| Error::new("XTDE1071", "there is no current grouping key"))
    })?;
    let no_group = || Error::new("XTDE3480", "there is no current merge group");
    add(l, "current-merge-group", &[], "item()*", move |ctx, _| {
        let group = runtime(ctx)?.current.borrow().merge_group.clone().ok_or_else(no_group)?;
        Ok(group.sources.iter().flat_map(|(_, items)| items.iter().cloned()).collect())
    })?;
    add_contextual(l, "current-merge-group", &["xs:string"], "item()*", move |dynamic, args| {
        let group = dynamic.merge_group.clone().ok_or_else(no_group)?;
        let wanted = text(args, 0);
        let found = group.sources.iter().find(|(name, _)| name.as_deref() == Some(wanted.as_str()));
        found
            .map(|(_, items)| items.clone())
            .ok_or_else(|| Error::new("XTDE3490", format!("there is no merge source '{wanted}'")))
    })?;
    add_contextual(l, "current-merge-key", &[], "xs:anyAtomicType*", |dynamic, _| {
        let key = dynamic.merge_key.clone();
        key.ok_or_else(|| Error::new("XTDE3510", "there is no current merge key"))
    })?;
    add_contextual(l, "current-output-uri", &[], "xs:anyURI?", |dynamic, _| {
        let uri = dynamic.output_uri.clone();
        Ok(uri.map(|u| atom(AtomicValue::AnyUri(Arc::from(&*u)))).unwrap_or_default())
    })?;
    add_contextual(l, "regex-group", &["xs:integer"], "xs:string", |dynamic, args| {
        let groups = dynamic.regex.clone();
        let group = groups.zip(number(args, 0).filter(|i| *i >= 0.0)).and_then(|(g, i)| g.get(i as usize).cloned());
        Ok(atom(AtomicValue::string(group.unwrap_or_default())))
    })
}

/// `exsl:node-set`, which stylesheets for XSLT 1.0 need to look into
/// temporary trees. Here these are nodes anyway; an atomic value becomes a
/// text node.
fn add_node_set(library: &mut FunctionLibrary) -> Result<()> {
    use nimloth_xdm::{DocumentBuilder, LoneNode};
    let name = QName::with_prefix(Some("exsl"), Some("http://exslt.org/common"), "node-set");
    let signature = {
        let model = define("node-set", &["item()*"], "node()*", |_, _| Ok(Sequence::empty()))?;
        FunctionSignature { name, ..model.signature().clone() }
    };
    library.register(FunctionDefinition::of_host(
        signature,
        Arc::new(|ctx, args| {
            let mut out = Vec::new();
            for item in args.iter().flat_map(Sequence::iter) {
                ctx.budget().spend(1)?;
                out.push(match item {
                    Item::Node(_) => item.clone(),
                    Item::Atomic(value) => {
                        let text = value.string_value();
                        Item::Node(DocumentBuilder::lone(LoneNode::Text(&text), None)?)
                    }
                    _ => return Err(Error::new("XPTY0004", "exsl:node-set needs nodes or atomic values")),
                });
            }
            Ok(Sequence::from_vec(out))
        }),
    ))
}

fn add_accumulators(library: &mut FunctionLibrary, package: usize) -> Result<()> {
    for (name, after) in [("accumulator-before", false), ("accumulator-after", true)] {
        add_focused(library, name, &["xs:string"], "item()*", move |ctx, args| accumulator(ctx, args, package, after))?;
    }
    Ok(())
}

/// The functions for `xsl:evaluate` in a package (§10.4.1): without those
/// of XSLT, and only with public functions of the stylesheet.
pub(crate) fn evaluation_library(program: &Program, package: usize) -> Result<FunctionLibrary> {
    let mut library = (*FunctionLibrary::standard()).clone();
    add_accumulators(&mut library, package)?;
    // Extension functions, unless the package has its own with the name.
    let own = program.packages.get(package).map(|p| &p.functions);
    let is_free = |f: &FunctionDefinition| {
        let (arity, _) = f.signature().arity_range();
        own.is_none_or(|own| !own.contains_key(&(f.name().clone(), arity)))
    };
    for function in program.extensions.iter().filter(|f| is_free(f)) {
        library.register((**function).clone())?;
    }
    let Some(package) = program.packages.get(package) else { return Ok(library) };
    for ((name, arity), (_, visibility)) in &package.functions {
        if !matches!(visibility, Visibility::Public | Visibility::Final) || library.lookup(name, *arity).is_some() {
            continue;
        }
        if let Some(definition) = package.library.lookup(name, *arity) {
            if let Some(found) = definition.found() {
                library.register((*found).clone())?;
            }
        }
    }
    Ok(library)
}

fn atom(value: AtomicValue) -> Sequence {
    Sequence::one(Item::Atomic(value))
}

fn first(args: &[Sequence]) -> &[Item] {
    args.first().map(Sequence::as_slice).unwrap_or_default()
}

fn atomic(args: &[Sequence], index: usize) -> Option<&AtomicValue> {
    args.get(index).and_then(Sequence::first).and_then(Item::as_atomic)
}

/// An argument as a string; `""` if it is empty.
fn text(args: &[Sequence], index: usize) -> String {
    atomic(args, index).map(AtomicValue::string_value).unwrap_or_default()
}

fn number(args: &[Sequence], index: usize) -> Option<f64> {
    atomic(args, index).and_then(AtomicValue::to_f64)
}

fn focus(ctx: &dyn FunctionContext) -> Result<[Item; 1]> {
    ctx.context_item().cloned().map(|i| [i]).ok_or_else(|| Error::new("XPDY0002", "there is no context item"))
}

/// Expands the name in the first argument. Names without prefix are in the
/// namespace `default`.
fn name(ctx: &dyn FunctionContext, args: &[Sequence], code: &str, default: Option<&str>) -> Result<QName> {
    let text = text(args, 0);
    let name = expand(&text, code, &|prefix| match prefix {
        "xml" => Some(namespaces::XML.to_owned()),
        _ => ctx.resolve_prefix(prefix).map(str::to_owned),
    })?;
    if name.namespace().is_none() && !text.trim_matches(is_xml_whitespace).starts_with("Q{") {
        return Ok(QName::new(default, name.local_name()));
    }
    Ok(name)
}

/// The system properties in the XSLT namespace (§20.4.4).
const PROPERTIES: [(&str, &str); 14] = [
    ("version", "3.0"),
    ("vendor", "Nimloth"),
    ("vendor-url", "https://github.com/BasementPilot/nimloth"),
    ("product-name", "Nimloth"),
    ("product-version", env!("CARGO_PKG_VERSION")),
    ("is-schema-aware", "yes"),
    ("supports-serialization", "yes"),
    ("supports-backwards-compatibility", "yes"),
    ("supports-namespace-axis", "yes"),
    // With the option for it, see `StylesheetBuilder::claim_streaming`.
    ("supports-streaming", "no"),
    ("supports-dynamic-evaluation", "yes"),
    ("supports-higher-order-functions", "yes"),
    ("xpath-version", "3.1"),
    ("xsd-version", "1.1"),
];

/// The value of a property in the namespace of XSLT.
pub(crate) fn property(name: &str) -> Option<&'static str> {
    PROPERTIES.iter().find(|(local, _)| *local == name).map(|(_, value)| *value)
}

fn system_property(ctx: Context<'_>, args: &[Sequence], streaming: bool) -> Result<Sequence> {
    let name = name(ctx, args, "XTDE1390", None)?;
    let found = PROPERTIES.iter().find(|(local, _)| name.is(Some(XSL), local)).map(|(_, value)| *value);
    let mut value = found.unwrap_or_default();
    if name.is(Some(XSL), "supports-dynamic-evaluation") && runtime(ctx).is_ok_and(|r| !r.evaluate_enabled) {
        value = "no";
    }
    if name.is(Some(XSL), "supports-streaming") && streaming {
        value = "yes";
    }
    Ok(atom(AtomicValue::string(value)))
}

fn element_available(ctx: Context<'_>, args: &[Sequence]) -> Result<Sequence> {
    let name = name(ctx, args, "XTDE1440", ctx.resolve_prefix(""))?;
    let found = name.namespace() == Some(XSL) && crate::syntax::find(name.local_name()).is_some();
    Ok(atom(AtomicValue::Boolean(found)))
}

fn function_available(ctx: Context<'_>, args: &[Sequence]) -> Result<Sequence> {
    let name = name(ctx, args, "XTDE1400", Some(namespaces::FN))?;
    let found = match number(args, 1) {
        Some(arity) => arity >= 0.0 && ctx.lookup_function(&name, arity as usize)?.is_some(),
        None => {
            // No function of the library needs more arguments than these, but others can.
            let most = runtime(ctx).map_or(0, |rt| {
                let own = rt.program.functions.iter().map(|f| f.params.len());
                own.chain(rt.program.extensions.iter().map(|f| f.signature().params.len())).max().unwrap_or(0)
            });
            let mut found = false;
            for arity in 0..=most.max(20) {
                found = found || ctx.lookup_function(&name, arity)?.is_some();
            }
            found
        }
    };
    Ok(atom(AtomicValue::Boolean(found)))
}

fn type_available(ctx: Context<'_>, args: &[Sequence]) -> Result<Sequence> {
    let name = name(ctx, args, "XTDE1428", ctx.resolve_prefix(""))?;
    let declared = ctx.schema().is_some_and(|s| s.type_definition(&name).is_some());
    let builtin = name.namespace() == Some(namespaces::XS) && SchemaType::builtin(name.local_name()).is_some();
    Ok(atom(AtomicValue::Boolean(declared || builtin)))
}

/// Reads a document as `fn:doc` does, so that both give the same node.
fn read(ctx: Context<'_>, href: &str, base: Option<&str>) -> Result<Option<Node>> {
    // Spaces are accepted as if they were escaped.
    let href = &*trim_xml_whitespace(href).replace(' ', "%20");
    let invalid = || Error::new("FODC0005", format!("'{href}' is not a URI reference"));
    if !uri::is_valid_reference(href) {
        return Err(invalid());
    }
    let (document, fragment) = match href.split_once('#') {
        Some((document, fragment)) => (document, Some(fragment)),
        None => (href, None),
    };
    let absolute = match base {
        _ if uri::is_absolute(document) => document.to_owned(),
        Some(base) if document.is_empty() => base.split('#').next().unwrap_or(base).to_owned(),
        Some(base) => uri::resolve(base, document).ok_or_else(invalid)?,
        None => return Err(Error::new("XTDE1162", format!("there is no base URI for '{href}'"))),
    };
    let node = match ctx.cached_document(&absolute) {
        Some(node) => node,
        None => {
            ctx.reads_text(&absolute, false)?;
            let resources = ctx.resources().cloned().unwrap_or_default();
            let node = crate::loader::doc(&resources, &absolute, ctx.budget())?;
            ctx.cache_document(&absolute, node.clone());
            // Where evaluations share documents, another one can have been faster.
            ctx.cached_document(&absolute).unwrap_or(node)
        }
    };
    let node = ctx.prepare_document(node)?;
    Ok(match fragment {
        Some(pointer) if !pointer.is_empty() => crate::loader::fragment(&node, pointer, ctx.budget())?,
        _ => Some(node),
    })
}

/// `fn:document` (§20.1)
fn document(ctx: Context<'_>, args: &[Sequence]) -> Result<Sequence> {
    let base_node = args.get(1).and_then(Sequence::first).and_then(Item::as_node).cloned();
    let limit = ctx.limits().max_sequence_length;
    let mut nodes = Vec::new();
    for item in first(args) {
        let atoms = Sequence::one(item.clone()).atomize_within(ctx.budget(), limit)?;
        let base = match (&base_node, item) {
            (Some(node), _) | (None, Item::Node(node)) => node.base_uri_within(ctx.budget())?,
            _ => ctx.static_base_uri().map(str::to_owned),
        };
        for atom in atoms {
            let Some(href) = atom.plain().as_str() else {
                return Err(Error::new("XPTY0004", format!("'{}' is not a URI", atom.string_value())));
            };
            nodes.extend(read(ctx, href, base.as_deref())?);
        }
    }
    nodes.sort();
    nodes.dedup();
    Ok(nodes.into_iter().map(Item::Node).collect())
}

/// Whether there is a document that is well-formed up to the first tag.
fn starts_well(ctx: Context<'_>, href: &str, base: Option<&str>) -> bool {
    let href = trim_xml_whitespace(href);
    let absolute = match base {
        Some(base) if !uri::is_absolute(href) => uri::resolve(base, href),
        _ => Some(href.to_owned()),
    };
    let resources = ctx.resources().cloned().unwrap_or_default();
    let bytes = absolute.and_then(|uri| resources.bytes(&uri)).and_then(std::result::Result::ok);
    let mut start = FirstTag(false);
    if let Some(bytes) = bytes {
        // Parsing ends with the error of the sink.
        let _ = nimloth_xml::parse_events(&bytes, &resources.parse_options(), &mut start);
    }
    start.0
}

/// Stops the parser at the first tag.
struct FirstTag(bool);

impl nimloth_xml::Sink for FirstTag {
    fn start_element(&mut self, _: QName, _: &[(Option<&str>, &str)], _: Vec<nimloth_xml::Attribute>) -> Result<()> {
        self.0 = true;
        Err(Error::new("FODC0002", "the rest is not read"))
    }
    fn end_element(&mut self) -> Result<()> {
        Ok(())
    }
    fn text(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    fn comment(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    fn processing_instruction(&mut self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
}

/// `fn:key` (§20.2)
fn key(ctx: Context<'_>, args: &[Sequence], package: usize) -> Result<Sequence> {
    let rt = runtime(ctx)?;
    let name = name(ctx, args, "XTDE1260", None)?;
    let key = rt.program.packages.get(package).and_then(|p| p.keys.get(&name).copied());
    let key = key.ok_or_else(|| Error::new("XTDE1260", format!("there is no key '{}'", name.lexical())))?;
    let top = match (args.get(2).and_then(Sequence::first), ctx.context_item()) {
        (Some(Item::Node(node)), _) => node.clone(),
        (_, Some(Item::Node(node))) => node.root(),
        _ => return Err(Error::new("XTDE1270", "fn:key is called without context node")),
    };
    if top.root().kind() != NodeKind::Document {
        return Err(Error::new("XTDE1270", "the root of the tree is not a document node"));
    }
    let found = rt.key(key, args.get(1).unwrap_or(&Sequence::empty()), &top)?;
    ctx.limits().check_sequence_length(found.len())?;
    Ok(found)
}

fn unparsed_entity(ctx: Context<'_>, args: &[Sequence], public: bool, code: &str) -> Result<Sequence> {
    let node = match args.get(1).and_then(Sequence::first).or(ctx.context_item()) {
        Some(Item::Node(node)) => node.root(),
        _ => return Err(Error::new(code, "there is no context node")),
    };
    if node.kind() != NodeKind::Document {
        return Err(Error::new(code, "the root of the tree is not a document node"));
    }
    let entity = node.document().unparsed_entity(&text(args, 0));
    Ok(atom(if public {
        AtomicValue::string(entity.and_then(|e| e.public_id.clone()).unwrap_or_default())
    } else {
        AtomicValue::AnyUri(Arc::from(entity.map(|e| e.system_id.clone()).unwrap_or_default()))
    }))
}

/// `fn:copy-of` (§18.3)
fn copy_of(ctx: Context<'_>, value: &[Item]) -> Result<Sequence> {
    let rt = runtime(ctx)?;
    let copy = |item: &Item| match item {
        Item::Node(node) => {
            check_copy(node, &CopyMode::default(), &XSLT, ctx.budget())?;
            let copy = copy_alone(node, &CopyMode::default(), None, ctx.budget())?;
            rt.keep_accumulators(&[(node.clone(), copy.clone())]);
            Ok(Item::Node(copy))
        }
        other => Ok(other.clone()),
    };
    value.iter().map(copy).collect()
}

/// Replaces the nodes in `value` by snapshots.
pub(crate) fn snapshots(rt: &Rc<Runtime>, value: &[Item], budget: &WorkBudget) -> Result<Sequence> {
    let copy = |item: &Item| match item {
        Item::Node(node) => snapshot(rt, node, budget).map(Item::Node),
        other => Ok(other.clone()),
    };
    value.iter().map(copy).collect()
}

/// `fn:snapshot` (§18.4): a copy of a node with its ancestors and their
/// attributes.
fn snapshot(rt: &Rc<Runtime>, node: &Node, budget: &WorkBudget) -> Result<Node> {
    let mut ancestors = Vec::new();
    let mut place = node.parent();
    while let Some(parent) = place {
        place = parent.parent();
        ancestors.push(parent);
    }
    ancestors.reverse();
    let Some(root) = ancestors.first().cloned() else {
        let copy = copy_alone(node, &CopyMode::default(), None, budget)?;
        rt.keep_accumulators(&[(node.clone(), copy.clone())]);
        return Ok(copy);
    };
    let base = root.outer_base_uri_within(budget)?;
    let mut tree = Tree::new(base.as_deref(), root.kind() == NodeKind::Document, &XSLT);
    if root.kind() == NodeKind::Document {
        tree.copy_entities(&root);
    }
    let elements: Vec<&Node> = ancestors.iter().filter(|a| a.kind() == NodeKind::Element).collect();
    for element in &elements {
        tree.copy_shell(element, budget)?;
    }
    let is_part = matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace);
    if !is_part {
        tree.copy(node, &CopyMode::default(), budget)?;
    }
    for _ in &elements {
        tree.end()?;
    }
    let mut copy = tree.finish()?;
    let mut pairs = vec![(root, copy.clone())];
    for ancestor in ancestors.iter().skip(1) {
        let Some(child) = copy.children().next() else { break };
        copy = child;
        pairs.push((ancestor.clone(), copy.clone()));
    }
    let found = match (node.kind(), node.name()) {
        (NodeKind::Attribute, Some(name)) => copy.attribute(name.namespace(), name.local_name()),
        (NodeKind::Namespace, name) => copy.axis(Axis::Namespace).find(|n| n.name() == name),
        _ => copy.children().next(),
    };
    let found = found.ok_or_else(|| Error::new("XTTE3360", "the snapshot of the node is incomplete"))?;
    if !is_part {
        pairs.push((node.clone(), found.clone()));
    }
    rt.keep_accumulators(&pairs);
    Ok(found)
}

/// `fn:accumulator-before` and `fn:accumulator-after` (§18.2.6, §18.2.7)
fn accumulator(ctx: Context<'_>, args: &[Sequence], package: usize, after: bool) -> Result<Sequence> {
    let rt = runtime(ctx)?;
    let name = name(ctx, args, "XTDE3340", None)?;
    let index = rt.program.packages.get(package).and_then(|p| p.accumulators.get(&name).copied());
    let index = index.ok_or_else(|| Error::new("XTDE3340", format!("there is no accumulator '{}'", name.lexical())))?;
    match ctx.context_item() {
        None => Err(Error::new("XTDE3350", "there is no context item")),
        Some(Item::Node(node)) => rt.accumulated(index, node, after).map_err(|e| match e.message() {
            // Which one it is, unless the error is that of another one in its rules.
            message if e.is("XTDE3362") && message.starts_with("the accumulator does") => {
                let named = message.replacen("the accumulator", &format!("the accumulator '{}'", name.lexical()), 1);
                Error::new("XTDE3362", named)
            }
            _ => e,
        }),
        Some(_) => Err(Error::new("XTTE3360", "the context item is not a node")),
    }
}
