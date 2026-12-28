//! Compiled stylesheets: instructions, patterns and components.
//!
//! Components refer to each other by symbols. What a symbol stands for can
//! change after it was used: a package that overrides a component binds the
//! symbol to another implementation (§3.5.3).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use nimloth_functions::{DecimalFormat, FunctionLibrary};
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::node::Axis;
use nimloth_xdm::node::construct::Offered;
use nimloth_xdm::types::{ItemType, KindTest, SequenceType, is_subtype};
use nimloth_xdm::{Error, Origin, QName, SchemaType, Sequence};
use nimloth_xpath::ast::NodeTest;
use nimloth_xpath::{CompiledExpression, PreparedContext};
use nimloth_xsd::Schema;

use crate::run::candidates::RuleList;

/// Where the value of a variable is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VarRef {
    Local(usize),
    /// A symbol of a global variable.
    Global(usize),
}

/// An expression and where its variables are.
#[derive(Clone, Debug)]
pub(crate) enum Xp {
    /// With its variables and package.
    Expression(Arc<CompiledExpression>, Box<[VarRef]>, usize),
    /// An expression with an error that only counts if it is evaluated.
    Failure(Error),
}

/// An attribute value template.
#[derive(Clone, Debug)]
pub(crate) enum Avt {
    Fixed(Arc<str>),
    Parts(Vec<AvtPart>),
}

#[derive(Clone, Debug)]
pub(crate) enum AvtPart {
    Text(Arc<str>),
    /// An expression; only its first item counts with the rules of XSLT 1.0.
    Expression(Xp, bool),
}

/// A sequence constructor.
pub(crate) type Body = Vec<Instr>;

/// A `select` attribute or a sequence constructor.
#[derive(Clone, Debug)]
pub(crate) enum Content {
    Select(Xp),
    Body(Body),
}

/// The value of a variable or parameter.
#[derive(Clone, Debug)]
pub(crate) struct Value {
    pub content: Content,
    pub ty: Option<SequenceType>,
    /// Whether the content makes up a document node: without `as` and
    /// `select`, if there is content.
    pub tree: bool,
    pub base: Option<Arc<str>>,
    /// The error if the value does not have the type.
    pub code: &'static str,
}

/// How a constructed or copied node is validated (§25.4).
#[derive(Clone, Debug, Default)]
pub(crate) enum Validation {
    #[default]
    Strip,
    Preserve,
    Strict,
    Lax,
    Type(Arc<SchemaType>),
}

/// The validation of an instruction, with the schema.
#[derive(Clone, Debug, Default)]
pub(crate) struct Validate {
    pub how: Validation,
    pub schema: Option<Schema>,
}

/// A parameter of a call.
#[derive(Clone, Debug)]
pub(crate) struct WithParam {
    pub name: QName,
    pub value: Value,
    pub tunnel: bool,
}

/// A declared parameter of a template or of `xsl:iterate`.
#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub name: QName,
    pub slot: usize,
    pub ty: Option<SequenceType>,
    pub required: bool,
    /// Whether the attribute says that it is required, and not only the type.
    pub explicit: bool,
    pub tunnel: bool,
    /// The default value.
    pub value: Value,
    /// Where it is declared, for errors in the default value.
    pub place: Arc<Origin>,
}

/// A sort key.
#[derive(Clone, Debug)]
pub(crate) struct SortKey {
    pub content: Content,
    pub lang: Option<Avt>,
    pub order: Option<Avt>,
    pub collation: Option<Avt>,
    pub case_order: Option<Avt>,
    pub data_type: Option<Avt>,
    pub stable: Option<Avt>,
    /// Whether the rules of XSLT 1.0 apply.
    pub compatible: bool,
    pub default_collation: Option<String>,
    pub base: Option<Arc<str>>,
}

