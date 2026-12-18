# 0013 — Schemas behind a trait in the data model

Status: accepted (milestone 9)

## Context

Typed trees and user-defined types affect the data model, the function
library and XPath. XML Schema itself needs XPath (assertions, type
alternatives, identity constraints), so the crate that implements it must sit
above `nimloth-xpath`, and the lower crates cannot refer to it.

## Decision

`nimloth-xdm` defines what the others need to know: `SchemaType` (name, base,
variety, and a `SimpleType` object that parses text), the type
annotation of nodes, and the trait `SchemaComponents` that finds types and
declarations by name. `nimloth-xsd` implements them; the static context of an
expression holds an optional `Arc<dyn SchemaComponents>`.

Validation returns a new, typed document and never changes the original.
Documents are not validated implicitly, and `xsi:schemaLocation` is ignored
unless the host calls `SchemaBuilder::located_by`.

Only XSD 1.1 is implemented. Schemas that are valid only under 1.0 rules are
rejected instead of being read in a compatibility mode.

Content models keep occurrence counters in the matching state instead of
unrolling them, so `maxOccurs="1000000"` costs nothing. The price is that
pathological nesting of bounds has many states; these are limited
(docs/security.md).

## Consequences

Expressions without a schema pay nothing. XSLT and XQuery can use the same
trait for `xsl:import-schema` and `import schema`.
