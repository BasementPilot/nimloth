//! The syntax of the elements in the XSLT namespace (XSLT 3.0 appendix B).

use nimloth_xdm::chars::is_xml_whitespace;

/// What an element may contain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    /// Nothing.
    Empty,
    /// Only text.
    Text,
    /// Only the elements with these names.
    Only(&'static [&'static str]),
    /// A sequence constructor after any of these elements, and these
    /// elements at its end.
    Constructor(&'static [&'static str], &'static [&'static str]),
    /// Declarations and the elements with these names.
    Declarations(&'static [&'static str]),
    /// Anything, not checked here.
    Any,
}

/// The syntax of an element.
pub(crate) struct Syntax {
    pub name: &'static str,
    /// Contains `i` for instructions and `d` for declarations.
    pub category: &'static str,
    /// Attributes: `name` or `name!` if it is required, and after `:` the
    /// kind of value. In `{}` it is an attribute value template.
    attributes: &'static str,
    pub content: Content,
}

/// A permitted attribute.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AttributeSyntax {
    pub name: &'static str,
    pub required: bool,
    pub template: bool,
    /// `b` for booleans, values with `|` between them, or a name that is
    /// only a hint for readers.
    pub kind: &'static str,
}

impl Syntax {
    pub fn attributes(&self) -> impl Iterator<Item = AttributeSyntax> {
        self.attributes.split_ascii_whitespace().map(|a| {
            let (name, kind) = a.split_once(':').unwrap_or((a, ""));
            let template = kind.starts_with('{');
            AttributeSyntax {
                name: name.trim_end_matches('!'),
                required: name.ends_with('!'),
                template,
                kind: kind.trim_matches(['{', '}']),
            }
        })
    }

    pub fn is_instruction(&self) -> bool {
        self.category.contains('i')
    }

    pub fn is_declaration(&self) -> bool {
        self.category.contains('d')
    }
}

/// Attributes that every XSLT element can have (§3.4), and literal result
/// elements in the XSLT namespace.
pub(crate) const STANDARD: [&str; 9] = [
    "default-collation",
    "default-mode",
    "default-validation",
    "exclude-result-prefixes",
    "expand-text",
    "extension-element-prefixes",
    "use-when",
    "version",
    "xpath-default-namespace",
];

const SEQ: Content = Content::Constructor(&[], &[]);
const WITH_PARAM: Content = Content::Only(&["with-param"]);

macro_rules! serialization {
    ($before:literal, $open:literal, $close:literal) => {
        concat!(
            $before,
            " allow-duplicate-names:",
            $open,
            "b",
            $close,
            " build-tree:",
            $open,
            "b",
            $close,
            " byte-order-mark:",
            $open,
            "b",
            $close,
            " cdata-section-elements:",
            $open,
            "eqnames",
            $close,
            " doctype-public:",
            $open,
            "string",
            $close,
            " doctype-system:",
            $open,
            "string",
            $close,
            " encoding:",
            $open,
            "string",
            $close,
            " escape-uri-attributes:",
            $open,
            "b",
            $close,
            " html-version:",
            $open,
            "decimal",
            $close,
            " include-content-type:",
            $open,
            "b",
            $close,
            " indent:",
            $open,
            "b",
            $close,
            " item-separator:",
            $open,
            "string",
            $close,
            " json-node-output-method:",
            $open,
            "method",
            $close,
            " media-type:",
            $open,
            "string",
            $close,
            " method:",
            $open,
            "method",
            $close,
            " normalization-form:",
            $open,
            "form",
            $close,
            " omit-xml-declaration:",
            $open,
            "b",
            $close,
            " parameter-document:",
            $open,
            "uri",
            $close,
            " standalone:",
            $open,
            "standalone",
            $close,
            " suppress-indentation:",
            $open,
            "eqnames",
            $close,
            " undeclare-prefixes:",
            $open,
            "b",
            $close,
            " use-character-maps:eqnames"
        )
    };
}

