//! Schema types as the data model sees them (XDM 3.1 §3.3.1, §5.10).
//!
//! The data model only needs the name of a type, what it is derived from
//! and how text of that type becomes typed values. How a schema is read and
//! how content is validated lives in `nimloth-xsd`, which supplies
//! [`SimpleType`] implementations; `nimloth-xpath` looks names up through
//! [`SchemaComponents`] and never sees a schema document.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use crate::atomic::{AtomicType, AtomicValue, cast, cast_from_str, cast_string_to_qname};
use crate::budget::{WorkBudget, text_cast_cost};
use crate::chars::{collapse_whitespace, is_xml_whitespace, replace_whitespace};
use crate::error::{Error, ErrorCategory, Result};
use crate::namespaces;
use crate::node::Document;
use crate::qname::QName;

/// Resolves a namespace prefix (`None`: the default namespace).
pub type Resolver<'a> = dyn Fn(Option<&str>) -> Option<String> + 'a;

/// What converting text to values needs besides the text.
#[derive(Clone, Copy)]
pub struct ValueContext<'a> {
    /// The namespaces for QNames in the text.
    pub resolve: &'a Resolver<'a>,
    /// Bounds the work for patterns and assertions.
    pub budget: &'a WorkBudget,
}

impl std::fmt::Debug for ValueContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValueContext").field("budget", &self.budget).finish_non_exhaustive()
    }
}

impl<'a> ValueContext<'a> {
    /// Combines the two.
    pub fn new(resolve: &'a Resolver<'a>, budget: &'a WorkBudget) -> Self {
        Self { resolve, budget }
    }
}

/// How text becomes values of a user-defined simple type.
pub trait SimpleType: Send + Sync {
    /// Validates `text` against the type `ty` (this implementation's
    /// definition) and returns its typed value. Values that are not valid
    /// raise `FORG0001`.
    fn parse(&self, ty: &Arc<SchemaType>, text: &str, context: &ValueContext<'_>) -> Result<Vec<AtomicValue>>;

    /// The same with what else is known about the value.
    ///
    /// # Errors
    ///
    /// Those of [`SimpleType::parse`].
    fn parse_whole(&self, ty: &Arc<SchemaType>, text: &str, context: &ValueContext<'_>) -> Result<ParsedText> {
        Ok(ParsedText { values: self.parse(ty, text, context)?, text: self.normalize(ty, text), member: None })
    }

    /// The text after the whitespace normalization of the type `ty`.
    fn normalize(&self, ty: &SchemaType, text: &str) -> String;

    /// Whether `value`, an instance of the built-in base type, satisfies
    /// the facets that apply to values (enumeration, bounds). Used for
    /// values without a context-free lexical form, such as QNames. Fails
    /// only if a limit is exceeded.
    fn check_value(&self, value: &AtomicValue, context: &ValueContext<'_>) -> Result<bool>;
}

/// The value of a text for a simple type, and how it was found.
#[derive(Clone, Debug)]
pub struct ParsedText {
    /// The typed value.
    pub values: Vec<AtomicValue>,
    /// The *schema normalized value*: whitespace is preserved, replaced or
    /// collapsed as the type requires, or for a union the member below.
    pub text: String,
    /// For unions, the member that accepts the text. If that is a union as
    /// well, its member, and so on (the *member type definition*).
    pub member: Option<Arc<SchemaType>>,
}

/// What the values of a type look like.
#[derive(Clone, Debug)]
pub enum Variety {
    /// `xs:anyType`, `xs:untyped` and other unconstrained complex types.
    Any,
    /// `xs:anySimpleType`.
    AnySimple,
    /// An atomic type, with the nearest built-in type it derives from.
    Atomic(AtomicType),
    /// A list of an item type.
    List(Arc<SchemaType>),
    /// A union of member types.
    Union(Vec<Arc<SchemaType>>),
    /// A complex type.
    Complex(Content),
}

/// The content of a complex type.
#[derive(Clone, Debug)]
pub enum Content {
    /// No children at all.
    Empty,
    /// Text of a simple type.
    Simple(Arc<SchemaType>),
    /// Child elements only.
    ElementOnly,
    /// Text and child elements.
    Mixed,
}

/// A type definition: built-in or user-defined, named or anonymous.
pub struct SchemaType {
    /// The expanded name; `None` for anonymous types.
    pub name: Option<QName>,
    /// The type this one is derived from; `None` for `xs:anyType`.
    pub base: Option<Arc<SchemaType>>,
    /// The kind of values.
    pub variety: Variety,
    /// Whether a union has facets of its own, so that its values are a
    /// subset of the members' values (then it is not a *pure* union type).
    pub restricted_union: bool,
    /// Validation of user-defined simple types.
    pub simple: Option<Arc<dyn SimpleType>>,
    /// The global declaration that contains an anonymous type.
    pub owner: Option<TypeOwner>,
    /// Whether the definition of a complex type, or of one it is derived
    /// from, has assertions.
    pub asserted: bool,
}

/// The global declaration with an anonymous type, by which it is known as the
/// same type in schemas that were built from the same documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeOwner {
    /// A global element declaration.
    Element(QName),
    /// A global attribute declaration.
    Attribute(QName),
}

impl fmt::Debug for SchemaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.describe())
    }
}

