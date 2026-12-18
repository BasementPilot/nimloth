//! Well-known namespace URIs.

/// The `xml` namespace, permanently bound to the prefix `xml`.
pub const XML: &str = "http://www.w3.org/XML/1998/namespace";
/// The namespace of namespace declaration attributes.
pub const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
/// XML Schema namespace (`xs`).
pub const XS: &str = "http://www.w3.org/2001/XMLSchema";
/// XML Schema instance namespace (`xsi`).
pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
/// Standard function namespace (`fn`).
pub const FN: &str = "http://www.w3.org/2005/xpath-functions";
/// Mathematical function namespace (`math`).
pub const MATH: &str = "http://www.w3.org/2005/xpath-functions/math";
/// Map function namespace (`map`).
pub const MAP: &str = "http://www.w3.org/2005/xpath-functions/map";
/// Array function namespace (`array`).
pub const ARRAY: &str = "http://www.w3.org/2005/xpath-functions/array";
/// Namespace of W3C error codes (`err`).
pub const ERR: &str = "http://www.w3.org/2005/xqt-errors";
/// Namespace of Nimloth-specific (implementation-defined) error codes.
pub const NIMLOTH_ERR: &str = "urn:nimloth:errors";
/// The Unicode codepoint collation, the default collation of Nimloth.
pub const CODEPOINT_COLLATION: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// The XHTML namespace.
pub const XHTML: &str = "http://www.w3.org/1999/xhtml";
/// SVG.
pub const SVG: &str = "http://www.w3.org/2000/svg";
/// MathML.
pub const MATHML: &str = "http://www.w3.org/1998/Math/MathML";

/// The namespace of serialization parameter elements.
pub const OUTPUT: &str = "http://www.w3.org/2010/xslt-xquery-serialization";
