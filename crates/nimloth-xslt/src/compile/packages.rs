//! Packages: `xsl:use-package`, `xsl:expose`, `xsl:accept` and
//! `xsl:override` (§3.5).

use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::types::{SequenceType, is_subtype};
use nimloth_xdm::{Error, QName, Result};

use super::check::check;
use super::declarations::{name_test, sort_rules, visibility};
use super::{Compiler, Original, compile};
use crate::ir::*;
use crate::loader::{MAX_REPEATED, Module, NODES_PER_MODULE, Top};
use crate::tree::{Elem, error};

/// Kinds of components.
pub(super) const TEMPLATE: u8 = 0;
pub(super) const VARIABLE: u8 = 1;
pub(super) const FUNCTION: u8 = 2;
pub(super) const ATTRIBUTE_SET: u8 = 3;
pub(super) const MODE: u8 = 4;

fn kind_of(name: &str) -> Option<u8> {
    Some(match name {
        "template" => TEMPLATE,
        "variable" | "param" => VARIABLE,
        "function" => FUNCTION,
        "attribute-set" => ATTRIBUTE_SET,
        "mode" => MODE,
        _ => return None,
    })
}

/// A package that another one uses.
pub(super) struct Used {
    elem: Rc<Elem>,
    package: usize,
}

/// A component of `xsl:override`.
pub(super) struct Override {
    pub elem: Rc<Elem>,
    /// The kind of component; `MODE` for template rules.
    pub kind: u8,
    /// The symbol of the component, and that of what it was before.
    symbol: usize,
    original: usize,
    is_abstract: bool,
    /// The modes of a template rule.
    pub modes: Vec<usize>,
}

impl Override {
    /// What `xsl:original` stands for in it.
    pub fn original(&self) -> Original {
        Original { kind: self.kind, symbol: self.original, is_abstract: self.is_abstract }
    }
}

/// A component of a package, as `xsl:expose` and `xsl:accept` see it.
#[derive(Clone, Debug)]
struct Component {
    kind: u8,
    name: QName,
    arity: usize,
    symbol: usize,
    visibility: Visibility,
}

/// A token of the attribute `names`.
enum Token {
    Test(NameTest),
    Function(QName, usize),
}

impl Token {
    fn matches(&self, component: &Component) -> bool {
        match self {
            // A function has its arity with it.
            Token::Test(NameTest::Name(_)) if component.kind == FUNCTION => false,
            Token::Test(test) => test.matches(&component.name),
            Token::Function(name, arity) => {
                component.kind == FUNCTION && component.name == *name && component.arity == *arity
            }
        }
    }

    /// 3 for names, 2 for `p:*` and `*:n`, 1 for `*`.
    fn rank(&self) -> u8 {
        match self {
            Token::Function(..) => 3,
            Token::Test(test) => test.priority() + 1,
        }
    }
}

/// `xsl:expose` or `xsl:accept`.
struct Selector {
    elem: Rc<Elem>,
    kind: Option<u8>,
    tokens: Vec<(String, Token)>,
    visibility: Visibility,
}

impl Selector {
    fn matches(&self, component: &Component) -> Option<u8> {
        if self.kind.is_some_and(|k| k != component.kind) {
            return None;
        }
        self.tokens.iter().filter(|(_, t)| t.matches(component)).map(|(_, t)| t.rank()).max()
    }
}

impl Compiler<'_, '_> {
    /// Compiles the packages that this one uses.
    pub(super) fn use_packages(&mut self, module: &Module) -> Result<Vec<Used>> {
        let mut elems = Vec::new();
        collect(module, true, &mut elems)?;
        let mut out = Vec::new();
        for elem in elems {
            check(&elem)?;
            let name = elem.required("name")?.trim_matches(is_xml_whitespace).to_owned();
            let wanted = elem.attr("package-version").unwrap_or("*").trim_matches(is_xml_whitespace);
            let found = find_package(self.shared.available, &name, wanted, self.shared.lowest_packages);
            let found = found.map_err(|m| elem.error("XTSE0020", m))?;
            let Some(element) = found else {
                return Err(elem.error("XTSE3000", format!("there is no package '{name}' of version {wanted}")));
            };
            if self.shared.open.contains(&name) {
                return Err(elem.error("XTSE3005", format!("the package '{name}' depends on itself")));
            }
            // It is compiled for each use, and so are those that it uses.
            const COMPILATION: usize = 1_000;
            let size = element.document().node_count();
            self.shared.budget.spend_items(size.saturating_mul(16).saturating_add(COMPILATION))?;
            if !self.shared.compiled.insert(element.clone()) {
                self.shared.repeated = self.shared.repeated.saturating_add(size).saturating_add(NODES_PER_MODULE);
                if self.shared.repeated > MAX_REPEATED {
                    return Err(Error::limit("packages are used too often by others that are used several times"));
                }
            }
            self.shared.open.push(name);
            let package = compile(self.shared, &element);
            self.shared.open.pop();
            out.push(Used { elem, package: package? });
        }
        Ok(out)
    }

