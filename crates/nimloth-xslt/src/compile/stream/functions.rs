//! Classifying calls of functions (§19.8.5, §19.8.9).

use nimloth_xdm::node::Axis;
use nimloth_xdm::types::{FunctionTest, ItemType, KindTest, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, QName, Result, namespaces};
use nimloth_xpath::ast::{Expr, ExprKind, NodeTest};

use super::super::packages;
use super::types::{Kinds, Type, Usage};
use super::{Analysis, Env, General, Posture, Props, Sweep};
use crate::ir::{Function, Streamability};
use crate::tree::XSL;

/// The usage of the arguments of a built-in function where it is not the one
/// that the types of its parameters determine, with a letter for each
/// argument: absorption, inspection, transmission.
fn usages(namespace: &str, name: &str, arity: usize) -> Option<&'static str> {
    Some(match (namespace, name, arity) {
        (namespaces::ARRAY, "flatten", _) => "A",
        (namespaces::ARRAY, "put", _) => "IIN",
        (namespaces::MAP, "find", _) => "IA",
        (namespaces::FN, name, _) => match name {
            "apply" | "document" | "lang" | "namespace-uri-for-prefix" | "resolve-QName" => "AI",
            "unparsed-entity-public-id" | "unparsed-entity-uri" => "AI",
            "base-uri" | "boolean" | "count" | "document-uri" | "empty" | "exists" | "generate-id" | "has-children"
            | "in-scope-prefixes" | "local-name" | "name" | "namespace-uri" | "nilled" | "node-name" | "not" => "I",
            "copy-of" | "data" | "function-arity" | "function-name" | "snapshot" | "string" => "A",
            "serialize" => "AA",
            "xml-to-json" => "AI",
            "deep-equal" => "AAA",
            "exactly-one" | "head" | "one-or-more" | "outermost" | "tail" | "unordered" | "zero-or-one" => "T",
            "insert-before" => "TAT",
            "remove" => "TA",
            "subsequence" => "TAA",
            "trace" if arity == 1 => "A",
            "trace" => "TA",
            _ => return None,
        },
        _ => return None,
    })
}

/// The usage of an argument of a built-in function (§19.8.9).
fn usage(namespace: &str, name: &str, arity: usize, index: usize, param: Option<&SequenceType>) -> Usage {
    match usages(namespace, name, arity).and_then(|all| all.as_bytes().get(index)) {
        Some(b'A') => Usage::Absorption,
        Some(b'I') => Usage::Inspection,
        Some(b'T') => Usage::Transmission,
        _ => Usage::of_type(param),
    }
}

/// What functions take from the focus if there is an argument less: its
/// usage, and whether it is the root instead of the context item.
fn implicit(name: &str, arity: usize) -> Option<(Usage, bool)> {
    Some(match (name, arity) {
        (
            "base-uri" | "document-uri" | "generate-id" | "has-children" | "local-name" | "name" | "namespace-uri"
            | "nilled" | "node-name",
            0,
        )
        | ("lang", 1) => (Usage::Inspection, false),
        ("copy-of" | "data" | "normalize-space" | "number" | "snapshot" | "string" | "string-length", 0) => {
            (Usage::Absorption, false)
        }
        ("path", 0) | ("element-with-id" | "id" | "idref", 1) | ("error", 0..=2) => (Usage::Navigation, false),
        ("key", 2) => (Usage::Navigation, true),
        ("unparsed-entity-public-id" | "unparsed-entity-uri", 1) => (Usage::Inspection, true),
        _ => return None,
    })
}

/// Built-in functions with at most one node as the result.
const SINGLE: [&str; 4] = ["exactly-one", "head", "outermost", "zero-or-one"];

