//! Identity constraints (XSD 1.1 Part 1 §3.11).

use pegnix_xdm::chars::{is_ncname_char, is_ncname_start_char, is_xml_whitespace};
use pegnix_xdm::node::Axis;
use pegnix_xdm::{Node, NodeKind, QName, WorkBudget};

use crate::model::ConstraintId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstraintKind {
    Unique,
    Key,
    Keyref(ConstraintId),
}

pub(crate) struct Constraint {
    pub name: QName,
    pub kind: ConstraintKind,
    pub selector: Vec<Path>,
    pub fields: Vec<Vec<Path>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NameTest {
    Any,
    Namespace(String),
    Name(QName),
}

impl NameTest {
    fn matches(&self, name: &QName) -> bool {
        match self {
            NameTest::Any => true,
            NameTest::Namespace(uri) => name.namespace() == Some(uri),
            NameTest::Name(n) => n == name,
        }
    }
}

/// One alternative of a selector or field: `.//a/b/@c`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path {
    descendants: bool,
    /// Child steps (`.` steps are dropped).
    steps: Vec<NameTest>,
    attribute: Option<NameTest>,
}

#[derive(Debug, PartialEq)]
enum Token {
    Slash,
    DoubleSlash,
    Dot,
    Bar,
    Attribute,
    Name(Option<String>, String),
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let name_at = |i: &mut usize| -> Option<String> {
        if chars.get(*i) == Some(&'*') {
            *i += 1;
            return Some("*".to_owned());
        }
        let start = *i;
        if !chars.get(start).copied().is_some_and(is_ncname_start_char) {
            return None;
        }
        while chars.get(*i).copied().is_some_and(is_ncname_char) {
            *i += 1;
        }
        Some(chars[start..*i].iter().collect())
    };
    while let Some(&c) = chars.get(i) {
        match c {
            c if is_xml_whitespace(c) => i += 1,
            '/' if chars.get(i + 1) == Some(&'/') => {
                out.push(Token::DoubleSlash);
                i += 2;
            }
            '/' => {
                out.push(Token::Slash);
                i += 1;
            }
            '.' => {
                out.push(Token::Dot);
                i += 1;
            }
            '|' => {
                out.push(Token::Bar);
                i += 1;
            }
            '@' => {
                out.push(Token::Attribute);
                i += 1;
            }
            _ => {
                let first = name_at(&mut i).ok_or_else(|| format!("unexpected '{c}'"))?;
                let after_space = chars[i..].iter().position(|c| !is_xml_whitespace(*c)).map_or(chars.len(), |p| i + p);
                if chars.get(after_space) == Some(&':') && chars.get(after_space + 1) == Some(&':') {
                    i = after_space + 2;
                    match first.as_str() {
                        "child" => {}
                        "attribute" => out.push(Token::Attribute),
                        other => return Err(format!("the axis '{other}' is not allowed")),
                    }
                } else if chars.get(i) == Some(&':') && first != "*" {
                    i += 1;
                    let local = name_at(&mut i).ok_or("expected a name after ':'")?;
                    out.push(Token::Name(Some(first), local));
                } else {
                    out.push(Token::Name(None, first));
                }
            }
        }
    }
    Ok(out)
}

/// Parses the restricted XPath of a selector or field (§3.11.6.2,
/// §3.11.6.3). `resolve` maps prefixes, `default` is the namespace of
/// unprefixed element names.
pub(crate) fn parse(
    text: &str,
    field: bool,
    resolve: &dyn Fn(&str) -> Option<String>,
    default: Option<&str>,
) -> Result<Vec<Path>, String> {
    let tokens = tokenize(text)?;
    let test = |prefix: &Option<String>, local: &str, attribute: bool| -> Result<NameTest, String> {
        let namespace = match prefix {
            Some(p) => Some(resolve(p).ok_or_else(|| format!("undeclared namespace prefix '{p}'"))?),
            None if attribute => None,
            None => default.map(str::to_owned),
        };
        Ok(match (local, prefix, namespace) {
            ("*", None, _) => NameTest::Any,
            ("*", Some(_), uri) => NameTest::Namespace(uri.unwrap_or_default()),
            (local, _, uri) => NameTest::Name(QName::new(uri.as_deref(), local)),
        })
    };
    let mut paths = Vec::new();
    for branch in tokens.split(|t| *t == Token::Bar) {
        let mut path = Path { descendants: false, steps: Vec::new(), attribute: None };
        let mut rest = branch;
        if let [Token::Dot, Token::DoubleSlash, tail @ ..] = rest {
            path.descendants = true;
            rest = tail;
        }
        loop {
            match rest {
                [Token::Dot, tail @ ..] => rest = tail,
                [Token::Name(prefix, local), tail @ ..] => {
                    path.steps.push(test(prefix, local, false)?);
                    rest = tail;
                }
                [Token::Attribute, Token::Name(prefix, local)] if field => {
                    path.attribute = Some(test(prefix, local, true)?);
                    rest = &[];
                }
                _ => return Err("expected a step".to_owned()),
            }
            match rest {
                [] => break,
                [Token::Slash, tail @ ..] => rest = tail,
                _ => return Err("expected '/'".to_owned()),
            }
        }
        paths.push(path);
    }
    Ok(paths)
}

/// The nodes `paths` select from `context`, in document order.
pub(crate) fn select(paths: &[Path], context: &Node, budget: &WorkBudget) -> pegnix_xdm::Result<Vec<Node>> {
    let mut out: Vec<Node> = Vec::new();
    let elements = |n: &Node| n.kind() == NodeKind::Element;
    for path in paths {
        budget.spend(1)?;
        let mut current = vec![context.clone()];
        if path.descendants {
            for node in context.axis(Axis::Descendant) {
                budget.spend(1)?;
                if elements(&node) {
                    current.push(node);
                }
            }
        }
        for step in &path.steps {
            let mut next = Vec::new();
            for child in current.iter().flat_map(Node::children) {
                budget.spend(1)?;
                if elements(&child) && child.name().is_some_and(|name| step.matches(name)) {
                    next.push(child);
                }
            }
            current = next;
        }
        match &path.attribute {
            None => out.extend(current),
            Some(test) => {
                for attribute in current.iter().flat_map(Node::attributes) {
                    budget.spend(1)?;
                    if attribute.name().is_some_and(|name| test.matches(name)) {
                        out.push(attribute);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str, field: bool) -> Result<Vec<Path>, String> {
        parse(text, field, &|prefix| (prefix == "a").then(|| "urn:a".to_owned()), None)
    }

    #[test]
    fn syntax() {
        assert_eq!(p(".//a:x / y | .", false).unwrap().len(), 2);
        assert!(p("child::x/child::a:*", false).unwrap()[0].steps.len() == 2);
        assert!(p("x/@y", true).unwrap()[0].attribute.is_some());
        assert!(p("attribute::y", true).unwrap()[0].attribute.is_some());
        for bad in ["", "x/", "/x", "x//y", "x/@y", "b:x", "x[1]", "..", "parent::x", "x|", "x y"] {
            assert!(p(bad, false).is_err(), "{bad}");
        }
        for bad in ["@x/y", "@", "@x | "] {
            assert!(p(bad, true).is_err(), "{bad}");
        }
    }
}