    pub(super) fn new_symbol(&mut self, kind: u8) -> usize {
        let symbols = self.symbols(kind);
        symbols.push(usize::MAX);
        symbols.len() - 1
    }

    fn symbols(&mut self, kind: u8) -> &mut Vec<usize> {
        let program = &mut self.shared.program;
        match kind {
            TEMPLATE => &mut program.template_symbols,
            VARIABLE => &mut program.global_symbols,
            FUNCTION => &mut program.function_symbols,
            _ => &mut program.set_symbols,
        }
    }

    /// Binds a symbol to an implementation.
    pub(super) fn bind(&mut self, kind: u8, symbol: usize, index: usize) {
        if let Some(place) = self.symbols(kind).get_mut(symbol) {
            *place = index;
        }
    }

    fn lookup(&self, kind: u8, name: &QName, arity: usize) -> Option<(usize, Visibility)> {
        match kind {
            TEMPLATE => self.package.templates.get(name).copied(),
            VARIABLE => self.package.variables.get(name).copied(),
            FUNCTION => self.package.functions.get(&(name.clone(), arity)).copied(),
            ATTRIBUTE_SET => self.package.sets.get(name).copied(),
            _ => {
                let mode = self.package.modes.get(&Some(name.clone()))?;
                Some((*mode, self.shared.program.modes.get(*mode)?.visibility))
            }
        }
    }

    fn insert(&mut self, component: &Component) {
        let Component { kind, name, arity, symbol, visibility } = component.clone();
        match kind {
            TEMPLATE => _ = self.package.templates.insert(name, (symbol, visibility)),
            VARIABLE => _ = self.package.variables.insert(name, (symbol, visibility)),
            FUNCTION => _ = self.package.functions.insert((name, arity), (symbol, visibility)),
            ATTRIBUTE_SET => _ = self.package.sets.insert(name, (symbol, visibility)),
            _ => {
                self.package.modes.insert(Some(name), symbol);
                if let Some(mode) = self.shared.program.modes.get_mut(symbol) {
                    mode.visibility = visibility;
                    mode.declared = true;
                }
            }
        }
    }

    /// Adds a component that the package declares itself.
    pub(super) fn add_name(
        &mut self,
        elem: &Elem,
        kind: u8,
        name: &QName,
        arity: usize,
        symbol: usize,
        visibility: Option<Visibility>,
    ) -> Result<()> {
        if let Some((symbol, _)) = self.lookup(kind, name, arity) {
            if self.overridden.contains(&(kind, symbol)) {
                // Functions break XTSE0770 as well, which the suite expects.
                let code = if kind == FUNCTION { "XTSE0770" } else { "XTSE3055" };
                return Err(elem.error(code, format!("'{}' is also overridden", name.lexical())));
            }
            let message = format!("'{}' is also the name of a component of a used package", name.lexical());
            return Err(elem.error("XTSE3050", message));
        }
        let default = if kind == TEMPLATE && !self.package.explicit { Visibility::Public } else { Visibility::Private };
        if let Some(v) = visibility {
            self.declared.insert((kind, name.clone(), arity), v);
        }
        let visibility = visibility.unwrap_or(default);
        self.own.insert((kind, symbol));
        self.insert(&Component { kind, name: name.clone(), arity, symbol, visibility });
        Ok(())
    }

    /// The components of a package that have a name.
    fn components(&self, package: &Package) -> Vec<Component> {
        let mut out = Vec::new();
        let mut add = |kind, name: &QName, arity, (symbol, visibility)| {
            out.push(Component { kind, name: name.clone(), arity, symbol, visibility });
        };
        package.templates.iter().for_each(|(n, c)| add(TEMPLATE, n, 0, *c));
        package.variables.iter().for_each(|(n, c)| add(VARIABLE, n, 0, *c));
        package.functions.iter().for_each(|((n, arity), c)| add(FUNCTION, n, *arity, *c));
        package.sets.iter().for_each(|(n, c)| add(ATTRIBUTE_SET, n, 0, *c));
        for (name, mode) in &package.modes {
            if let (Some(name), Some(m)) = (name, self.shared.program.modes.get(*mode)) {
                add(MODE, name, 0, (*mode, m.visibility));
            }
        }
        out.sort_by_cached_key(|c| (c.kind, c.name.eqname(), c.arity));
        out
    }

