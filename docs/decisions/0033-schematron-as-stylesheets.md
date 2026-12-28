# 0033 — A schema of Schematron becomes stylesheets

Status: accepted (2026-12-19)

## Context

ISO Schematron (ISO/IEC 19757-3) states rules about documents in XPath: in the context of a pattern of XSLT, a
test has to be true. Rules for electronic invoices and other business documents are published in it. The usual
implementation is a chain of stylesheets that translate a schema into a stylesheet, which then writes a report in SVRL.

Rules look like expressions with a little around them, but real schemas also have `xsl:function` and `xsl:key` among the
patterns, contexts with everything that patterns of XSLT can have, and variables with trees as values.

## Decision

- **The crate `nimloth-schematron` makes one stylesheet per pattern, as a tree in memory,** and `nimloth-xslt` compiles and runs
  it. There is no text in between, and no second implementation of patterns, variables or functions.
- **The model comes first** (`model.rs`): inclusions, abstract patterns and rules, phases and references are resolved, and mistakes
  found there, before there is a stylesheet. Parameters of abstract patterns are replaced as text, in one pass and only
  as whole names, as `$a` must not change `$ab`.
- **A pattern is a mode.** Its rules are templates with descending priority, so that the first one that matches a node counts. In a
  `group`, every rule has a mode of its own. A template applies them to all nodes and attributes in document order.
- **Results are arrays, not a report.** A template yields a number, the node, and the parts of a message that depend on it. The number
  leads to what the schema says, such as the test and the ID, so that nothing of it is copied for each finding. Nodes stay those of the
  document: `Finding::node` is the node itself. SVRL is made from that on request.
- **Names of our own are in a namespace of our own**, so that schemas cannot see or hide them. Expressions know only
  the prefixes of `ns`, as the standard says, and not those of the document with the schema.
- **Errors are at the place in the schema.** The elements of the stylesheets have the line and the base URI of what they stand for, and an
  attribute with the document if that was included.
- **Conditions of phases are one more stylesheet.** It has the variables of the schema and yields the first phase, in the order of the schema, whose
  `when` holds for the document node. No such phase is an error, since a report without rules would look like a valid document.
  The text of the standard was not at hand for this. It follows what the implementation XQS describes.
- **Variables of the schema, the phase and the pattern are global.** An inner one can hide an outer one. Declarations in a stylesheet
  cannot, so the hidden ones get names of their own there, and an attribute in our namespace says which variables the names in an
  expression mean.
- **The binding decides the version of XPath** through the attribute `version`: without a binding, or with `xslt`, expressions
  have the rules for XPath 1.0.

## Alternatives

- **Evaluating rules with the XPath engine alone.** Smaller, but then `xsl:function`, `xsl:key` and content in `let` are missing, and
  contexts would need patterns, which belong to `nimloth-xslt`.
- **One stylesheet for all patterns.** A variable of a pattern would need another name in the expressions of users.
  The price of several is that what schemas declare globally is computed once per pattern.

## Consequences

- Limits, cancellation, resources and indexes of XSLT count for rules as well. The steps are shared by all patterns.
- Documents are validated as a whole, not while they are read.
- `tools/fuzz/src/schematron.rs` compares the findings with a simple implementation that evaluates each rule for each node with XPath.