impl Analysis<'_, '_, '_> {
    /// The declared function that a name stands for.
    fn declared_function(&self, name: &QName, arity: usize) -> Option<&Function> {
        let compiler = &self.compiler;
        let symbol = if name.is(Some(XSL), "original") {
            compiler.original.as_ref().filter(|o| o.kind == packages::FUNCTION).map(|o| o.symbol)
        } else {
            compiler.package.functions.get(&(name.clone(), arity)).map(|(symbol, _)| *symbol)
        };
        let program = &compiler.shared.program;
        program.functions.get(*program.function_symbols.get(symbol?)?)
    }

    /// The type that a constructor function yields (F&O §18).
    fn constructor_type(&self, name: &QName) -> Option<ItemType> {
        if name.namespace() == Some(namespaces::XS) {
            return Some(match name.local_name() {
                "numeric" => ItemType::Numeric,
                _ => ItemType::Atomic(AtomicType::from_qname(name).unwrap_or(AtomicType::AnyAtomic)),
            });
        }
        let ty = self.compiler.schema.as_ref()?.type_definition(name).filter(|t| t.is_simple())?;
        (!self.compiler.package.library.contains_name(name)).then_some(ItemType::Schema(ty))
    }

    /// The type of a function as an item.
    pub(super) fn signature_of(&self, name: &QName, arity: usize) -> Option<ItemType> {
        if let Some(item) = self.constructor_type(name) {
            let of = |item| SequenceType { item: Some(item), occurrence: Occurrence::Optional };
            let params = vec![of(ItemType::Atomic(AtomicType::AnyAtomic))];
            return Some(ItemType::TypedFunction(Box::new(FunctionTest { params, result: of(item) })));
        }
        let definition = self.compiler.package.library.lookup(name, arity)?;
        let signature = definition.signature();
        let params = (0..arity).filter_map(|i| signature.param_type(i).cloned()).collect();
        Some(ItemType::TypedFunction(Box::new(FunctionTest { params, result: signature.return_type.clone() })))
    }

    /// Whether a function depends on the focus of its call.
    pub(super) fn reads_focus(&self, name: &QName, arity: usize) -> bool {
        if name.namespace() != Some(namespaces::FN) {
            return false;
        }
        let local = name.local_name();
        let special = ["accumulator-after", "accumulator-before", "current", "function-lookup", "last", "position"];
        special.contains(&local) || implicit(local, arity).is_some() || local == "root" && arity == 0
    }

    /// The types of the parameters of a function and that of its result.
    fn types_of(&self, name: &QName, arity: usize) -> (Vec<Option<SequenceType>>, Type) {
        if let (Some(_), Some(ItemType::TypedFunction(test))) =
            (self.constructor_type(name), self.signature_of(name, arity))
        {
            let result = Type::declared(Some(&test.result));
            return (test.params.into_iter().map(Some).collect(), result);
        }
        let definition = self.compiler.package.library.lookup(name, arity);
        match definition {
            Some(definition) => {
                let signature = definition.signature();
                let params = (0..arity).map(|i| signature.param_type(i).cloned()).collect();
                (params, Type::declared(Some(&signature.return_type)))
            }
            None => (vec![None; arity], Kinds::ANY.into()),
        }
    }

    /// Static function calls (§19.8.8.14).
    pub(super) fn function_call(&mut self, expr: &Expr, name: &QName, args: &[Expr], env: &Env) -> Result<Props> {
        match name.namespace() {
            Some(namespaces::FN) => {
                if let Some(result) = self.special_call(expr, name, args, env)? {
                    return Ok(result);
                }
                self.built_in_call(expr, name, args, env)
            }
            Some(namespaces::ARRAY | namespaces::MAP | namespaces::MATH) => self.built_in_call(expr, name, args, env),
            _ => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.expr(arg, env)?);
                }
                let category = self.declared_function(name, args.len()).map(|f| f.streamability);
                let (types, result) = self.types_of(name, args.len());
                Ok(self.declared_call(expr, category.unwrap_or_default(), &values, &types, result))
            }
        }
    }

    /// Calls of functions without rules of their own (§19.8.9).
    fn built_in_call(&mut self, expr: &Expr, name: &QName, args: &[Expr], env: &Env) -> Result<Props> {
        let namespace = name.namespace().unwrap_or_default();
        let local = name.local_name();
        let (types, mut ty) = self.types_of(name, args.len());
        let mut general = General::default();
        let mut transmitted = None;
        for (i, (arg, param)) in args.iter().zip(&types).enumerate() {
            let usage = usage(namespace, local, args.len(), i, param.as_ref());
            let arg = self.expr(arg, env)?;
            if usage == Usage::Transmission {
                transmitted = Some(transmitted.unwrap_or(Kinds::NONE) | arg.ty.kinds);
            }
            general.push(&arg, usage);
        }
        if namespace == namespaces::FN {
            if let Some((usage, root)) = implicit(local, args.len()) {
                let item = if root { Self::root(env) } else { Self::context_item(env) };
                general.push(&item, usage);
            }
        }
        if let Some(kinds) = transmitted {
            ty.kinds = ty.kinds & kinds;
        }
        let mut result = self.general(expr, &general, ty);
        if result.posture == Posture::Crawling && SINGLE.contains(&local) {
            result.posture = Posture::Striding;
        }
        Ok(result)
    }

    pub(super) fn context_item(env: &Env) -> Props {
        Props::new(env.posture, Sweep::Motionless, env.ty.clone())
    }

    /// Calls of functions with rules of their own.
    fn special_call(&mut self, expr: &Expr, name: &QName, args: &[Expr], env: &Env) -> Result<Option<Props>> {
        let result = match (name.local_name(), args) {
            ("accumulator-before", [arg]) => {
                let arg = self.expr(arg, env)?;
                if arg.is_still() {
                    Props::grounded(Kinds::ANY)
                } else {
                    self.unstreamable(expr, Kinds::ANY, "gets the name of the accumulator from the document")
                }
            }
            ("accumulator-after", [arg]) => {
                let arg = self.expr(arg, env)?;
                self.accumulator_after(expr, &arg, env)
            }
            ("current", []) => Self::current(env),
            ("current-group", []) => self.current_group(expr, env),
            ("current-merge-group", _) => {
                self.escaped |= env.merge == Some(true);
                for arg in args {
                    self.expr(arg, env)?;
                }
                Props::grounded(Kinds::ANY)
            }
            ("current-grouping-key" | "current-merge-key", []) => Props::grounded(Kinds::ATOMIC),
            ("position", []) => Props::grounded(Kinds::DECIMAL),
            ("last", []) => match env.posture {
                Posture::Grounded | Posture::Climbing => Props::grounded(Kinds::DECIMAL),
                _ => self.unstreamable(expr, Kinds::DECIMAL, "needs the number of streamed items"),
            },
            ("root", []) => self.root_of(expr, Self::context_item(env)),
            ("root", [arg]) => {
                let arg = self.expr(arg, env)?;
                self.root_of(expr, arg)
            }
            ("fold-left", [seq, zero, function]) => {
                self.with_function(expr, function, &[(seq, Some(1)), (zero, None)], env)?
            }
            ("for-each", [seq, function]) => self.with_function(expr, function, &[(seq, Some(0))], env)?,
            ("for-each-pair", [first, second, function]) => {
                self.with_function(expr, function, &[(first, Some(0)), (second, Some(1))], env)?
            }
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    /// `fn:root` (§19.8.9.18): a document is its own root. Else it is
    /// `head((X)/ancestor-or-self::node())`.
    fn root_of(&mut self, expr: &Expr, arg: Props) -> Props {
        if arg.ty.kinds == Kinds::DOCUMENT && arg.posture == Posture::Striding {
            return arg;
        }
        let kinds = arg.ty.kinds.step(Axis::AncestorOrSelf, &NodeTest::Kind(KindTest::AnyNode));
        match arg.posture {
            Posture::Roaming => self.unstreamable(expr, kinds, "needs a context item that can be streamed"),
            Posture::Grounded => Props::new(Posture::Grounded, arg.sweep, kinds),
            _ => Props::new(Posture::Climbing, arg.sweep, kinds),
        }
    }

    /// `fn:accumulator-after` (§19.8.9.1).
    fn accumulator_after(&mut self, expr: &Expr, arg: &Props, env: &Env) -> Props {
        if !arg.is_still() {
            return self.unstreamable(expr, Kinds::ANY, "gets the name of the accumulator from the document");
        }
        if env.posture == Posture::Grounded || !env.ty.kinds.meets(Kinds::PARENTS) {
            return Props::grounded(Kinds::ANY);
        }
        match env.rule {
            Some(true) => return Props::grounded(Kinds::ANY),
            Some(false) => {
                return self.unstreamable(expr, Kinds::ANY, "is called in a rule for the start of nodes");
            }
            None => {}
        }
        if !env.constructor || !env.own_focus {
            let reason = "is called where it is not known whether the node was read";
            return self.unstreamable(expr, Kinds::ANY, reason);
        }
        let sweep = if env.read { Sweep::Motionless } else { Sweep::Consuming };
        Props::new(Posture::Grounded, sweep, Kinds::ANY)
    }

    /// `fn:current` (§19.8.9.3).
    fn current(env: &Env) -> Props {
        let Some(current) = &env.current else { return Props::roaming(Kinds::ANY) };
        let posture = match current.posture {
            _ if current.pattern => Posture::Climbing,
            Posture::Grounded => Posture::Grounded,
            _ if current.repeated => Posture::Climbing,
            other => other,
        };
        Props::new(posture, Sweep::Motionless, current.ty.clone())
    }

    /// `fn:current-group` (§19.8.9.4).
    fn current_group(&mut self, expr: &Expr, env: &Env) -> Props {
        match &env.group {
            Some(group) => {
                if group.posture == Posture::Grounded {
                    // The group is in memory, also for what the
                    // specification forbids: `xsl:source-document` and
                    // repeated evaluation.
                    return Props::grounded(Kinds::ANY);
                }
                self.escaped |= group.beyond;
                if group.direct {
                    return Props::new(group.posture, group.sweep, Kinds::ANY);
                }
                self.unstreamable(expr, Kinds::ANY, "is evaluated repeatedly")
            }
            None => self.unstreamable(expr, Kinds::ANY, "is not in an xsl:for-each-group"),
        }
    }

    /// Calls where the parameters of a function determine how arguments are
    /// used (§19.8.9.8 to §19.8.9.11).
    fn with_function(
        &mut self,
        expr: &Expr,
        function: &Expr,
        args: &[(&Expr, Option<usize>)],
        env: &Env,
    ) -> Result<Props> {
        let function = self.expr(function, env)?;
        let mut general = General::default();
        general.push(&function, Usage::Inspection);
        for (arg, param) in args {
            let usage = match param {
                Some(i) => parameter_usage(function.ty.item.as_deref(), *i),
                None => Usage::Absorption,
            };
            let arg = self.expr(arg, env)?;
            general.push(&arg, usage);
        }
        Ok(self.general(expr, &general, Kinds::ANY))
    }

    /// Calls of functions of the stylesheet (§19.8.5), and of others, which
    /// are like those that are not classified.
    fn declared_call(
        &mut self,
        expr: &Expr,
        category: Streamability,
        args: &[Props],
        types: &[Option<SequenceType>],
        result: Type,
    ) -> Props {
        let by_type = |i: usize| Usage::of_type(types.get(i).and_then(Option::as_ref));
        let first = match category {
            Streamability::Unclassified => by_type(0),
            Streamability::Absorbing => {
                if args.first().is_some_and(|a| a.posture == Posture::Crawling) {
                    return self.unstreamable(expr, result, "gets nodes that can be in each other");
                }
                Usage::Absorption
            }
            Streamability::Inspection | Streamability::Ascent => Usage::Inspection,
            Streamability::Filter => Usage::Transmission,
            Streamability::ShallowDescent | Streamability::DeepDescent => {
                return self.descending_call(expr, category, args, types, result);
            }
        };
        let mut general = General::default();
        for (i, arg) in args.iter().enumerate() {
            general.push(arg, if i == 0 { first } else { by_type(i) });
        }
        let called = self.general(expr, &general, result);
        if category != Streamability::Ascent || called.is_roaming() {
            return called;
        }
        // §19.8.5.7: the ancestors of nodes that are reached by reading are
        // not returned.
        if !called.is_still() {
            return self.unstreamable(expr, called.ty, "gets nodes that are read before");
        }
        let streamed = args.first().is_some_and(|a| a.posture != Posture::Grounded);
        let posture = if streamed { Posture::Climbing } else { Posture::Grounded };
        Props::new(posture, Sweep::Motionless, called.ty)
    }

    /// §19.8.5.5 and §19.8.5.6
    fn descending_call(
        &mut self,
        expr: &Expr,
        category: Streamability,
        args: &[Props],
        types: &[Option<SequenceType>],
        result: Type,
    ) -> Props {
        let Some((first, others)) = args.split_first() else { return Props::grounded(result) };
        let declared = types.first().and_then(Option::as_ref);
        let given = first.adjusted(Usage::of_type(declared));
        if !matches!(given.posture, Posture::Striding | Posture::Grounded) {
            return self.unstreamable(expr, result, "gets nodes that can be in each other");
        }
        let mut general = General::default();
        for (arg, ty) in others.iter().zip(types.get(1..).unwrap_or_default()) {
            general.push(arg, Usage::of_type(ty.as_ref()));
        }
        let rest = self.general(expr, &general, Kinds::ANY);
        if rest.posture != Posture::Grounded
            || given.sweep == Sweep::FreeRanging
            || given.sweep == Sweep::Consuming && !rest.is_still()
        {
            return self.unstreamable(expr, result, "has an argument that cannot be streamed as well");
        }
        if given.posture == Posture::Grounded {
            return Props::new(Posture::Grounded, given.sweep.max(rest.sweep), result);
        }
        let posture = if category == Streamability::DeepDescent { Posture::Crawling } else { Posture::Striding };
        let childless = !Type::declared(declared).kinds.meets(Kinds::PARENTS) || !first.ty.kinds.meets(Kinds::PARENTS);
        Props::new(posture, if childless { given.sweep } else { Sweep::Consuming }, result)
    }

    /// Dynamic function calls (§19.8.8.11).
    pub(super) fn dynamic_call(
        &mut self,
        expr: &Expr,
        function: &Expr,
        args: &[Option<Expr>],
        env: &Env,
    ) -> Result<Props> {
        let function = self.expr(function, env)?;
        let mut general = General::default();
        general.push(&function, Usage::Inspection);
        for (i, arg) in args.iter().enumerate() {
            let Some(arg) = arg else { continue };
            let arg = self.expr(arg, env)?;
            general.push(&arg, parameter_usage(function.ty.item.as_deref(), i));
        }
        let ty = if args.iter().any(Option::is_none) {
            Kinds::FUNCTION.into()
        } else {
            match function.ty.item.as_deref() {
                Some(ItemType::TypedFunction(signature)) => Type::declared(Some(&signature.result)),
                _ => function.ty.value(),
            }
        };
        Ok(self.general(expr, &general, ty))
    }

    /// Partial applications (§19.8.8.14).
    pub(super) fn partial_call(
        &mut self,
        expr: &Expr,
        name: &QName,
        args: &[Option<Expr>],
        env: &Env,
    ) -> Result<Props> {
        let ty = self.signature_of(name, args.len()).map(|signature| match signature {
            ItemType::TypedFunction(test) => {
                let params = test.params.iter().zip(args).filter(|(_, a)| a.is_none()).map(|(p, _)| p.clone());
                let test = FunctionTest { params: params.collect(), result: test.result };
                Type::of_item(&ItemType::TypedFunction(Box::new(test)))
            }
            other => Type::of_item(&other),
        });
        let ty = ty.unwrap_or_else(|| Kinds::FUNCTION.into());
        if self.reads_focus(name, args.len()) && env.posture != Posture::Grounded {
            return Ok(self.unstreamable(expr, ty, "keeps the context item"));
        }
        let category = self.declared_function(name, args.len()).map(|f| f.streamability).unwrap_or_default();
        let (types, _) = self.types_of(name, args.len());
        let mut general = General::default();
        for (i, (arg, param)) in args.iter().zip(&types).enumerate() {
            let Some(arg) = arg else { continue };
            let arg = self.expr(arg, env)?;
            if i == 0 && category != Streamability::Unclassified && arg.posture != Posture::Grounded {
                return Ok(self.unstreamable(expr, ty, "keeps streamed nodes"));
            }
            general.push(&arg, Usage::of_type(param.as_ref()));
        }
        Ok(self.general(expr, &general, ty))
    }

    /// Named function references (§19.8.8.15).
    pub(super) fn function_reference(&mut self, expr: &Expr, name: &QName, arity: usize, env: &Env) -> Props {
        let ty = self.signature_of(name, arity).map_or_else(|| Kinds::FUNCTION.into(), |item| Type::of_item(&item));
        if self.reads_focus(name, arity) && env.posture != Posture::Grounded {
            return self.unstreamable(expr, ty, "keeps the context item");
        }
        Props::grounded(ty)
    }

    /// Whether an expression calls or refers to a function that depends on
    /// the position, except in predicates in it (§19.8.10).
    pub(super) fn is_positional(&mut self, expr: &Expr) -> Result<bool> {
        self.enter()?;
        if let ExprKind::FunctionCall { name, .. }
        | ExprKind::NamedFunctionRef { name, .. }
        | ExprKind::PartialCall { name, .. } = &expr.kind
        {
            if name.namespace() == Some(namespaces::FN)
                && matches!(name.local_name(), "position" | "last" | "function-lookup")
            {
                return Ok(true);
            }
        }
        for (operand, part) in super::expression::operands(expr) {
            if part != super::expression::Part::Predicate && self.is_positional(operand)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// How an argument of a function is used of which the type is known.
fn parameter_usage(function: Option<&ItemType>, index: usize) -> Usage {
    match function {
        Some(ItemType::TypedFunction(signature)) => Usage::of_type(signature.params.get(index)),
        // Keys and positions are atomic values.
        Some(ItemType::AnyMap | ItemType::TypedMap(_) | ItemType::AnyArray | ItemType::TypedArray(_)) => {
            Usage::Absorption
        }
        _ => Usage::Navigation,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// The functions without rules of their own in §19.8.9, by their prefixes
    /// and the usages of their arguments.
    const FUNCTIONS: &[(&str, &str, &str)] = &[
        ("array", "A", "flatten"),
        ("array", "I", "head join reverse size sort tail"),
        ("array", "IA", "get remove sort subarray"),
        ("array", "IAA", "subarray"),
        ("array", "IAI", "sort"),
        ("array", "IAN", "insert-before"),
        ("array", "II", "filter for-each"),
        ("array", "III", "for-each-pair"),
        ("array", "IIN", "put"),
        ("array", "IN", "append"),
        ("array", "INI", "fold-left fold-right"),
        (
            "fn",
            "A",
            "abs adjust-date-to-timezone adjust-dateTime-to-timezone adjust-time-to-timezone avg ceiling codepoints-to-string collation-key collection copy-of data day-from-date day-from-dateTime days-from-duration distinct-values doc doc-available document element-available encode-for-uri environment-variable escape-html-uri floor function-arity function-available function-name hours-from-dateTime hours-from-duration hours-from-time iri-to-uri json-doc json-to-xml load-xquery-module local-name-from-QName lower-case max min minutes-from-dateTime minutes-from-duration minutes-from-time month-from-date month-from-dateTime months-from-duration namespace-uri-from-QName normalize-space normalize-unicode number parse-ietf-date parse-json parse-xml parse-xml-fragment prefix-from-QName random-number-generator regex-group resolve-uri round round-half-to-even seconds-from-dateTime seconds-from-duration seconds-from-time serialize snapshot stream-available string string-join string-length string-to-codepoints sum system-property timezone-from-date timezone-from-dateTime timezone-from-time tokenize trace type-available unparsed-text unparsed-text-available unparsed-text-lines upper-case uri-collection xml-to-json year-from-date year-from-dateTime years-from-duration",
        ),
        (
            "fn",
            "AA",
            "QName adjust-date-to-timezone adjust-dateTime-to-timezone adjust-time-to-timezone analyze-string codepoint-equal collation-key compare contains contains-token dateTime deep-equal distinct-values ends-with format-date format-dateTime format-integer format-number format-time function-available index-of matches max min normalize-unicode resolve-uri round round-half-to-even serialize starts-with string-join substring substring-after substring-before sum tokenize unparsed-text unparsed-text-available unparsed-text-lines",
        ),
        (
            "fn",
            "AAA",
            "analyze-string compare concat contains contains-token deep-equal ends-with format-integer format-number index-of matches replace starts-with substring substring-after substring-before tokenize translate",
        ),
        ("fn", "AAAA", "replace"),
        ("fn", "AAAAA", "format-date format-dateTime format-time"),
        ("fn", "AAN", "error key"),
        (
            "fn",
            "AI",
            "apply document json-doc json-to-xml lang load-xquery-module namespace-uri-for-prefix parse-json resolve-QName unparsed-entity-public-id unparsed-entity-uri xml-to-json",
        ),
        ("fn", "AN", "element-with-id id idref"),
        (
            "fn",
            "I",
            "base-uri boolean count document-uri empty exists generate-id has-children in-scope-prefixes local-name name namespace-uri nilled node-name not transform",
        ),
        ("fn", "N", "path sort"),
        ("fn", "NA", "sort"),
        ("fn", "NAI", "sort"),
        ("fn", "NI", "filter"),
        ("fn", "T", "exactly-one head one-or-more tail unordered zero-or-one"),
        ("fn", "TA", "remove subsequence trace"),
        ("fn", "TAA", "subsequence"),
        ("fn", "TAT", "insert-before"),
        ("map", "AN", "entry"),
        ("map", "I", "keys merge size"),
        ("map", "IA", "contains find get remove"),
        ("map", "IAN", "put"),
        ("map", "II", "for-each merge"),
        ("math", "A", "acos asin atan cos exp exp10 log log10 sin sqrt tan"),
        ("math", "AA", "atan2 pow"),
    ];

    #[test]
    fn usages_of_arguments() {
        let library = crate::functions::library(0, true).unwrap();
        for (prefix, usages, names) in FUNCTIONS {
            let namespace = match *prefix {
                "fn" => namespaces::FN,
                "map" => namespaces::MAP,
                "array" => namespaces::ARRAY,
                _ => namespaces::MATH,
            };
            for name in names.split(' ') {
                let arity = usages.len();
                let definition = library
                    .lookup(&QName::new(Some(namespace), name), arity)
                    .unwrap_or_else(|| panic!("{prefix}:{name}#{arity} is missing"));
                for (i, expected) in usages.chars().enumerate() {
                    let found = match usage(namespace, name, arity, i, definition.signature().param_type(i)) {
                        Usage::Absorption => 'A',
                        Usage::Inspection => 'I',
                        Usage::Transmission => 'T',
                        Usage::Navigation => 'N',
                    };
                    assert_eq!(found, expected, "{prefix}:{name}#{arity}, argument {}", i + 1);
                }
            }
        }
    }
}