impl SchemaType {
    /// The built-in type `xs:name`, including `anyType`, `untyped`,
    /// `anySimpleType` and the list types.
    pub fn builtin(name: &str) -> Option<Arc<SchemaType>> {
        builtins().get(name).cloned()
    }

    /// `xs:anyType`
    pub fn any_type() -> Arc<SchemaType> {
        static TYPE: OnceLock<Arc<SchemaType>> = OnceLock::new();
        Arc::clone(TYPE.get_or_init(|| SchemaType::plain("anyType", None, Variety::Any)))
    }

    /// The built-in type for an atomic type.
    pub fn of_atomic(t: AtomicType) -> Arc<SchemaType> {
        SchemaType::builtin(t.local_name()).unwrap_or_else(SchemaType::any_type)
    }

    fn plain(name: &str, base: Option<Arc<SchemaType>>, variety: Variety) -> Arc<SchemaType> {
        let name = Some(QName::with_prefix(Some("xs"), Some(namespaces::XS), name));
        Arc::new(SchemaType {
            name,
            base,
            variety,
            restricted_union: false,
            simple: None,
            owner: None,
            asserted: false,
        })
    }

    /// Whether this is a complex type for which text and elements can be mixed, other than `xs:anyType` and
    /// `xs:untyped`.
    pub fn is_mixed(&self) -> bool {
        matches!(self.variety, Variety::Complex(Content::Mixed))
    }

    /// Whether this is a simple type.
    pub fn is_simple(&self) -> bool {
        !matches!(self.variety, Variety::Any | Variety::Complex(_))
    }

    /// Whether the type can be used as an item type (XPath 3.1 §2.5.4):
    /// atomic types and pure union types, whose members are again such
    /// types and not lists.
    pub fn is_generalized_atomic(&self) -> bool {
        match &self.variety {
            Variety::Atomic(_) => true,
            Variety::Union(members) => !self.restricted_union && members.iter().all(|m| m.is_generalized_atomic()),
            _ => false,
        }
    }

    /// The simple type of the text of an element or attribute of this
    /// type: the type itself, or that of simple content.
    pub fn text_type(self: &Arc<Self>) -> Option<Arc<SchemaType>> {
        match &self.variety {
            Variety::Complex(Content::Simple(t)) => Some(Arc::clone(t)),
            _ if self.is_simple() => Some(Arc::clone(self)),
            _ => None,
        }
    }

    /// Whether two definitions are the same type.
    pub fn is_same(&self, other: &SchemaType) -> bool {
        std::ptr::eq(self, other)
            || (self.name.is_some() && self.name == other.name)
            || (self.owner.is_some() && self.owner == other.owner)
    }

    /// `derives-from(self, other)` (XPath 3.1 §2.5.5.2): the same type, one
    /// it is derived from in any number of steps, or a pure union type with
    /// a member this type derives from.
    pub fn derives_from(&self, other: &SchemaType) -> bool {
        let mut current = Some(self);
        while let Some(t) = current {
            if t.is_same(other) {
                return true;
            }
            current = t.base.as_deref();
        }
        match &other.variety {
            Variety::Union(members) if other.is_pure_union() => members.iter().any(|m| self.derives_from(m)),
            _ => false,
        }
    }

    /// Whether this is a pure union type (XDM §2.8.1): without facets and
    /// without list types among its members, however deep.
    pub fn is_pure_union(&self) -> bool {
        let mut open = vec![self];
        while let Some(ty) = open.pop() {
            match &ty.variety {
                Variety::Union(_) if ty.restricted_union => return false,
                Variety::Union(members) => open.extend(members.iter().map(|m| &**m)),
                Variety::List(_) if !std::ptr::eq(ty, self) => return false,
                _ => {}
            }
        }
        matches!(self.variety, Variety::Union(_))
    }