/// All elements.
#[rustfmt::skip]
pub(crate) static ELEMENTS: &[Syntax] = &[
    e("accept", "", "component!:template|function|attribute-set|variable|mode|* names!:tokens visibility!:public|private|final|abstract|hidden", Content::Empty),
    e("accumulator", "d", "name!:eqname initial-value!:expression as:type streamable:b", Content::Only(&["accumulator-rule"])),
    e("accumulator-rule", "", "match!:pattern phase:start|end select:expression", SEQ),
    e("analyze-string", "i", "select!:expression regex!:{string} flags:{string}", Content::Only(&["matching-substring", "non-matching-substring", "fallback"])),
    e("apply-imports", "i", "", WITH_PARAM),
    e("apply-templates", "i", "select:expression mode:token", Content::Only(&["sort", "with-param"])),
    e("assert", "i", "test!:expression select:expression error-code:{eqname}", SEQ),
    e("attribute", "i", "name!:{qname} namespace:{uri} select:expression separator:{string} type:eqname validation:strict|lax|preserve|strip", SEQ),
    e("attribute-set", "d", "name!:eqname use-attribute-sets:eqnames visibility:public|private|final|abstract streamable:b", Content::Only(&["attribute"])),
    e("break", "i", "select:expression", SEQ),
    e("call-template", "i", "name!:eqname", WITH_PARAM),
    e("catch", "", "errors:tokens select:expression", SEQ),
    e("character-map", "d", "name!:eqname use-character-maps:eqnames", Content::Only(&["output-character"])),
    e("choose", "i", "", Content::Only(&["when", "otherwise"])),
    e("comment", "i", "select:expression", SEQ),
    e("context-item", "", "as:itemtype use:required|optional|absent", Content::Empty),
    e("copy", "i", "select:expression copy-namespaces:b inherit-namespaces:b use-attribute-sets:eqnames type:eqname validation:strict|lax|preserve|strip", SEQ),
    e("copy-of", "i", "select!:expression copy-accumulators:b copy-namespaces:b type:eqname validation:strict|lax|preserve|strip", Content::Empty),
    e("decimal-format", "d", "name:eqname decimal-separator:char grouping-separator:char infinity:string minus-sign:char exponent-separator:char NaN:string percent:char per-mille:char zero-digit:char digit:char pattern-separator:char", Content::Empty),
    e("document", "i", "validation:strict|lax|preserve|strip type:eqname", SEQ),
    e("element", "i", "name!:{qname} namespace:{uri} inherit-namespaces:b use-attribute-sets:eqnames type:eqname validation:strict|lax|preserve|strip", SEQ),
    e("evaluate", "i", "xpath!:expression as:type base-uri:{uri} with-params:expression context-item:expression namespace-context:expression schema-aware:{b}", Content::Only(&["with-param", "fallback"])),
    e("expose", "", "component!:template|function|attribute-set|variable|mode|* names!:tokens visibility!:public|private|final|abstract", Content::Empty),
    e("fallback", "i", "", SEQ),
    e("for-each", "i", "select!:expression", Content::Constructor(&["sort"], &[])),
    e("for-each-group", "i", "select!:expression group-by:expression group-adjacent:expression group-starting-with:pattern group-ending-with:pattern composite:b collation:{uri}", Content::Constructor(&["sort"], &[])),
    e("fork", "i", "", Content::Only(&["fallback", "sequence", "for-each-group"])),
    e("function", "d", "name!:eqname as:type visibility:public|private|final|abstract streamability:eqname override-extension-function:b override:b new-each-time:new cache:b", Content::Constructor(&["param"], &[])),
    e("global-context-item", "d", "as:itemtype use:required|optional|absent", Content::Empty),
    e("if", "i", "test!:expression", SEQ),
    e("import", "d", "href!:uri", Content::Empty),
    e("import-schema", "d", "namespace:uri schema-location:uri", Content::Any),
    e("include", "d", "href!:uri", Content::Empty),
    e("iterate", "i", "select!:expression", Content::Constructor(&["param", "on-completion"], &[])),
    e("key", "d", "name!:eqname match!:pattern use:expression composite:b collation:uri", SEQ),
    e("map", "i", "", SEQ),
    e("map-entry", "i", "key!:expression select:expression", SEQ),
    e("matching-substring", "", "", SEQ),
    e("merge", "i", "", Content::Only(&["merge-source", "merge-action", "fallback"])),
    e("merge-action", "", "", SEQ),
    e("merge-key", "", "select:expression lang:{language} order:{ascending|descending} collation:{uri} case-order:{upper-first|lower-first} data-type:{datatype}", SEQ),
    e("merge-source", "", "name:ncname for-each-item:expression for-each-source:expression select!:expression streamable:b use-accumulators:tokens sort-before-merge:b validation:strict|lax|preserve|strip type:eqname", Content::Only(&["merge-key"])),
    e("message", "i", "select:expression terminate:{b} error-code:{eqname}", SEQ),
    e("mode", "d", "name:eqname streamable:b on-no-match:deep-copy|shallow-copy|deep-skip|shallow-skip|text-only-copy|fail on-multiple-match:use-last|fail warning-on-no-match:b warning-on-multiple-match:b typed:typed use-accumulators:tokens visibility:public|private|final", Content::Empty),
    e("namespace", "i", "name!:{prefix} select:expression", SEQ),
    e("namespace-alias", "d", "stylesheet-prefix!:alias result-prefix!:alias", Content::Empty),
    e("next-iteration", "i", "", WITH_PARAM),
    e("next-match", "i", "", Content::Only(&["with-param", "fallback"])),
    e("non-matching-substring", "", "", SEQ),
    e("number", "i", "value:expression select:expression level:single|multiple|any count:pattern from:pattern format:{string} lang:{language} letter-value:{alphabetic|traditional} ordinal:{string} start-at:{integers} grouping-separator:{char} grouping-size:{integer}", Content::Empty),
    e("on-completion", "", "select:expression", SEQ),
    e("on-empty", "i", "select:expression", SEQ),
    e("on-non-empty", "i", "select:expression", SEQ),
    e("otherwise", "", "", SEQ),
    e("output", "d", serialization!("name:eqname version:nmtoken", "", ""), Content::Empty),
    e("output-character", "", "character!:char string!:string", Content::Empty),
    e("override", "", "", Content::Only(&["template", "function", "variable", "param", "attribute-set"])),
    e("package", "", "id:id name:uri package-version:string version!:decimal input-type-annotations:preserve|strip|unspecified declared-modes:b", Content::Declarations(&["expose"])),
    e("param", "d", "name!:eqname select:expression as:type required:b tunnel:b static:b", SEQ),
    e("perform-sort", "i", "select:expression", Content::Constructor(&["sort"], &[])),
    e("preserve-space", "d", "elements!:tokens", Content::Empty),
    e("processing-instruction", "i", "name!:{string} select:expression", SEQ),
    e("result-document", "i", serialization!("format:{eqname} href:{uri} validation:strict|lax|preserve|strip type:eqname output-version:{nmtoken}", "{", "}"), SEQ),
    e("sequence", "i", "select:expression", SEQ),
    e("sort", "", "select:expression lang:{language} order:{ascending|descending} collation:{uri} stable:{b} case-order:{upper-first|lower-first} data-type:{datatype}", SEQ),
    e("source-document", "i", "href!:{uri} streamable:b use-accumulators:tokens validation:strict|lax|preserve|strip type:eqname", SEQ),
    e("strip-space", "d", "elements!:tokens", Content::Empty),
    e("stylesheet", "", "id:id version!:decimal input-type-annotations:preserve|strip|unspecified", Content::Declarations(&[])),
    e("template", "d", "match:pattern name:eqname priority:decimal mode:tokens as:type visibility:public|private|final|abstract", Content::Constructor(&["context-item", "param"], &[])),
    e("text", "i", "disable-output-escaping:b", Content::Text),
    e("transform", "", "id:id version!:decimal input-type-annotations:preserve|strip|unspecified", Content::Declarations(&[])),
    e("try", "i", "select:expression rollback-output:b", Content::Constructor(&[], &["catch", "fallback"])),
    e("use-package", "d", "name!:uri package-version:string", Content::Only(&["accept", "override"])),
    e("value-of", "i", "select:expression separator:{string} disable-output-escaping:b", SEQ),
    e("variable", "di", "name!:eqname select:expression as:type static:b visibility:public|private|final|abstract", SEQ),
    e("when", "", "test!:expression", SEQ),
    e("where-populated", "i", "", SEQ),
    e("with-param", "", "name!:eqname select:expression as:type tunnel:b", SEQ),
];

