//! Character classes from XML 1.0 (Fifth Edition), XML 1.1 and Namespaces in
//! XML. Names are the same in both versions.
//!
//! These predicates are shared by the XML parser, the XPath lexer and the
//! casting rules for name-derived string types.

/// XML 1.0 production \[2\] `Char`.
pub fn is_xml_char(c: char) -> bool {
    matches!(c,
        '\u{9}' | '\u{A}' | '\u{D}'
        | '\u{20}'..='\u{D7FF}'
        | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}')
}

/// XML 1.1 production \[2\] `Char`: everything but U+0000, surrogates and
/// two non-characters.
pub fn is_xml11_char(c: char) -> bool {
    !matches!(c, '\0' | '\u{FFFE}' | '\u{FFFF}')
}

/// XML 1.1 production \[2a\] `RestrictedChar`: the controls that documents
/// may only contain as character references.
pub fn is_xml11_restricted_char(c: char) -> bool {
    matches!(c,
        '\u{1}'..='\u{8}' | '\u{B}'..='\u{C}' | '\u{E}'..='\u{1F}'
        | '\u{7F}'..='\u{84}' | '\u{86}'..='\u{9F}')
}

/// A version of XML. It says which characters there are, and for what is
/// text in XML or XQuery also how lines end and whether prefixes can be
/// undeclared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum XmlVersion {
    /// XML 1.0, where most controls are no characters.
    #[default]
    V1_0,
    /// XML 1.1, where all characters but U+0000, U+FFFE and U+FFFF are there.
    V1_1,
}

impl XmlVersion {
    /// The production `Char`.
    pub fn allows(self, c: char) -> bool {
        match self {
            Self::V1_0 => is_xml_char(c),
            Self::V1_1 => is_xml11_char(c),
        }
    }
}

impl std::str::FromStr for XmlVersion {
    type Err = crate::Error;

    /// `1.0` or `1.1`.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` for everything else.
    fn from_str(text: &str) -> crate::Result<Self> {
        match text {
            "1.0" => Ok(Self::V1_0),
            "1.1" => Ok(Self::V1_1),
            _ => Err(crate::Error::nimloth(
                crate::NimlothCode::InvalidArgument,
                format!("there is no XML version '{text}', only 1.0 and 1.1"),
            )),
        }
    }
}

/// XML 1.0 production \[3\] `S` (a single whitespace character).
pub fn is_xml_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// XML 1.0 production \[4\] `NameStartChar`.
pub fn is_name_start_char(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}'
        | '\u{D8}'..='\u{F6}'
        | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}'
        | '\u{37F}'..='\u{1FFF}'
        | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}'
        | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}'
        | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

/// XML 1.0 production \[4a\] `NameChar`.
pub fn is_name_char(c: char) -> bool {
    is_name_start_char(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// First character of an `NCName` (a `NameStartChar` other than `:`).
pub fn is_ncname_start_char(c: char) -> bool {
    c != ':' && is_name_start_char(c)
}

/// Subsequent character of an `NCName` (a `NameChar` other than `:`).
pub fn is_ncname_char(c: char) -> bool {
    c != ':' && is_name_char(c)
}

/// Whether a public identifier can have `c` (`PubidChar`, XML 1.0, production 13).
pub fn is_public_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(c)
}

/// Whether `s` matches the `NCName` production of Namespaces in XML.
pub fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if is_ncname_start_char(c) => chars.all(is_ncname_char),
        _ => false,
    }
}

/// Whether `s` matches the XML `Name` production.
pub fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if is_name_start_char(c) => chars.all(is_name_char),
        _ => false,
    }
}

/// Whether `s` matches the XML `Nmtoken` production.
pub fn is_nmtoken(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_name_char)
}

/// Whether `s` is a lexical `QName` (`NCName` or `NCName:NCName`).
pub fn is_qname(s: &str) -> bool {
    match s.split_once(':') {
        Some((prefix, local)) => is_ncname(prefix) && is_ncname(local),
        None => is_ncname(s),
    }
}

/// Removes leading and trailing XML whitespace (not Unicode whitespace).
pub fn trim_xml_whitespace(s: &str) -> &str {
    s.trim_matches(is_xml_whitespace)
}

/// The XML Schema `collapse` whitespace facet.
pub fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split(is_xml_whitespace).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The XML Schema `replace` whitespace facet.
pub fn replace_whitespace(s: &str) -> String {
    s.chars().map(|c| if matches!(c, '\t' | '\n' | '\r') { ' ' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_ncname("book"));
        assert!(is_ncname("_a-b.c1"));
        assert!(!is_ncname("a:b"));
        assert!(!is_ncname("1a"));
        assert!(!is_ncname(""));
        assert!(is_qname("a:b"));
        assert!(!is_qname("a:b:c"));
        assert!(!is_qname(":b"));
        assert!(is_nmtoken("1a"));
        assert!(is_ncname("\u{00E4}pfel"));
    }

    #[test]
    fn whitespace_facets() {
        assert_eq!(collapse_whitespace("  a \t b\n\nc  "), "a b c");
        assert_eq!(replace_whitespace("a\tb\nc"), "a b c");
        assert_eq!(trim_xml_whitespace("\u{A0} a "), "\u{A0} a");
    }
}
