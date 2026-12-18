//! The parts of XQuery 3.1 that XPath does not have: expressions, modules and
//! their prologs.

use std::sync::Arc;

use nimloth_xdm::types::{ItemType, SequenceType};
use nimloth_xdm::{QName, SchemaType, Span};

use super::{Expr, NodeTest, Param};
use crate::static_context::StaticContext;

/// A namespace declaration: a prefix, `None` for the default namespace, and
/// its URI, `""` for none.
pub type Namespace = (Option<Arc<str>>, Arc<str>);

/// An expression that only XQuery has.
#[derive(Clone, Debug)]
pub enum QueryExpr {
    /// A FLWOR expression. Those with nothing but simple `for`, `let` and
    /// `where` are nested expressions instead.
    Flwor {
        /// All clauses but `return`.
        clauses: Vec<Clause>,
        /// The expression of `return`.
        body: Expr,
    },
    /// A value that must have a type (`for $x as T`, `let $x as T`).
    Checked {
        /// The value.
        expr: Expr,
        /// The type.
        ty: SequenceType,
        /// Whether the type is that of each item.
        each: bool,
    },
    /// `switch`
    Switch {
        /// The value compared with the cases.
        operand: Expr,
        /// The cases with their operands.
        cases: Vec<(Vec<Expr>, Expr)>,
        /// The result if no case applies.
        default: Expr,
    },
    /// `typeswitch`
    Typeswitch {
        /// The value whose type counts.
        operand: Expr,
        /// The cases; that of `default` is the last one, without types.
        cases: Vec<TypeCase>,
    },
    /// `try` and `catch`
    Try {
        /// The expression whose errors are caught.
        body: Expr,
        /// The names of the errors and what happens then.
        catches: Vec<(Vec<NodeTest>, Expr)>,
    },
    /// `validate`
    Validate {
        /// How to validate.
        how: ValidationMode,
        /// The document or element.
        expr: Expr,
    },
    /// A direct or computed element constructor.
    Element {
        /// The name.
        name: ConstructorName,
        /// Namespace declarations.
        namespaces: Vec<Namespace>,
        /// The attributes of the start tag.
        attributes: Vec<(QName, Vec<Part>)>,
        /// The content.
        content: Vec<Part>,
    },
    /// A computed attribute constructor.
    Attribute {
        /// The name.
        name: ConstructorName,
        /// The value.
        value: Expr,
    },
    /// `document { ... }`
    Document(Expr),
    /// `text { ... }`
    Text(Expr),
    /// A comment constructor.
    Comment(Expr),
    /// A processing instruction constructor.
    ProcessingInstruction {
        /// The target.
        name: ConstructorName,
        /// The content.
        value: Expr,
    },
    /// `namespace p { ... }`
    Namespace {
        /// The prefix.
        prefix: ConstructorName,
        /// The URI.
        uri: Expr,
    },
    /// A string constructor.
    String(Vec<Part>),
}

/// The name in a constructor.
#[derive(Clone, Debug)]
pub enum ConstructorName {
    /// A name in the query.
    Fixed(Box<QName>),
    /// An expression for the name.
    Computed(Box<Expr>),
}

/// A part of the content of a constructor.
#[derive(Clone, Debug)]
pub enum Part {
    /// Literal text.
    Text(Arc<str>),
    /// An expression in braces.
    Enclosed(Expr),
    /// A direct constructor.
    Node(Expr),
}

/// How an expression `validate` works.
#[derive(Clone, Debug)]
pub enum ValidationMode {
    /// `strict`
    Strict,
    /// `lax`
    Lax,
    /// `type T`
    Type(Arc<SchemaType>),
}

/// A case of `typeswitch`.
#[derive(Clone, Debug)]
pub struct TypeCase {
    /// The variable for the operand.
    pub var: Option<QName>,
    /// The types; `None` for `default`.
    pub types: Option<Vec<SequenceType>>,
    /// The result.
    pub body: Expr,
}