    fn selector(&self, elem: &Rc<Elem>) -> Result<Selector> {
        let kind = elem.required("component")?.trim_matches(is_xml_whitespace);
        let mut tokens = Vec::new();
        for token in elem.required("names")?.split_ascii_whitespace() {
            // A URI can have the sign as well.
            let parsed = match token.rsplit_once('#').filter(|(_, arity)| !arity.contains('}')) {
                Some((name, arity)) if kind == "function" => {
                    let arity = arity.parse().map_err(|_| elem.error("XTSE0020", format!("'{token}' is no name")))?;
                    Token::Function(elem.qname(name)?, arity)
                }
                _ if token.starts_with('#') => {
                    return Err(elem.error("XTSE0020", format!("'{token}' is not a name")));
                }
                _ if token.contains('#') && !token.starts_with("Q{") => {
                    let code = if elem.is("expose") { "XTSE3020" } else { "XTSE3030" };
                    return Err(elem.error(code, format!("'{token}' matches no component")));
                }
                _ => {
                    let undeclared =
                        |e: nimloth_xdm::Error| if e.is("XTSE0280") { elem.error("XTSE0020", e.message()) } else { e };
                    Token::Test(name_test(elem, token, None).map_err(undeclared)?)
                }
            };
            if kind == "*" && parsed.rank() > 2 {
                let code = if elem.is("expose") { "XTSE3022" } else { "XTSE3032" };
                return Err(elem.error(code, format!("'{token}' must be a wildcard for components of every kind")));
            }
            tokens.push((token.to_owned(), parsed));
        }
        let visibility = elem.required("visibility")?;
        let visibility = Visibility::parse(visibility)
            .ok_or_else(|| elem.error("XTSE0020", format!("'{visibility}' is not a visibility")))?;
        Ok(Selector { elem: Rc::clone(elem), kind: kind_of(kind), tokens, visibility })
    }

    /// `xsl:expose` (§3.5.3.1)
    pub(super) fn expose(&mut self, elems: &[Rc<Elem>]) -> Result<()> {
        if elems.is_empty() {
            return Ok(());
        }
        let selectors: Vec<Selector> = elems.iter().map(|e| self.selector(e)).collect::<Result<_>>()?;
        // Components of used packages have the visibility of `xsl:accept` or `xsl:override`, but are there.
        let all = self.components(&self.package);
        let own: Vec<Component> = all
            .iter()
            .filter(|c| match c.kind {
                MODE => self.shared.program.modes.get(c.symbol).is_some_and(|m| m.package == self.index),
                // `xsl:param` is always public.
                VARIABLE if self.params.contains(&c.symbol) => false,
                _ => self.own.contains(&(c.kind, c.symbol)),
            })
            .cloned()
            .collect();
        let mut missing = None;
        for selector in &selectors {
            for (text, token) in selector.tokens.iter().filter(|(_, t)| t.rank() > 2) {
                let found = all.iter().any(|c| selector.kind.is_none_or(|k| k == c.kind) && token.matches(c));
                if !found {
                    let is_function = |c: &Component| {
                        c.kind == FUNCTION && matches!(token, Token::Test(test) if test.matches(&c.name))
                    };
                    let message = match all.iter().find(|c| is_function(c)) {
                        Some(function) if selector.kind.is_none_or(|k| k == FUNCTION) => {
                            format!("'{text}' is a function, and needs its arity: '{text}#{}'", function.arity)
                        }
                        _ => format!("there is no component '{text}'"),
                    };
                    missing.get_or_insert_with(|| selector.elem.error("XTSE3020", message));
                }
            }
        }
        for component in own {
            let key = (component.kind, component.name.clone(), component.arity);
            let declared = match component.kind {
                MODE => self.mode_visibility.get(&component.name).copied(),
                _ => self.declared.get(&key).copied(),
            };
            let mut best: Option<(u8, &Selector)> = None;
            for selector in &selectors {
                if let Some(rank) = selector.matches(&component) {
                    if best.is_none_or(|(r, _)| rank >= r) {
                        best = Some((rank, selector));
                    }
                }
            }
            let Some((rank, selector)) = best else { continue };
            let wanted = selector.visibility;
            let name = component.name.lexical();
            if rank > 2 {
                if let Some(declared) = declared {
                    let allowed = match declared {
                        Visibility::Public => wanted != Visibility::Abstract,
                        Visibility::Final => matches!(wanted, Visibility::Private | Visibility::Final),
                        other => wanted == other,
                    };
                    if !allowed {
                        let message = format!("the visibility of '{name}' cannot be changed in this way");
                        return Err(selector.elem.error("XTSE3010", message));
                    }
                }
            } else if declared.is_some() {
                continue;
            }
            if wanted == Visibility::Abstract && declared != Some(Visibility::Abstract) {
                return Err(selector.elem.error("XTSE3025", format!("'{name}' is not abstract")));
            }
            self.insert(&Component { visibility: wanted, ..component });
        }
        missing.map_or(Ok(()), Err)
    }

