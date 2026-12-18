# 0026 — The host chooses the version of XML for expressions

Status: accepted

## Context

XPath 3.1, XQuery 3.1 and F&O 3.1 leave it to the implementation whether strings have the
characters of XML 1.0 or those of XML 1.1, which adds the controls from U+0001 on. XQuery
also ties two rules of its text to the version: which line ends are normalized (§A.2.3), and
whether `xmlns:p=""` undeclares a prefix (§3.9.1.2). Documents say themselves which version
they follow; expressions cannot.

## Decision

`nimloth_xdm::XmlVersion` is a part of the static context. XML 1.0 is the default, since
results with controls cannot be written as XML 1.0, and most programs that read them reject
XML 1.1. `XPathBuilder`, `QueryBuilder` and `StylesheetBuilder` have the method
`xml_version`, the command line tool has `--xml-version`, and JavaScript has `xmlVersion`.

- The version counts where strings come into being: literals, character references, the
  text of constructors, `fn:codepoints-to-string`, the JSON functions and
  `fn:unparsed-text`. Values from documents and from the host are not checked again.
- Functions take it from the expression that they are in, also if others call them
  (`FunctionContext::xml_version`).
- `fn:transform` and `fn:load-xquery-module` use XML 1.1 if the expression that calls
  them does, or if the host chose it for them.
- The version of the output is another matter: `output:version`. Only for queries the
  default follows the choice, because a query that asks for XML 1.1 could otherwise not
  write what it makes. For `fn:serialize` and XSLT it stays 1.0.

## Consequences

- The text of an XPath expression is taken as it is in both versions: normalizing line
  ends there is up to the language around it (XPath §A.2.3).
- Schemas know no version. Assertions and `xs:string` accept what is in the document.
- All QT3 tests that need XML 1.1 pass; the runner chooses it for those that do not
  apply to XML 1.0.