/// A clause of a FLWOR expression.
#[derive(Clone, Debug)]
pub enum Clause {
    /// One binding of `for`.
    For {
        /// The variable.
        var: QName,
        /// The type of its values, if it can be empty.
        ty: Option<SequenceType>,
        /// `allowing empty`
        allow_empty: bool,
        /// The variable after `at`.
        position: Option<QName>,
        /// The binding sequence.
        input: Expr,
    },
    /// One binding of `let`.
    Let {
        /// The variable.
        var: QName,
        /// The value.
        value: Expr,
    },
    /// `for tumbling window` and `for sliding window`
    Window(Box<Window>),
    /// `where`
    Where(Expr),
    /// `group by`
    GroupBy(Vec<GroupingKey>),
    /// `order by`
    OrderBy(Vec<OrderKey>),
    /// `count`
    Count(QName),
}

/// A window clause.
#[derive(Clone, Debug)]
pub struct Window {
    /// Whether windows can overlap.
    pub sliding: bool,
    /// The variable for the window.
    pub var: QName,
    /// Its type.
    pub ty: Option<SequenceType>,
    /// The binding sequence.
    pub input: Expr,
    /// Where windows start.
    pub start: WindowCondition,
    /// Where they end.
    pub end: Option<WindowCondition>,
    /// Whether windows without end do not count.
    pub only_end: bool,
}

/// A condition of a window clause.
#[derive(Clone, Debug)]
pub struct WindowCondition {
    /// The variable for the item.
    pub current: Option<QName>,
    /// The variable for its position.
    pub position: Option<QName>,
    /// The variable for the item before it.
    pub previous: Option<QName>,
    /// The variable for the item after it.
    pub next: Option<QName>,
    /// The condition.
    pub when: Expr,
}

/// A grouping key.
#[derive(Clone, Debug)]
pub struct GroupingKey {
    /// The variable.
    pub var: QName,
    /// The declared type.
    pub ty: Option<SequenceType>,
    /// The value; that of the variable if there is none.
    pub value: Option<Expr>,
    /// The URI of the collation.
    pub collation: Option<Arc<str>>,
}

/// A key of `order by`.
#[derive(Clone, Debug)]
pub struct OrderKey {
    /// The value.
    pub value: Expr,
    /// `descending`
    pub descending: bool,
    /// `empty greatest`
    pub empty_greatest: bool,
    /// The URI of the collation.
    pub collation: Option<Arc<str>>,
}

/// A main or library module.
#[derive(Clone, Debug)]
pub struct Module {
    /// The prefix and namespace of a library module.
    pub library: Option<(Arc<str>, Arc<str>)>,
    /// The static context after the first part of the prolog.
    pub context: StaticContext,
    /// The imported modules.
    pub imports: Vec<Import>,
    /// The variables.
    pub variables: Vec<VariableDeclaration>,
    /// The functions.
    pub functions: Vec<FunctionDeclaration>,
    /// The declaration of the context item.
    pub context_item: Option<ContextItemDeclaration>,
    /// The options.
    pub options: Vec<(QName, String, Span)>,
    /// The query, unless it is a library module.
    pub body: Option<Expr>,
}

/// An import of a module or a schema.
#[derive(Clone, Debug)]
pub struct Import {
    /// The prefix; `Some("")` for the default element namespace.
    pub prefix: Option<Arc<str>>,
    /// The target namespace.
    pub namespace: Arc<str>,
    /// The location hints.
    pub locations: Vec<Arc<str>>,
    /// Where it is.
    pub span: Span,
}

/// A variable declaration.
#[derive(Clone, Debug)]
pub struct VariableDeclaration {
    /// The name.
    pub name: QName,
    /// The type.
    pub ty: Option<SequenceType>,
    /// The value, for external variables the default value.
    pub value: Option<Expr>,
    /// Whether the host gives the value.
    pub external: bool,
    /// Whether other modules cannot see it.
    pub private: bool,
    /// Where it is.
    pub span: Span,
}

/// A function declaration.
#[derive(Clone, Debug)]
pub struct FunctionDeclaration {
    /// The name.
    pub name: QName,
    /// The parameters.
    pub params: Vec<Param>,
    /// The result type.
    pub result: Option<SequenceType>,
    /// The body; external functions have none.
    pub body: Option<Expr>,
    /// Whether other modules cannot see it.
    pub private: bool,
    /// Where it is.
    pub span: Span,
}

/// The declaration of the context item.
#[derive(Clone, Debug)]
pub struct ContextItemDeclaration {
    /// The type.
    pub ty: Option<ItemType>,
    /// The value, for an external one the default value.
    pub value: Option<Expr>,
    /// Whether the host gives the value.
    pub external: bool,
    /// Where it is.
    pub span: Span,
}