    /// `xsl:accept`, and the names of the components in `xsl:override`
    /// (§3.5.3.2).
    pub(super) fn accept(&mut self, used: &[Used]) -> Result<Vec<Override>> {
        let mut overrides = Vec::new();
        for Used { elem, package } in used {
            let Some(package) = self.shared.program.packages.get(*package).cloned() else { continue };
            let components = self.components(&package);
            let mut selectors = Vec::new();
            for child in elem.elements() {
                check(child)?;
                if child.is("accept") {
                    selectors.push(self.selector(child)?);
                    continue;
                }
                for declaration in child.elements() {
                    check(declaration)?;
                    self.overriding(declaration, &package, &components, &mut overrides)?;
                }
            }
            for selector in &selectors {
                for (text, token) in selector.tokens.iter().filter(|(_, t)| t.rank() > 2) {
                    let matching = |c: &&Component| {
                        selector.kind.is_none_or(|k| k == c.kind)
                            && token.matches(c)
                            && c.visibility != Visibility::Hidden
                            // §3.5.3.2: no element matches a parameter.
                            && !self.is_component_param(c)
                    };
                    let Some(component) = components.iter().find(matching) else {
                        let mut message = format!("the used package has no component '{text}'");
                        let is_function = |c: &&Component| {
                            c.kind == FUNCTION && matches!(token, Token::Test(test) if test.matches(&c.name))
                        };
                        if let Some(function) = components.iter().find(is_function) {
                            message = format!("{message}; the function is '{text}#{}'", function.arity);
                        }
                        return Err(selector.elem.error("XTSE3030", message));
                    };
                    let replaced = |o: &Override| o.kind == component.kind && o.symbol == component.symbol;
                    if component.kind != MODE && overrides.iter().any(replaced) {
                        return Err(selector.elem.error("XTSE3051", format!("'{text}' is overridden")));
                    }
                    if component.visibility == Visibility::Private {
                        return Err(selector.elem.error("XTSE3040", format!("'{text}' is private")));
                    }
                }
            }
            for component in components {
                let replaced = |o: &Override| o.kind == component.kind && o.symbol == component.symbol;
                if component.kind != MODE && overrides.iter().any(replaced) {
                    continue;
                }
                let visibility = self.accepted(&component, &selectors)?;
                if visibility == Visibility::Hidden {
                    continue;
                }
                if self.lookup(component.kind, &component.name, component.arity).is_some() {
                    let message = format!("there are two used components '{}'", component.name.lexical());
                    return Err(elem.error("XTSE3050", message));
                }
                if self.is_component_param(&component) {
                    self.params.insert(component.symbol);
                }
                self.insert(&Component { visibility, ..component });
            }
        }
        Ok(overrides)
    }

    fn is_component_param(&self, component: &Component) -> bool {
        component.kind == VARIABLE && self.is_param(component.symbol)
    }

    fn is_param(&self, symbol: usize) -> bool {
        let program = &self.shared.program;
        program.global_symbols.get(symbol).and_then(|i| program.globals.get(*i)).is_some_and(|g| g.is_param)
    }

    /// The visibility of a component of a used package.
    fn accepted(&self, component: &Component, selectors: &[Selector]) -> Result<Visibility> {
        use Visibility as V;
        let used = component.visibility;
        if matches!(used, V::Private | V::Hidden) {
            return Ok(V::Hidden);
        }
        if self.is_component_param(component) {
            return Ok(V::Public);
        }
        let mut best: Option<(u8, V)> = None;
        for selector in selectors {
            let Some(rank) = selector.matches(component) else { continue };
            let wanted = selector.visibility;
            let allowed = match used {
                V::Public => wanted != V::Abstract,
                V::Final => !matches!(wanted, V::Abstract | V::Public),
                _ => matches!(wanted, V::Abstract | V::Hidden),
            };
            if !allowed {
                if rank > 2 {
                    let message =
                        format!("the visibility of '{}' cannot be changed in this way", component.name.lexical());
                    return Err(selector.elem.error("XTSE3040", message));
                }
                continue;
            }
            if best.is_none_or(|(r, _)| rank >= r) {
                best = Some((rank, wanted));
            }
        }
        Ok(match best {
            Some((_, visibility)) => visibility,
            None if used == V::Abstract => V::Hidden,
            None => V::Private,
        })
    }