    /// Like [`SchemaType::derives_from`], for a type known by name only.
    pub fn derives_from_name(&self, name: &QName) -> bool {
        if name.namespace() == Some(namespaces::XS) {
            if let Some(t) = SchemaType::builtin(name.local_name()) {
                return self.derives_from(&t);
            }
        }
        let mut current = Some(self);
        while let Some(t) = current {
            if t.name.as_ref() == Some(name) {
                return true;
            }
            current = t.base.as_deref();
        }
        false
    }

    /// The type's name for messages.
    pub fn describe(&self) -> String {
        match &self.name {
            Some(n) => n.readable(),
            None => match &self.base {
                Some(b) => format!("an anonymous type derived from {}", b.describe()),
                None => "an anonymous type".to_owned(),
            },
        }
    }

    /// The *schema normalized value* of `text`: whitespace is preserved,
    /// replaced or collapsed as the type requires. For unions the member
    /// type that accepts the text decides.
    pub fn normalize(&self, text: &str, context: &ValueContext<'_>) -> String {
        if let Variety::Union(members) = &self.variety {
            let accepted = members.iter().find_map(|m| m.parse_whole(text, context).ok());
            return accepted.map_or_else(|| text.to_owned(), |parsed| parsed.text);
        }
        if let Some(simple) = &self.simple {
            return simple.normalize(self, text);
        }
        match &self.variety {
            Variety::Atomic(AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyAtomic)
            | Variety::AnySimple
            | Variety::Any
            | Variety::Complex(_) => text.to_owned(),
            Variety::Atomic(AtomicType::NormalizedString) => replace_whitespace(text),
            _ => collapse_whitespace(text),
        }
    }

    /// The typed value of `text` (`FORG0001` when it is not valid).
    pub fn parse(self: &Arc<Self>, text: &str, context: &ValueContext<'_>) -> Result<Vec<AtomicValue>> {
        context.budget.spend_text(text.len())?;
        if let Some(simple) = &self.simple {
            return simple.parse(self, text, context);
        }
        match &self.variety {
            Variety::Atomic(AtomicType::UntypedAtomic | AtomicType::AnyAtomic) | Variety::AnySimple | Variety::Any => {
                Ok(vec![AtomicValue::untyped(text)])
            }
            Variety::Atomic(AtomicType::QName) => cast_string_to_qname(text, context.resolve).map(|v| vec![v]),
            Variety::Atomic(AtomicType::Notation) => match cast_string_to_qname(text, context.resolve)? {
                AtomicValue::QName(q) => Ok(vec![AtomicValue::Notation(q)]),
                other => Ok(vec![other]),
            },
            Variety::Atomic(t) => {
                context.budget.spend(text_cast_cost(text, *t))?;
                cast_from_str(text, *t).map(|v| vec![v])
            }
            Variety::List(item) => {
                let mut out = Vec::new();
                for token in text.split(is_xml_whitespace).filter(|t| !t.is_empty()) {
                    out.extend(item.parse(token, context)?);
                }
                if out.is_empty() {
                    return Err(Error::new("FORG0001", format!("{} needs at least one item", self.describe())));
                }
                Ok(out)
            }
            Variety::Union(members) => {
                for member in members {
                    match member.parse(text, context) {
                        Err(e) if e.category() != ErrorCategory::Limit => {}
                        decided => return decided,
                    }
                }
                Err(Error::new("FORG0001", format!("'{text}' is not valid for {}", self.describe())))
            }
            Variety::Complex(_) => Err(Error::new("XPTY0004", format!("{} is not a simple type", self.describe()))),
        }
    }

    /// The typed value of `text` with what else is known about it.
    ///
    /// # Errors
    ///
    /// `FORG0001` when it is not valid.
    pub fn parse_whole(self: &Arc<Self>, text: &str, context: &ValueContext<'_>) -> Result<ParsedText> {
        if let Some(simple) = &self.simple {
            context.budget.spend_text(text.len())?;
            return simple.parse_whole(self, text, context);
        }
        if let Variety::Union(members) = &self.variety {
            context.budget.spend_text(text.len())?;
            let invalid = || Error::new("FORG0001", format!("'{text}' is not valid for {}", self.describe()));
            return Self::parse_as_member(members, text, context)?.ok_or_else(invalid);
        }
        Ok(ParsedText { values: self.parse(text, context)?, text: self.normalize(text, context), member: None })
    }

