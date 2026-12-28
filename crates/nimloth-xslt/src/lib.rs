//! XSLT 3.0 for Nimloth.
//!
//! A [`Stylesheet`] is compiled once and can be used for any number of
//! transformations, also in several threads.
//!
//! ```
//! use nimloth_xslt::{Stylesheet, Transformation};
//!
//! let sheet = Stylesheet::parse(
//!     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
//!        <xsl:template match='/'><sum><xsl:value-of select='sum(//n)'/></sum></xsl:template>
//!      </xsl:stylesheet>",
//! )?;
//! let source = nimloth_xml::parse_str("<doc><n>1</n><n>2</n></doc>", &Default::default())?;
//! let results = Transformation::new(&sheet).source(source.root()).run().into_result()?;
//! assert!(results.principal().serialize()?.ends_with("<sum>3</sum>"));
//! # Ok::<(), nimloth_xdm::Error>(())
//! ```
//!
//! Specification: <https://www.w3.org/TR/xslt-30/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod avt;
mod compile;
mod function;
mod functions;
mod home;
mod ir;
mod loader;
mod output;
mod profile;
mod run;
mod space;
mod syntax;
mod transform;
mod tree;

/// What editors need to know about the elements of XSLT.
#[doc(hidden)]
pub mod vocabulary {
    /// An attribute that an element can have.
    #[derive(Clone, Copy, Debug)]
    pub struct Attribute {
        pub name: &'static str,
        pub is_required: bool,
        /// Whether the value is an attribute value template.
        pub is_template: bool,
        /// `b` for booleans, values with `|` between them, or a hint.
        pub kind: &'static str,
    }

    /// The elements that the element `parent` can have.
    pub fn children(parent: &str) -> Vec<&'static str> {
        crate::syntax::children(parent)
    }

    /// The attributes of an element, without those that every element can have.
    pub fn attributes(element: &str) -> Vec<Attribute> {
        let all = crate::syntax::find(element).into_iter().flat_map(crate::syntax::Syntax::attributes);
        all.map(|a| Attribute { name: a.name, is_required: a.required, is_template: a.template, kind: a.kind })
            .collect()
    }

    /// The functions that expressions in stylesheets can call.
    pub fn functions() -> Vec<nimloth_functions::FunctionSignature> {
        let library = crate::functions::library(0, true);
        library.iter().flat_map(|l| l.iter()).map(|f| f.signature().clone()).collect()
    }

    /// The attributes that every element can have.
    pub const STANDARD: [&str; 9] = crate::syntax::STANDARD;
}

/// The namespace of an attribute `module` with which programs that write stylesheets say from which document an
/// element of XSLT comes. The line of the element is one in that document.
///
/// In an attribute `variables`, they can say which global variables names mean in the element: a list of names, each
/// followed by that of the variable, or by `-` if the name is not declared there.
#[doc(hidden)]
pub const ORIGIN: &str = "urn:nimloth:origin";

/// How warnings about errors in patterns begin.
#[doc(hidden)]
pub const PATTERN_ERROR: &str = "a pattern does not match because of an error: ";

pub use function::TransformFunction;
pub use output::{ResultOpener, ResultTree};
pub use profile::{Profile, ProfileEntry, ProfileKind};
pub use transform::{Message, Outcome, Results, Stylesheet, StylesheetBuilder, Transformation};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