    /// Looks for the component that a child of `xsl:override` replaces.
    fn overriding(
        &mut self,
        elem: &Rc<Elem>,
        used: &Package,
        components: &[Component],
        out: &mut Vec<Override>,
    ) -> Result<()> {
        let kind = elem.xsl().and_then(kind_of).unwrap_or(MODE);
        if kind == TEMPLATE {
            self.template_syntax(elem)?;
            if elem.attr("match").is_some() {
                let modes = self.override_modes(elem, used)?;
                out.push(Override {
                    elem: Rc::clone(elem),
                    kind: MODE,
                    symbol: 0,
                    original: 0,
                    is_abstract: false,
                    modes,
                });
            }
            if elem.attr("name").is_none() {
                return Ok(());
            }
        }
        let name = if kind == FUNCTION {
            self.function_name(elem)?
        } else {
            self.declared_name(elem, elem.required("name")?)?
        };
        let arity = if kind == FUNCTION { elem.elements().take_while(|c| c.is("param")).count() } else { 0 };
        let component = components
            .iter()
            .find(|c| c.kind == kind && c.name == name && c.arity == arity && c.visibility != Visibility::Hidden);
        let Some(component) = component else {
            let message = format!("the used package has no component '{}'", name.lexical());
            return Err(elem.error("XTSE3058", message));
        };
        if !matches!(component.visibility, Visibility::Public | Visibility::Abstract) {
            return Err(elem.error("XTSE3060", format!("'{}' cannot be overridden", name.lexical())));
        }
        let twice = out.iter().any(|o| o.kind == kind && o.symbol == component.symbol);
        if twice && kind == FUNCTION {
            return Err(elem.error("XTSE0770", format!("'{}' is overridden twice", name.lexical())));
        }
        if twice || self.lookup(kind, &name, arity).is_some() {
            return Err(elem.error("XTSE3055", format!("'{}' is declared twice", name.lexical())));
        }
        let before = self.symbols(kind).get(component.symbol).copied().unwrap_or(usize::MAX);
        let original = self.new_symbol(kind);
        self.bind(kind, original, before);
        let own = visibility(elem)?.unwrap_or(if elem.is("param") { Visibility::Public } else { Visibility::Private });
        self.insert(&Component { visibility: own, ..component.clone() });
        self.overridden.insert((kind, component.symbol));
        let is_abstract = component.visibility == Visibility::Abstract;
        out.push(Override {
            elem: Rc::clone(elem),
            kind,
            symbol: component.symbol,
            original,
            is_abstract,
            modes: Vec::new(),
        });
        Ok(())
    }

    /// The modes of a template rule in `xsl:override` (§3.5.4).
    fn override_modes(&self, elem: &Elem, used: &Package) -> Result<Vec<usize>> {
        let wrong = || elem.error("XTSE3440", "the modes of the rule must be named");
        let default = || elem.scope.default_mode.clone().ok_or_else(wrong);
        let mut names = Vec::new();
        match elem.attr("mode") {
            None => names.push(default()?),
            Some(value) => {
                for token in value.split_ascii_whitespace() {
                    let name = match token {
                        "#default" => default()?,
                        "#all" | "#unnamed" => return Err(wrong()),
                        _ => elem.mode_name(token, "XTSE0550")?,
                    };
                    if names.contains(&name) {
                        return Err(elem.error("XTSE0550", "a mode is named twice"));
                    }
                    names.push(name);
                }
                if names.is_empty() {
                    return Err(elem.error("XTSE0550", format!("'{value}' is not a list of modes")));
                }
            }
        }
        names
            .into_iter()
            .map(|name| {
                let mode = used.modes.get(&Some(name.clone())).copied();
                let visibility = mode.and_then(|m| self.shared.program.modes.get(m)).map(|m| m.visibility);
                match (mode, visibility) {
                    (Some(mode), Some(Visibility::Public)) => Ok(mode),
                    (Some(_), Some(Visibility::Final | Visibility::Private)) => {
                        Err(elem.error("XTSE3060", format!("the mode '{}' is not public", name.lexical())))
                    }
                    _ => {
                        let message = format!("the used package has no mode '{}'", name.lexical());
                        Err(elem.error("XTSE3058", message))
                    }
                }
            })
            .collect()
    }

