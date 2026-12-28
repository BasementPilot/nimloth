//! Checks of elements against their syntax (§3.6, appendix B).

use nimloth_xdm::Result;

use crate::syntax::{Content, STANDARD, find, permits};
use crate::tree::{Child, Elem, XSL};

/// Checks the attributes of an element of XSLT.
pub(crate) fn check_attributes(elem: &Elem) -> Result<()> {
    let Some(name) = elem.xsl() else { return Ok(()) };
    let forwards = elem.scope.is_forwards();
    let Some(syntax) = find(name) else {
        return if forwards { Ok(()) } else { Err(elem.error("XTSE0010", "there is no such element in XSLT")) };
    };
    for attribute in syntax.attributes().filter(|a| a.required) {
        if elem.attr(attribute.name).is_none() {
            return Err(elem.error("XTSE0010", format!("the attribute '{}' is missing", attribute.name)));
        }
    }
    for (name, value) in &elem.attributes {
        if name.namespace() == Some(XSL) {
            // §3.10: what this version does not know is ignored.
            if forwards {
                continue;
            }
            let message = format!("the attribute '{}' is not permitted here", name.lexical());
            return Err(elem.error("XTSE0090", message));
        }
        if name.namespace().is_some() || STANDARD.contains(&name.local_name()) {
            continue;
        }
        match syntax.attributes().find(|a| a.name == name.local_name()) {
            Some(attribute) => {
                let dynamic = attribute.template && !crate::avt::is_fixed(value);
                if !dynamic && !permits(attribute.kind, value) {
                    let message = format!("'{value}' is not permitted as the value of '{}'", attribute.name);
                    let code = match (elem.xsl(), attribute.name) {
                        (Some("template"), "priority") => "XTSE0530",
                        (_, "type") => "XTSE1520",
                        _ => "XTSE0020",
                    };
                    return Err(elem.error(code, message));
                }
            }
            None if forwards => {}
            None => {
                return Err(elem.error("XTSE0090", format!("there is no attribute '{}'", name.local_name())));
            }
        }
    }
    Ok(())
}

/// Checks the attributes and the kinds of children of an element of XSLT.
pub(super) fn check(elem: &Elem) -> Result<()> {
    check_attributes(elem)?;
    let Some(syntax) = elem.xsl().and_then(find) else { return Ok(()) };
    let forwards = elem.scope.is_forwards();
    let wrong = |child: &Elem| {
        let code = match child.xsl() {
            Some("include") => "XTSE0170",
            Some("import") => "XTSE0190",
            _ => "XTSE0010",
        };
        Err(elem.error(code, format!("{} is not permitted here", child.describe())))
    };
    match syntax.content {
        Content::Any => {}
        Content::Empty => {
            if !elem.children.is_empty() {
                return Err(elem.error("XTSE0260", "must be empty"));
            }
        }
        Content::Text => {
            if elem.elements().next().is_some() {
                return Err(elem.error("XTSE0010", "only text is permitted here"));
            }
        }
        Content::Only(names) => {
            for child in &elem.children {
                match child {
                    Child::Text(_) => return Err(elem.error("XTSE0010", "text is not permitted here")),
                    Child::Elem(child) => match child.xsl() {
                        Some(name) if names.contains(&name) => {}
                        Some(name) if forwards && find(name).is_none() => {}
                        _ => return wrong(child),
                    },
                }
            }
        }
        Content::Constructor(first, last) => {
            let mut leading = true;
            let mut ended = false;
            for child in &elem.children {
                let name = match child {
                    Child::Elem(child) => child.xsl().unwrap_or_default(),
                    Child::Text(_) => "",
                };
                if leading && first.contains(&name) {
                    continue;
                }
                leading = false;
                if last.contains(&name) {
                    ended = true;
                    continue;
                }
                match child {
                    _ if ended => {
                        return Err(elem.error("XTSE0010", "there is content after the last element permitted"));
                    }
                    Child::Elem(child) if !name.is_empty() => {
                        let known = find(name);
                        // It counts as unknown if a later version could permit it here (§3.10).
                        let has_fallback = || child.scope.is_forwards() && child.elements().any(|c| c.is("fallback"));
                        if !known.is_none_or(|s| s.is_instruction()) && !has_fallback() {
                            return wrong(child);
                        }
                    }
                    _ => {}
                }
            }
        }
        Content::Declarations(_) => {}
    }
    Ok(())
}