const fn e(name: &'static str, category: &'static str, attributes: &'static str, content: Content) -> Syntax {
    Syntax { name, category, attributes, content }
}

/// The syntax of `xsl:name`.
pub(crate) fn find(name: &str) -> Option<&'static Syntax> {
    ELEMENTS.binary_search_by(|e| e.name.cmp(name)).ok().and_then(|i| ELEMENTS.get(i))
}

/// The value of a boolean attribute.
pub(crate) fn boolean(value: &str) -> Option<bool> {
    match value.trim_matches(is_xml_whitespace) {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// Whether `value` is permitted by the kind of an attribute.
pub(crate) fn permits(kind: &str, value: &str) -> bool {
    let value = value.trim_matches(is_xml_whitespace);
    match kind {
        "b" => boolean(value).is_some(),
        "new" => value == "maybe" || boolean(value).is_some(),
        "typed" => matches!(value, "strict" | "lax" | "unspecified") || boolean(value).is_some(),
        "standalone" => value == "omit" || boolean(value).is_some(),
        "decimal" => {
            !value.is_empty() && nimloth_xdm::atomic::cast_from_str(value, nimloth_xdm::AtomicType::Decimal).is_ok()
        }
        "integers" => {
            let mut all = value.split_ascii_whitespace().peekable();
            all.peek().is_some()
                // Not with a plus sign (§12.1).
                && all.all(|n| {
                    let integer = nimloth_xdm::atomic::cast_from_str(n, nimloth_xdm::AtomicType::Integer);
                    !n.starts_with('+') && integer.is_ok()
                })
        }
        "language" => {
            value.is_empty() || nimloth_xdm::atomic::cast_from_str(value, nimloth_xdm::AtomicType::Language).is_ok()
        }
        "ncname" => nimloth_xdm::chars::is_ncname(value),
        "alias" => value == "#default" || nimloth_xdm::chars::is_ncname(value),
        "prefix" => value.is_empty() || nimloth_xdm::chars::is_ncname(value),
        k if k.contains('|') => k.split('|').any(|k| k == value),
        _ => true,
    }
}

/// The names of the elements that the element `parent` can have, for editors.
pub(crate) fn children(parent: &str) -> Vec<&'static str> {
    let names = |test: fn(&Syntax) -> bool| ELEMENTS.iter().filter(move |s| test(s)).map(|s| s.name);
    match find(parent).map(|s| s.content) {
        None | Some(Content::Empty | Content::Text) => Vec::new(),
        Some(Content::Only(only)) => only.to_vec(),
        Some(Content::Constructor(before, after)) => {
            before.iter().copied().chain(names(Syntax::is_instruction)).chain(after.iter().copied()).collect()
        }
        Some(Content::Declarations(more)) => more.iter().copied().chain(names(Syntax::is_declaration)).collect(),
        Some(Content::Any) => names(Syntax::is_instruction).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_are_in_order() {
        assert!(ELEMENTS.windows(2).all(|w| w[0].name < w[1].name));
        assert!(find("value-of").is_some_and(|s| s.is_instruction() && !s.is_declaration()));
        assert!(find("foo").is_none());
    }

    #[test]
    fn attributes_are_parsed() {
        let attributes: Vec<_> = find("sort").unwrap().attributes().collect();
        assert!(attributes.iter().any(|a| a.name == "order" && a.template && a.kind == "ascending|descending"));
        let name = find("variable").unwrap().attributes().next().unwrap();
        assert!(name.required && !name.template && name.name == "name");
    }

    #[test]
    fn values() {
        assert!(permits("b", " yes ") && !permits("b", "maybe") && permits("new", "maybe"));
        assert!(permits("a|b", "b") && !permits("a|b", "a|b"));
    }
}