    /// Functions must have their signatures before any expression is
    /// compiled.
    pub(super) fn declare_overrides(&mut self, overrides: &[Override]) -> Result<()> {
        for o in overrides.iter().filter(|o| o.kind == FUNCTION) {
            self.declare_function(&o.elem, o.symbol)?;
        }
        Ok(())
    }

    /// Compiles the components in `xsl:override` (§3.5.3.3).
    pub(super) fn compile_overrides(&mut self, overrides: &[Override]) -> Result<()> {
        // The library is complete, but for the original function.
        let complete = Arc::clone(&self.package.library);
        for o in overrides {
            let elem = &o.elem;
            if o.kind != MODE {
                self.original = Some(o.original());
            }
            if o.kind == FUNCTION && !o.is_abstract {
                let name = self.function_name(elem)?;
                self.with_original(&complete, o.original, name)?;
            }
            self.in_override = true;
            let compiled = self.override_body(o);
            self.in_override = false;
            self.original = None;
            self.package.library = Arc::clone(&complete);
            compiled?;
            if o.kind != MODE {
                self.compatible(o).map_err(|message| elem.error("XTSE3070", message))?;
            }
        }
        Ok(())
    }

    fn override_body(&mut self, o: &Override) -> Result<()> {
        let elem = &o.elem;
        match o.kind {
            MODE => {
                let template = self.template(elem)?;
                let order = self.shared.order;
                self.shared.order += 1;
                let precedence = self.shared.precedence;
                self.rules(elem, template, (precedence, precedence, order), Some(&o.modes))?;
                for mode in &o.modes {
                    if let Some(mode) = self.shared.program.modes.get_mut(*mode) {
                        sort_rules(mode);
                    }
                }
            }
            TEMPLATE => {
                let index = self.template(elem)?;
                self.bind(TEMPLATE, o.symbol, index);
            }
            VARIABLE => {
                if elem.flag("static") == Some(true) {
                    return Err(elem.error("XTSE0010", "a static variable cannot override another one"));
                }
                let index = self.global(elem)?;
                self.bind(VARIABLE, o.symbol, index);
            }
            FUNCTION => self.function_body(elem, o.symbol)?,
            _ => {
                let index = self.attribute_set(std::slice::from_ref(elem))?;
                self.bind(ATTRIBUTE_SET, o.symbol, index);
            }
        }
        Ok(())
    }