/// The name of an element or attribute to be constructed.
#[derive(Clone, Debug)]
pub(crate) struct ComputedName {
    pub name: Avt,
    pub namespace: Option<Avt>,
    /// The namespaces of the stylesheet element, for prefixes.
    pub namespaces: Arc<HashMap<String, String>>,
}

#[derive(Clone, Debug)]
pub(crate) struct LiteralElement {
    pub name: QName,
    pub namespaces: Arc<[Offered]>,
    pub attributes: Vec<(QName, Avt)>,
    pub sets: Vec<usize>,
    pub body: Body,
    pub inherit: bool,
    pub validate: Validate,
    pub base: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Element {
    pub name: ComputedName,
    pub sets: Vec<usize>,
    pub body: Body,
    pub inherit: bool,
    pub validate: Validate,
    pub base: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Attribute {
    pub name: ComputedName,
    pub content: Content,
    pub separator: Option<Avt>,
    pub validate: Validate,
    pub compatible: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Copy {
    pub select: Option<Xp>,
    pub namespaces: bool,
    pub inherit: bool,
    pub sets: Vec<usize>,
    pub body: Body,
    pub validate: Validate,
    pub base: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) struct CopyOf {
    pub select: Xp,
    pub namespaces: bool,
    pub accumulators: bool,
    pub validate: Validate,
    pub base: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) enum ModeRef {
    Named(usize),
    /// Without a current mode, the unnamed one of this package.
    Current(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct ApplyTemplates {
    pub select: Option<Xp>,
    pub mode: ModeRef,
    pub sort: Vec<SortKey>,
    pub params: Vec<WithParam>,
    pub streamable: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ForEach {
    pub select: Xp,
    pub sort: Vec<SortKey>,
    pub body: Body,
    pub size: SizeUse,
}

/// Who may ask for the size of a focus (`fn:last`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SizeUse {
    /// An expression.
    pub here: bool,
    /// A template that is called with the focus.
    pub in_calls: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum GroupBy {
    Key(Xp),
    Adjacent(Xp),
    StartingWith(Arc<Pattern>),
    EndingWith(Arc<Pattern>),
}

#[derive(Clone, Debug)]
pub(crate) struct ForEachGroup {
    pub select: Xp,
    pub by: GroupBy,
    pub composite: bool,
    pub collation: Option<Avt>,
    pub default_collation: Option<String>,
    pub base: Option<Arc<str>>,
    pub sort: Vec<SortKey>,
    pub body: Body,
    pub size: SizeUse,
}

#[derive(Clone, Debug)]
pub(crate) struct Iterate {
    pub select: Xp,
    pub params: Vec<Param>,
    pub body: Body,
    pub completion: Option<Content>,
    pub size: SizeUse,
}

#[derive(Clone, Debug)]
pub(crate) struct MergeSource {
    pub name: Option<Arc<str>>,
    pub for_each_item: Option<Xp>,
    pub for_each_source: Option<Xp>,
    pub select: Xp,
    /// `streamable="yes"`: the items are snapshots, also without streaming
    /// (§15.4).
    pub snapshots: bool,
    pub sort_before: bool,
    pub validate: Validate,
    pub accumulators: Vec<usize>,
    pub keys: Vec<SortKey>,
    pub base: Option<Arc<str>>,
    pub package: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Merge {
    pub sources: Vec<MergeSource>,
    pub action: Body,
    pub size: SizeUse,
}

#[derive(Clone, Debug)]
pub(crate) struct Catch {
    /// The codes it applies to; empty for all.
    pub errors: Vec<ErrorTest>,
    pub content: Content,
    /// Slots of `$err:code`, `$err:description` and so on.
    pub slots: [usize; 6],
}

#[derive(Clone, Debug)]
pub(crate) enum ErrorTest {
    Any,
    Name(QName),
    Namespace(Option<Arc<str>>),
    Local(Arc<str>),
}

#[derive(Clone, Debug)]
pub(crate) struct Try {
    pub content: Content,
    pub catches: Vec<Catch>,
    pub rollback: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Number {
    pub value: Option<Xp>,
    pub select: Option<Xp>,
    pub level: Level,
    pub count: Option<Arc<Pattern>>,
    pub from: Option<Arc<Pattern>>,
    pub format: Option<Avt>,
    pub lang: Option<Avt>,
    pub letter_value: Option<Avt>,
    pub ordinal: Option<Avt>,
    pub start_at: Option<Avt>,
    pub grouping_separator: Option<Avt>,
    pub grouping_size: Option<Avt>,
    pub compatible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Single,
    Multiple,
    Any,
}

#[derive(Clone, Debug)]
pub(crate) struct AnalyzeString {
    pub select: Xp,
    pub regex: Avt,
    pub flags: Option<Avt>,
    pub matching: Option<Body>,
    pub other: Option<Body>,
}

#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub content: Vec<Content>,
    pub terminate: Option<Avt>,
    pub code: Option<Avt>,
    pub namespaces: Arc<HashMap<String, String>>,
    pub base: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Assert {
    pub test: Xp,
    pub message: Message,
}

#[derive(Clone, Debug)]
pub(crate) struct ResultDocument {
    pub href: Option<Avt>,
    pub format: Option<Avt>,
    /// Serialization parameters with their values.
    pub parameters: Vec<(Arc<str>, Avt)>,
    pub character_maps: Option<Vec<QName>>,
    pub validate: Validate,
    pub body: Body,
    pub base: Option<Arc<str>>,
    pub namespaces: Arc<HashMap<String, String>>,
    pub package: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Evaluate {
    pub xpath: Xp,
    pub ty: Option<SequenceType>,
    pub base: Option<Avt>,
    pub with_params: Option<Xp>,
    pub context_item: Option<Xp>,
    pub namespace_context: Option<Xp>,
    pub schema_aware: Option<Avt>,
    pub params: Vec<WithParam>,
    pub context: PreparedScope,
    pub package: usize,
}

/// The static context of an instruction, for expressions that are only
/// known when it is executed.
#[derive(Clone)]
pub(crate) struct PreparedScope(pub PreparedContext);

impl std::fmt::Debug for PreparedScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreparedScope")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SourceDocument {
    pub streamable: bool,
    pub href: Avt,
    pub validate: Validate,
    pub accumulators: Vec<usize>,
    pub body: Body,
    pub base: Option<Arc<str>>,
    pub package: usize,
}

/// An instruction.
#[derive(Clone, Debug)]
pub(crate) enum Instr {
    /// Where the next instruction is.
    At(Arc<Origin>),
    Text(Arc<str>),
    TextTemplate(Box<Avt>),
    /// One of the two, or `ValueOf`, whose text is not escaped when it is
    /// serialized (§26.2).
    Unescaped(Box<Instr>),
    /// A zero-length string, the value of variables without content.
    EmptyString,
    ValueOf(Box<ValueOf>),
    LiteralElement(Box<LiteralElement>),
    Element(Box<Element>),
    Attribute(Box<Attribute>),
    Namespace(Box<(Avt, Content)>),
    Comment(Box<Content>),
    /// The name, the content and the base URI.
    ProcessingInstruction(Box<(Avt, Content, Option<Arc<str>>)>),
    Document(Box<(Body, Validate, Option<Arc<str>>)>),
    Copy(Box<Copy>),
    CopyOf(Box<CopyOf>),
    Sequence(Xp),
    Block(Body),
    /// `xsl:fork`: the instructions may need the same streamed nodes.
    Fork(Body),
    ApplyTemplates(Box<ApplyTemplates>),
    /// The flags here and below say whether the instruction is in a
    /// construct that is declared to be streamable: such ones do not pass on
    /// the current group (§14.2), also without streaming.
    ApplyImports(Box<(Vec<WithParam>, bool)>),
    NextMatch(Box<(Vec<WithParam>, bool)>),
    /// `xsl:call-template` with the symbol of the template.
    CallTemplate(Box<(usize, Vec<WithParam>, bool)>),
    ForEach(Box<ForEach>),
    ForEachGroup(Box<ForEachGroup>),
    Iterate(Box<Iterate>),
    NextIteration(Vec<WithParam>),
    Break(Box<Content>),
    /// `xsl:if` and `xsl:choose`.
    Choose(Vec<(Option<Xp>, Body)>),
    Variable(Box<(usize, Value, Arc<AtomicBool>)>),
    Number(Box<Number>),
    PerformSort(Box<(Content, Vec<SortKey>)>),
    AnalyzeString(Box<AnalyzeString>),
    Message(Box<Message>),
    Assert(Box<Assert>),
    ResultDocument(Box<ResultDocument>),
    Try(Box<Try>),
    Evaluate(Box<Evaluate>),
    SourceDocument(Box<SourceDocument>),
    Merge(Box<Merge>),
    Map(Body),
    MapEntry(Box<(Xp, Content)>),
    WherePopulated(Body),
    /// A sequence constructor with `xsl:on-empty` or `xsl:on-non-empty`.
    Conditional(Vec<Conditional>),
    /// An error that only counts if the instruction is executed.
    Failure(Error),
}

/// A part of a sequence constructor with conditional parts (§8.4).
#[derive(Clone, Debug)]
pub(crate) enum Conditional {
    /// An instruction, with its place before it.
    Always(Body),
    OnEmpty(Content),
    OnNonEmpty(Content),
}

#[derive(Clone, Debug)]
pub(crate) struct ValueOf {
    pub content: Content,
    pub separator: Option<Avt>,
    /// Whether only the first item counts (XSLT 1.0).
    pub first: bool,
}

/// A pattern (§5.5).
#[derive(Clone, Debug)]
pub(crate) enum Pattern {
    /// `.[...]`
    Item(Vec<Predicate>),
    Union(Vec<Pattern>),
    Intersect(Box<Pattern>, Box<Pattern>),
    Except(Box<Pattern>, Box<Pattern>),
    /// `/`
    Root,
    /// Nodes that an expression selects: variables, `id()`, `key()`.
    Nodes(Xp),
    /// `lhs/rhs`
    Path(Box<Pattern>, Box<Pattern>),
    Step(Step),
    Filter(Box<Pattern>, Vec<Predicate>),
}

/// Which nodes a pattern can match, as far as names and kinds tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reach {
    /// The names of elements, without the same one twice; `None` for elements of any name.
    pub elements: Option<Vec<QName>>,
    /// Whether it can match other nodes than elements, or items that are no nodes.
    pub others: bool,
}

impl Reach {
    const ALL: Reach = Reach { elements: None, others: true };
    const ELEMENTS: Reach = Reach { elements: None, others: false };
    const OTHERS: Reach = Reach { elements: Some(Vec::new()), others: true };

    fn named(name: &QName) -> Reach {
        Reach { elements: Some(vec![name.clone()]), others: false }
    }

    /// What a step matches.
    fn of(axis: Axis, test: &NodeTest) -> Reach {
        match (axis, test) {
            (Axis::Attribute | Axis::Namespace, _) => Reach::OTHERS,
            (_, NodeTest::Name(name)) => Reach::named(name),
            (_, NodeTest::AnyName | NodeTest::Namespace(_) | NodeTest::LocalName(_)) => Reach::ELEMENTS,
            (_, NodeTest::Kind(KindTest::Element(test))) => test.name.as_ref().map_or(Reach::ELEMENTS, Reach::named),
            (_, NodeTest::Kind(KindTest::Text | KindTest::Comment)) => Reach::OTHERS,
            _ => Reach::ALL,
        }
    }

    fn or(mut self, other: Reach) -> Reach {
        self.others |= other.others;
        self.elements = match (self.elements, other.elements) {
            (Some(mut names), Some(more)) => {
                for name in more {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                Some(names)
            }
            _ => None,
        };
        self
    }
}

impl Pattern {
    /// Which nodes can match it.
    pub fn reach(&self) -> Reach {
        match self {
            Pattern::Item(_) | Pattern::Nodes(_) => Reach::ALL,
            Pattern::Root => Reach::OTHERS,
            Pattern::Union(parts) => {
                let none = Reach { elements: Some(Vec::new()), others: false };
                parts.iter().map(Pattern::reach).fold(none, Reach::or)
            }
            Pattern::Intersect(a, _) | Pattern::Except(a, _) | Pattern::Filter(a, _) | Pattern::Path(_, a) => a.reach(),
            Pattern::Step(step) => Reach::of(step.axis, &step.test),
        }
    }

    /// Whether a namespace node can match it.
    pub fn may_match_namespaces(&self) -> bool {
        match self {
            Pattern::Item(_) | Pattern::Nodes(_) => true,
            Pattern::Root => false,
            Pattern::Union(parts) => parts.iter().any(Pattern::may_match_namespaces),
            Pattern::Intersect(a, b) => a.may_match_namespaces() && b.may_match_namespaces(),
            Pattern::Except(a, _) | Pattern::Filter(a, _) | Pattern::Path(_, a) => a.may_match_namespaces(),
            Pattern::Step(step) => matches!(step.axis, Axis::Namespace | Axis::SelfAxis | Axis::DescendantOrSelf),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Step {
    pub axis: Axis,
    pub test: NodeTest,
    pub predicates: Vec<Predicate>,
}

#[derive(Clone, Debug)]
pub(crate) struct Predicate {
    pub expression: Xp,
    /// Whether its value depends on the position.
    pub positional: bool,
    /// Whether it is the same for all nodes that are tested: it uses neither local variables nor `fn:current`.
    pub shared: bool,
}

/// A template, as a named one or the body of a rule.
#[derive(Clone, Debug)]
pub(crate) struct Template {
    pub is_abstract: bool,
    pub params: Vec<Param>,
    pub ty: Option<SequenceType>,
    pub body: Body,
    pub slots: usize,
    pub context: ContextItem,
}

impl Template {
    /// Whether it neither has content nor needs anything for an item.
    pub fn does_nothing(&self) -> bool {
        self.body.is_empty()
            && self.params.is_empty()
            && self.ty.is_none()
            && self.context.ty.is_none()
            && !self.is_abstract
    }
}

/// `xsl:context-item` and `xsl:global-context-item`.
#[derive(Clone, Debug)]
pub(crate) struct ContextItem {
    pub ty: Option<SequenceType>,
    pub usage: Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Usage {
    Required,
    Optional,
    Absent,
}

impl ContextItem {
    /// Whether both say the same; without a type it is `item()`.
    pub fn is_same(&self, other: &Self) -> bool {
        let any = SequenceType::one(ItemType::AnyItem);
        let (a, b) = (self.ty.as_ref().unwrap_or(&any), other.ty.as_ref().unwrap_or(&any));
        self.usage == other.usage && is_subtype(a, b) && is_subtype(b, a)
    }
}

impl Default for ContextItem {
    fn default() -> Self {
        Self { ty: None, usage: Usage::Optional }
    }
}

/// A template rule for one pattern in one mode.
#[derive(Clone, Debug)]
pub(crate) struct Rule {
    pub pattern: Arc<Pattern>,
    /// The template, as an index of implementations.
    pub template: usize,
    /// The import precedence; that of packages that use others is higher.
    pub precedence: usize,
    /// The lowest precedence of the modules that its module imports.
    pub lowest: usize,
    pub priority: f64,
    pub order: usize,
}

/// What happens to items without template rule (§6.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoMatch {
    DeepCopy,
    ShallowCopy,
    DeepSkip,
    ShallowSkip,
    TextOnlyCopy,
    Fail,
}

/// The character maps of a package: the ones that each uses, and its own
/// characters.
pub(crate) type CharacterMaps = HashMap<QName, (Vec<QName>, Vec<(char, String)>)>;

/// Which nodes a mode accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Typed {
    Unspecified,
    Required,
    Forbidden,
    Strict,
    Lax,
}

#[derive(Clone, Debug)]
pub(crate) struct Mode {
    pub name: Option<QName>,
    /// The rules, the best first.
    pub rules: Vec<Rule>,
    pub no_match: NoMatch,
    pub fail_on_multiple: bool,
    pub warn_no_match: bool,
    pub warn_multiple: bool,
    pub typed: Typed,
    pub visibility: Visibility,
    pub accumulators: Vec<usize>,
    pub streamable: bool,
    /// Rules for elements of certain names, and rules for elements of any name, by index.
    pub by_name: HashMap<QName, Arc<RuleList>>,
    pub general: RuleList,
    /// Rules for what is not an element.
    pub others: RuleList,
    pub package: usize,
    /// Whether there is an `xsl:mode`, or `xsl:expose` names the mode.
    pub declared: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Visibility {
    Public,
    Private,
    Final,
    Abstract,
    Hidden,
}

impl Visibility {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim_matches(is_xml_whitespace) {
            "public" => Visibility::Public,
            "private" => Visibility::Private,
            "final" => Visibility::Final,
            "abstract" => Visibility::Abstract,
            "hidden" => Visibility::Hidden,
            _ => return None,
        })
    }

    /// Whether users of the package and the application see it.
    pub fn is_visible(self) -> bool {
        matches!(self, Visibility::Public | Visibility::Final)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Function {
    pub params: Vec<SequenceType>,
    pub ty: Option<SequenceType>,
    pub body: Body,
    pub slots: usize,
    /// Whether results are kept.
    pub cache: bool,
    /// `None` for `maybe`.
    pub new_each_time: Option<bool>,
    pub streamability: Streamability,
}

/// The streamability category of a function (§19.8.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Streamability {
    #[default]
    Unclassified,
    Absorbing,
    Inspection,
    Filter,
    ShallowDescent,
    DeepDescent,
    Ascent,
}

impl Streamability {
    /// Reads the attribute `streamability`. Categories in a namespace that
    /// are not known are the same as none.
    pub fn parse(name: Option<&str>) -> Self {
        match name.unwrap_or_default().trim_matches(is_xml_whitespace) {
            "absorbing" => Self::Absorbing,
            "inspection" => Self::Inspection,
            "filter" => Self::Filter,
            "shallow-descent" => Self::ShallowDescent,
            "deep-descent" => Self::DeepDescent,
            "ascent" => Self::Ascent,
            _ => Self::Unclassified,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Global {
    pub name: QName,
    pub value: Value,
    pub slots: usize,
    pub is_param: bool,
    pub required: bool,
    /// Whether whoever starts the transformation can give the value: not for a parameter that `xsl:override` replaces.
    pub is_open: bool,
    /// The value of a static variable.
    pub fixed: Option<Sequence>,
    pub package: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct AttributeSet {
    pub name: QName,
    /// The parts in the order of their declarations: other sets and
    /// attributes.
    pub parts: Vec<(Vec<usize>, Body)>,
    pub slots: usize,
    pub package: usize,
    pub streamable: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Key {
    pub definitions: Vec<KeyDefinition>,
    pub composite: bool,
    pub collation: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct KeyDefinition {
    pub pattern: Arc<Pattern>,
    pub content: Content,
    pub slots: usize,
    /// Whether values compare as strings (XSLT 1.0).
    pub compatible: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Accumulator {
    pub initial: Xp,
    pub ty: Option<SequenceType>,
    /// The rules, the last first.
    pub rules: Vec<AccumulatorRule>,
}

#[derive(Clone, Debug)]
pub(crate) struct AccumulatorRule {
    pub pattern: Arc<Pattern>,
    pub end: bool,
    pub content: Content,
    /// The slot of `$value`.
    pub slot: usize,
    pub slots: usize,
}

/// Serialization parameters that are not evaluated yet. Names in them are
/// EQNames.
#[derive(Clone, Debug)]
pub(crate) struct OutputDefinition {
    pub parameters: BTreeMap<String, String>,
    pub character_maps: Vec<QName>,
    pub base: Option<Arc<str>>,
}

/// A rule of `xsl:strip-space` or `xsl:preserve-space`.
#[derive(Clone, Debug)]
pub(crate) struct SpaceRule {
    pub test: NameTest,
    pub strip: bool,
    pub precedence: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NameTest {
    Any,
    Name(QName),
    Namespace(Option<Arc<str>>),
    Local(Arc<str>),
}

impl NameTest {
    pub fn matches(&self, name: &QName) -> bool {
        match self {
            NameTest::Any => true,
            NameTest::Name(n) => n == name,
            NameTest::Namespace(n) => n.as_deref() == name.namespace(),
            NameTest::Local(n) => **n == *name.local_name(),
        }
    }

    pub fn priority(&self) -> u8 {
        match self {
            NameTest::Any => 0,
            NameTest::Namespace(_) | NameTest::Local(_) => 1,
            NameTest::Name(_) => 2,
        }
    }
}

/// A package with what is visible in it, by name.
#[derive(Clone)]
pub(crate) struct Package {
    /// Whether it is an `xsl:package`, where templates and modes can only
    /// be used from outside if they are public.
    pub explicit: bool,
    pub templates: HashMap<QName, (usize, Visibility)>,
    pub modes: HashMap<Option<QName>, usize>,
    pub functions: HashMap<(QName, usize), (usize, Visibility)>,
    pub variables: HashMap<QName, (usize, Visibility)>,
    pub sets: HashMap<QName, (usize, Visibility)>,
    pub keys: HashMap<QName, usize>,
    pub accumulators: HashMap<QName, usize>,
    pub outputs: HashMap<Option<QName>, OutputDefinition>,
    pub character_maps: CharacterMaps,
    pub spaces: Vec<SpaceRule>,
    pub formats: HashMap<Option<QName>, DecimalFormat>,
    pub context: ContextItem,
    pub library: Arc<FunctionLibrary>,
    /// The implementations of the functions, by symbol, without those that
    /// override them in other packages.
    pub implementations: HashMap<usize, usize>,
    pub schema: Option<Schema>,
    pub strip_types: bool,
    /// Whether the version of the outermost element is less than 2.0.
    pub old: bool,
    pub default_mode: Option<QName>,
}

/// A compiled stylesheet.
#[derive(Default)]
pub(crate) struct Program {
    /// The functions that the host adds.
    pub extensions: std::sync::Arc<nimloth_functions::FunctionLibrary>,
    pub templates: Vec<Template>,
    /// Implementations by symbol.
    pub template_symbols: Vec<usize>,
    pub functions: Vec<Function>,
    pub function_symbols: Vec<usize>,
    pub globals: Vec<Global>,
    pub global_symbols: Vec<usize>,
    pub sets: Vec<AttributeSet>,
    pub set_symbols: Vec<usize>,
    pub modes: Vec<Mode>,
    pub keys: Vec<Key>,
    pub accumulators: Vec<Accumulator>,
    /// The packages; the last one is the stylesheet itself.
    pub packages: Vec<Package>,
    /// Whether something is declared to be streamable.
    pub streams: bool,
    /// Whether such a construct is not guaranteed to be.
    pub not_streamable: bool,
    /// Whether an expression depends on the size of a focus that an instruction
    /// around it does not give.
    pub uses_size: bool,
    /// Where the parts are, for profiles.
    pub places: crate::profile::Places,
}