    /// The value for the first member of a union that accepts the text.
    ///
    /// # Errors
    ///
    /// Only if a limit is exceeded.
    pub fn parse_as_member(
        members: &[Arc<SchemaType>],
        text: &str,
        context: &ValueContext<'_>,
    ) -> Result<Option<ParsedText>> {
        for member in members {
            match member.parse_whole(text, context) {
                Ok(parsed) => {
                    let member = parsed.member.unwrap_or_else(|| Arc::clone(member));
                    return Ok(Some(ParsedText { member: Some(member), ..parsed }));
                }
                Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                Err(_) => {}
            }
        }
        Ok(None)
    }

    /// This union, or complex type with such content, for a value of which it
    /// is known what member accepts it: the others do not count. It is the
    /// [same type](SchemaType::is_same) if it has a name.
    ///
    /// A node needs this if another member would accept the normalized text,
    /// which is all that it has.
    #[must_use]
    pub fn for_member(&self, member: &Arc<SchemaType>) -> SchemaType {
        SchemaType {
            name: self.name.clone(),
            base: self.base.clone(),
            variety: match &self.variety {
                Variety::Union(_) => Variety::Union(vec![Arc::clone(member)]),
                Variety::Complex(Content::Simple(ty)) => {
                    Variety::Complex(Content::Simple(Arc::new(ty.for_member(member))))
                }
                other => other.clone(),
            },
            restricted_union: self.restricted_union,
            simple: self.simple.clone(),
            owner: self.owner.clone(),
            asserted: self.asserted,
        }
    }

    /// The type that an attribute or element with the normalized text of `parsed` needs to have the same value: this one,
    /// or that for one member if another one accepts the text. With a member that is a string without white space and
    /// `xs:integer` as the next one, the text ` 1 ` is a number, and `1` a string.
    ///
    /// # Errors
    ///
    /// Only if a limit is exceeded.
    pub fn for_text(
        self: &Arc<Self>,
        text: &str,
        parsed: &ParsedText,
        context: &ValueContext<'_>,
    ) -> Result<Arc<SchemaType>> {
        Ok(match &parsed.member {
            Some(member) if !self.accepts_again(text, parsed, context)? => Arc::new(self.for_member(member)),
            _ => Arc::clone(self),
        })
    }