    /// Whether a component can replace the original one; the reason if not.
    fn compatible(&self, o: &Override) -> std::result::Result<(), String> {
        let program = &self.shared.program;
        let same = |a: &Option<SequenceType>, b: &Option<SequenceType>| {
            let any = SequenceType::any();
            let (a, b) = (a.as_ref().unwrap_or(&any), b.as_ref().unwrap_or(&any));
            is_subtype(a, b) && is_subtype(b, a)
        };
        fn pair<'a, T>(symbols: &[usize], all: &'a [T], o: &Override) -> Option<(&'a T, &'a T)> {
            Some((all.get(*symbols.get(o.symbol)?)?, all.get(*symbols.get(o.original)?)?))
        }
        match o.kind {
            VARIABLE => {
                let Some((new, old)) = pair(&program.global_symbols, &program.globals, o) else { return Ok(()) };
                if !same(&new.value.ty, &old.value.ty) {
                    return Err("the type differs from that of the original variable".to_owned());
                }
            }
            FUNCTION => {
                let Some((new, old)) = pair(&program.function_symbols, &program.functions, o) else { return Ok(()) };
                let params = new.params.iter().zip(&old.params);
                if new.new_each_time != old.new_each_time {
                    return Err("'new-each-time' differs".to_owned());
                }
                if new.streamability != old.streamability {
                    return Err("'streamability' differs".to_owned());
                }
                if !same(&new.ty, &old.ty) || !params.into_iter().all(|(a, b)| same(&Some(a.clone()), &Some(b.clone())))
                {
                    return Err("the types differ from those of the original function".to_owned());
                }
            }
            TEMPLATE => {
                let Some((new, old)) = pair(&program.template_symbols, &program.templates, o) else { return Ok(()) };
                if !same(&new.ty, &old.ty) {
                    return Err("the type differs from that of the original template".to_owned());
                }
                if !new.context.is_same(&old.context) {
                    return Err("xsl:context-item differs from that of the original template".to_owned());
                }
                for param in old.params.iter().filter(|p| !p.tunnel) {
                    let found = new.params.iter().find(|p| p.name == param.name);
                    let equal = found.is_some_and(|p| {
                        same(&p.ty, &param.ty) && p.tunnel == param.tunnel && p.explicit == param.explicit
                    });
                    if !equal {
                        return Err(format!("the parameter ${} is missing or differs", param.name.lexical()));
                    }
                }
                for param in old.params.iter().filter(|p| p.tunnel) {
                    let Some(found) = new.params.iter().find(|p| p.name == param.name) else { continue };
                    if !found.tunnel {
                        return Err(format!("${} has to stay a tunnel parameter", param.name.lexical()));
                    }
                    if !same(&found.ty, &param.ty) {
                        return Err(format!("the tunnel parameter ${} has another type", param.name.lexical()));
                    }
                }
                for param in new.params.iter().filter(|p| p.explicit) {
                    if !old.params.iter().any(|p| p.name == param.name) {
                        return Err(format!("the new parameter ${} is required", param.name.lexical()));
                    }
                }
            }
            ATTRIBUTE_SET => {
                let Some((new, old)) = pair(&program.set_symbols, &program.sets, o) else { return Ok(()) };
                if old.streamable && !new.streamable {
                    return Err("the original attribute set is declared to be streamable".to_owned());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The `xsl:use-package` elements, which can only be in the principal
/// module and those it includes.
fn collect(module: &Module, principal: bool, out: &mut Vec<Rc<Elem>>) -> Result<()> {
    for top in &module.top {
        match top {
            Top::Elem(elem) if elem.is("use-package") => {
                if !principal {
                    return Err(elem.error("XTSE3008", "is not permitted in an imported module"));
                }
                out.push(Rc::clone(elem));
            }
            Top::Elem(_) => {}
            Top::Include(module) => collect(module, principal, out)?,
            Top::Import(module) => collect(module, false, out)?,
        }
    }
    Ok(())
}

/// Whether a stylesheet can be executed (§3.5.3.5).
pub(crate) fn check_executable(package: &Package) -> Result<()> {
    let functions = package.functions.iter().map(|((n, _), c)| (n, c));
    let all = package.templates.iter().chain(&package.variables).chain(&package.sets).chain(functions);
    for (name, (_, visibility)) in all {
        if *visibility == Visibility::Abstract {
            return Err(error("XTSE3080", format!("the component '{}' is abstract", name.lexical())));
        }
    }
    Ok(())
}

/// A version of a package (§3.5.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Version {
    numbers: Vec<Number>,
    name: Option<String>,
}

/// An integer of any size: how many digits it has, and the digits. This is also the order.
type Number = (usize, String);

fn number(text: &str) -> Option<Number> {
    let digits = text.trim_start_matches('0');
    let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| (digits.len(), digits.to_owned()))
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let (numbers, name) = match text.trim_matches(is_xml_whitespace).split_once('-') {
            Some((numbers, name)) if nimloth_xdm::chars::is_ncname(name) => (numbers, Some(name.to_owned())),
            Some(_) => return None,
            None => (text.trim_matches(is_xml_whitespace), None),
        };
        let mut numbers: Vec<Number> = numbers.split('.').map(number).collect::<Option<_>>()?;
        while numbers.len() > 1 && numbers.last().is_some_and(|(digits, _)| *digits == 0) {
            numbers.pop();
        }
        Some(Self { numbers, name })
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.numbers.cmp(&other.numbers).then_with(|| match (&self.name, &other.name) {
            // A version with a name comes before the one without.
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (a, b) => a.cmp(b),
        })
    }
}

/// The package with the highest version in `wanted`, or the `lowest`. The error
/// is a message.
pub(crate) fn find_package(
    available: &[super::Available],
    name: &str,
    wanted: &str,
    lowest: bool,
) -> std::result::Result<Option<nimloth_xdm::Node>, String> {
    let ranges = VersionRange::parse_all(wanted).ok_or_else(|| format!("'{wanted}' is not a version range"))?;
    let mut found: Option<(Version, &super::Available)> = None;
    let better = if lowest { Ordering::Less } else { Ordering::Greater };
    for candidate in available.iter().filter(|a| a.name == name) {
        let version =
            Version::parse(&candidate.version).ok_or_else(|| format!("'{}' is not a version", candidate.version))?;
        if ranges.iter().any(|r| r.contains(&version))
            && found.as_ref().is_none_or(|(best, _)| version.compare(best) == better)
        {
            found = Some((version, candidate));
        }
    }
    Ok(found.map(|(_, a)| a.element.clone()))
}

/// A range of versions.
#[derive(Debug)]
enum VersionRange {
    Any,
    Exactly(Version),
    Prefix(Version),
    /// The end is a version or a prefix.
    Between(Option<Version>, Option<Box<VersionRange>>),
}

impl VersionRange {
    fn parse_all(text: &str) -> Option<Vec<Self>> {
        let parts = text.split(',').map(|r| r.split_ascii_whitespace().collect::<Vec<_>>().join(" "));
        parts.map(|r| Self::parse(&r)).collect()
    }

    fn parse(text: &str) -> Option<Self> {
        if text == "*" {
            return Some(VersionRange::Any);
        }
        if let Some(to) = text.strip_prefix("to ") {
            return Some(VersionRange::Between(None, Some(Box::new(Self::end(to)?))));
        }
        if let Some((from, to)) = text.split_once(" to ") {
            return Some(VersionRange::Between(Some(Version::parse(from)?), Some(Box::new(Self::end(to)?))));
        }
        if let Some(from) = text.strip_suffix('+') {
            return Some(VersionRange::Between(Some(Version::parse(from)?), None));
        }
        Self::end(text)
    }

    /// A version or a prefix, which can also be the end of a range.
    fn end(text: &str) -> Option<Self> {
        if let Some(prefix) = text.strip_suffix(".*") {
            // Nothing can follow a name, so that this is only the version itself (§3.5.2).
            if prefix.contains('-') {
                return Version::parse(prefix).map(VersionRange::Exactly);
            }
            // Zeros at the end count here.
            let numbers = prefix.split('.').map(number).collect::<Option<_>>()?;
            return Some(VersionRange::Prefix(Version { numbers, name: None }));
        }
        Version::parse(text).map(VersionRange::Exactly)
    }

    fn contains(&self, version: &Version) -> bool {
        match self {
            VersionRange::Any => true,
            VersionRange::Exactly(v) => v == version,
            VersionRange::Prefix(prefix) => {
                let mut numbers = version.numbers.clone();
                numbers.resize(numbers.len().max(prefix.numbers.len()), Number::default());
                numbers.starts_with(&prefix.numbers)
            }
            VersionRange::Between(from, to) => {
                let above = from.as_ref().is_none_or(|v| version.compare(v) != Ordering::Less);
                let below = match to.as_deref() {
                    Some(end @ VersionRange::Prefix(prefix)) => {
                        version.compare(prefix) == Ordering::Less || end.contains(version)
                    }
                    Some(VersionRange::Exactly(end)) => version.compare(end) != Ordering::Greater,
                    _ => true,
                };
                above && below
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains(range: &str, version: &str) -> bool {
        let version = Version::parse(version).unwrap();
        VersionRange::parse_all(range).unwrap().iter().any(|r| r.contains(&version))
    }

    #[test]
    fn versions() {
        let v = |s| Version::parse(s).unwrap();
        assert_eq!(v("1.0").compare(&v("1")), Ordering::Equal);
        assert_eq!(v("1.10").compare(&v("1.9")), Ordering::Greater);
        assert_eq!(v("1.0-alpha").compare(&v("1.0")), Ordering::Less);
        assert_eq!(v("1.0-alpha").compare(&v("1.0-beta")), Ordering::Less);
        assert!(Version::parse("1..0").is_none() && Version::parse("a").is_none());
    }

    #[test]
    fn ranges() {
        assert!(contains("*", "7.1") && contains("1.0", "1") && !contains("1.0", "1.1"));
        assert!(contains("1.0.*", "1.0.3") && contains("1.0.*", "1") && !contains("1.0.*", "1.1"));
        assert!(contains("2.0+", "2.1") && !contains("2.0+", "2.0-beta") && !contains("2.0+", "1.9"));
        assert!(contains("to 2.0", "1.0") && contains("1.0 to 2.0", "1.5") && !contains("1.0 to 2.0", "2.1"));
        assert!(contains("1.0, 3.*", "3.5") && !contains("1.0, 3.*", "2"));
        assert!(contains("to 2.*", "2.0.1") && contains("to 2.*", "1.9") && !contains("to 2.*", "3"));
        assert!(contains("1.0  to\n2.*", "2.7") && !contains("1.0 to 2.*", "0.9"));
        assert!(contains("3.3-beta.*", "3.3-beta") && !contains("3.3-beta.*", "3.3-beta12"));
        assert!(!contains("3.3-beta.*", "3.3-beta.5") && contains("2.0-beta.*, 2.0.1", "2.0.1"));
        assert!(contains("20261222123456789012345+", "20261222123456789012346"));
        assert!(!contains("20261222123456789012345+", "3") && contains("007", "7"));
        assert!(VersionRange::parse_all("+1").is_none() && VersionRange::parse_all("to *").is_none());
    }
}