    /// Whether the normalized text of a value has the same value.
    #[doc(hidden)]
    pub fn accepts_again(
        self: &Arc<Self>,
        text: &str,
        parsed: &ParsedText,
        context: &ValueContext<'_>,
    ) -> Result<bool> {
        let Some(member) = parsed.member.as_ref().filter(|_| parsed.text != text) else { return Ok(true) };
        match self.parse_whole(&parsed.text, context) {
            Ok(again) => Ok(again.member.is_some_and(|m| Arc::ptr_eq(&m, member))),
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// Casts an atomic value to this simple type (F&O 3.1 §19.3).
    pub fn cast(self: &Arc<Self>, value: &AtomicValue, context: &ValueContext<'_>) -> Result<Vec<AtomicValue>> {
        if let AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text) = value.plain() {
            return self.parse(text, context);
        }
        match &self.variety {
            Variety::Atomic(builtin) => {
                if value.schema_type().derives_from(self) {
                    // Already in the value space; relabelled as this type.
                    let plain = value.plain();
                    let plain = if *builtin == AtomicType::Notation { plain.clone() } else { cast(plain, *builtin)? };
                    return Ok(vec![if self.simple.is_some() { plain.annotate(self) } else { plain }]);
                }
                let plain = match (builtin, value.plain()) {
                    (AtomicType::Notation, AtomicValue::Notation(q) | AtomicValue::QName(q)) => {
                        AtomicValue::Notation(q.clone())
                    }
                    (AtomicType::Notation, v) => {
                        return Err(Error::new(
                            "XPTY0004",
                            format!("cannot cast xs:{} to {}", v.atomic_type().local_name(), self.describe()),
                        ));
                    }
                    (t, v) => cast(v, *t)?,
                };
                if matches!(plain, AtomicValue::QName(_) | AtomicValue::Notation(_)) {
                    // QNames have no context-free lexical form to check.
                    return match &self.simple {
                        Some(s) if !s.check_value(&plain, context)? => Err(Error::new(
                            "FORG0001",
                            format!("{} is not valid for {}", plain.string_value(), self.describe()),
                        )),
                        _ => Ok(vec![plain.annotate(self)]),
                    };
                }
                self.parse(&canonical(&plain, *builtin), context)
            }
            Variety::Union(members) => {
                // A value of a member type is already in the value space;
                // otherwise the members are tried in order (§19.3.5).
                if !self.restricted_union && value.schema_type().derives_from(self) {
                    return Ok(vec![value.clone()]);
                }
                let mut last = None;
                for m in members.iter().filter(|m| !matches!(m.variety, Variety::List(_))) {
                    match m.cast(value, context) {
                        Ok(v) => match &self.simple {
                            Some(s) => {
                                let mut holds = true;
                                for v in &v {
                                    holds = holds && s.check_value(v, context)? && self.matches_text(v, context)?;
                                }
                                if holds {
                                    return Ok(v);
                                }
                            }
                            None => return Ok(v),
                        },
                        Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                        Err(e) => last = Some(e),
                    }
                }
                let invalid = || Error::new("FORG0001", format!("{value} is not valid for {}", self.describe()));
                Err(last.filter(|e| members.len() == 1 || e.is("XPTY0004")).unwrap_or_else(invalid))
            }
            Variety::List(_) => Err(Error::new(
                "XPTY0004",
                format!("cannot cast xs:{} to the list type {}", value.atomic_type().local_name(), self.describe()),
            )),
            Variety::AnySimple | Variety::Any | Variety::Complex(_) => {
                Err(Error::new("XPST0080", format!("cannot cast to {}", self.describe())))
            }
        }
    }
}

impl SchemaType {
    /// Whether the canonical form of a value satisfies the facets of this
    /// union type, such as patterns.
    fn matches_text(self: &Arc<Self>, value: &AtomicValue, context: &ValueContext<'_>) -> Result<bool> {
        let plain = value.plain();
        if matches!(plain, AtomicValue::QName(_) | AtomicValue::Notation(_)) {
            return Ok(true);
        }
        match self.parse(&canonical(plain, plain.atomic_type()), context) {
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            parsed => Ok(parsed.is_ok()),
        }
    }
}

/// The canonical form against which patterns are tested when a value of the
/// built-in type `ty` gets a type derived from it (F&O 3.1 §19.3.3; XML Schema
/// Part 2, Second Edition). It differs from that of `fn:string` for numbers.
fn canonical(value: &AtomicValue, ty: AtomicType) -> String {
    let text = value.string_value();
    match ty {
        AtomicType::Decimal if !text.contains('.') => format!("{text}.0"),
        AtomicType::Double | AtomicType::Float => {
            let number = match value.plain() {
                AtomicValue::Double(d) if d.is_finite() => format!("{d:E}"),
                AtomicValue::Float(f) if f.is_finite() => format!("{f:E}"),
                _ => return text,
            };
            match number.split_once('E') {
                Some((digits, exponent)) if !digits.contains('.') => format!("{digits}.0E{exponent}"),
                _ => number,
            }
        }
        _ => text,
    }
}

fn builtins() -> &'static HashMap<&'static str, Arc<SchemaType>> {
    static TYPES: OnceLock<HashMap<&'static str, Arc<SchemaType>>> = OnceLock::new();
    TYPES.get_or_init(|| {
        let mut types: HashMap<&'static str, Arc<SchemaType>> = HashMap::new();
        let any = SchemaType::any_type();
        types.insert("untyped", SchemaType::plain("untyped", Some(any.clone()), Variety::Any));
        let any_simple = SchemaType::plain("anySimpleType", Some(any.clone()), Variety::AnySimple);
        types.insert("anyType", any);
        // Bases come before the types derived from them.
        let mut pending: Vec<AtomicType> = crate::atomic::ALL_TYPES.to_vec();
        pending.push(AtomicType::Notation);
        while !pending.is_empty() {
            pending.retain(|t| {
                let base = match t.parent() {
                    None => Some(any_simple.clone()),
                    Some(p) => types.get(p.local_name()).cloned(),
                };
                match base {
                    Some(b) => {
                        types.insert(t.local_name(), SchemaType::plain(t.local_name(), Some(b), Variety::Atomic(*t)));
                        false
                    }
                    None => true,
                }
            });
        }
        for (name, item) in [("NMTOKENS", "NMTOKEN"), ("IDREFS", "IDREF"), ("ENTITIES", "ENTITY")] {
            if let Some(item) = types.get(item).cloned() {
                types.insert(name, SchemaType::plain(name, Some(any_simple.clone()), Variety::List(item)));
            }
        }
        // xs:numeric is an extension of F&O 3.1 §1.6.3 to the types of XSD.
        let members = ["decimal", "float", "double"].iter().filter_map(|n| types.get(n).cloned()).collect();
        types.insert("numeric", SchemaType::plain("numeric", Some(any_simple.clone()), Variety::Union(members)));
        types.insert("anySimpleType", any_simple);
        types
    })
}

/// A value with a user-defined type annotation.
#[derive(Debug)]
pub struct AnnotatedValue {
    /// The value as an instance of the nearest built-in type.
    pub value: AtomicValue,
    /// The user-defined type.
    pub ty: Arc<SchemaType>,
}

/// A declaration in a substitution group.
#[derive(Debug)]
pub struct ElementMember {
    /// The declared name.
    pub name: QName,
    /// The declared type.
    pub ty: Arc<SchemaType>,
    /// Whether `xsi:nil` is allowed.
    pub nillable: bool,
}

/// A global element declaration as `schema-element()` needs it.
pub struct ElementDeclaration {
    /// The declared name.
    pub name: QName,
    /// The declared type.
    pub ty: Arc<SchemaType>,
    /// Whether `xsi:nil` is allowed.
    pub nillable: bool,
    /// What may stand for the element: the element itself (unless abstract)
    /// and the members of its substitution group.
    pub members: Vec<ElementMember>,
}

impl fmt::Debug for ElementDeclaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "schema-element({})", self.name)
    }
}

/// A global attribute declaration as `schema-attribute()` needs it.
pub struct AttributeDeclaration {
    /// The declared name.
    pub name: QName,
    /// The declared type.
    pub ty: Arc<SchemaType>,
}

impl fmt::Debug for AttributeDeclaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "schema-attribute({})", self.name)
    }
}

/// The in-scope schema definitions of a static context (XPath 3.1 §2.1.1).
pub trait SchemaComponents: Send + Sync {
    /// A user-defined type by name (built-in types are always in scope).
    fn type_definition(&self, name: &QName) -> Option<Arc<SchemaType>>;
    /// A global element declaration.
    fn element_declaration(&self, name: &QName) -> Option<Arc<ElementDeclaration>>;
    /// A global attribute declaration.
    fn attribute_declaration(&self, name: &QName) -> Option<Arc<AttributeDeclaration>>;
    /// Validates a tree that a built-in function such as `fn:json-to-xml`
    /// constructs against the schema for that function (F&O 3.1 appendix
    /// C), and returns the typed copy.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0002` if the implementation has no such schema.
    fn validate_function_result(&self, _result: &Document) -> Result<Document> {
        Err(Error::unsupported("typed results of functions"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_hierarchy() {
        let t = |n: &str| SchemaType::builtin(n).unwrap();
        assert!(t("byte").derives_from(&t("integer")));
        assert!(t("byte").derives_from(&t("anyAtomicType")));
        assert!(t("byte").derives_from(&t("anyType")));
        assert!(!t("integer").derives_from(&t("byte")));
        assert!(t("untyped").derives_from(&t("anyType")));
        assert!(!t("untyped").derives_from(&t("anySimpleType")));
        assert!(t("IDREFS").derives_from(&t("anySimpleType")));
        assert!(!t("IDREFS").derives_from(&t("anyAtomicType")));
        assert!(t("int").derives_from(&t("numeric")) && !t("string").derives_from(&t("numeric")));
        assert!(t("int").is_generalized_atomic() && !t("NMTOKENS").is_generalized_atomic());
    }

    #[test]
    fn builtin_parsing() {
        let budget = WorkBudget::unlimited();
        let none = ValueContext::new(&|_| None, &budget);
        let t = |n: &str| SchemaType::builtin(n).unwrap();
        assert_eq!(t("IDREFS").parse(" a  b ", &none).unwrap().len(), 2);
        assert!(t("IDREFS").parse(" ", &none).unwrap_err().is("FORG0001"));
        assert!(t("int").parse("x", &none).unwrap_err().is("FORG0001"));
        assert!(t("QName").parse("p:a", &none).is_err());
    }
}
