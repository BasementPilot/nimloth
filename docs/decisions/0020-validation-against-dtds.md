# 0020 — Validation against DTDs while parsing

Status: accepted

## Context

XML 1.0 defines validity constraints besides well-formedness, and XML 1.1 and
Namespaces in XML build on them. Many of them are about the text of the document
and not about its content: where parameter entities start and end, whether a
character was written as a reference, which attributes had a default value. A
tree does not have that any more, so a validator for trees, like the one for
XML Schema, could not check them.

## Decision

- The parser checks the constraints itself (`parser/validity.rs`), but only when
  asked: `nimloth_xml::validate_document`, `Document::validate_dtd` and
  `nimloth validate --dtd`. Other parsing only notes what a DTD declares.
- Violations are no errors of the parser. They are collected up to a number
  that the caller chooses, with the name of the constraint in the specification
  and a place. Errors are for what is not well-formed or cannot be checked.
- Validating processors read the whole DTD and all entities (§5.1). What the
  resolver does not provide raises `nmlt:NMLT0002`, also where parsing without
  validation goes on.
- A reference to an undeclared entity, where that is only a validity error, is
  a violation and leaves no text.
- A document without document type declaration is not valid (§2.8). That is the
  only violation then.
- Content models become automata that are made deterministic while they are used,
  with a limit for the states that are kept. Matching takes steps from the
  `WorkBudget`, so that no model takes exponential time or space.
- After the first problem in the content of an element its other content says
  nothing more, as it would mostly be consequences.
- The processor is also namespace-validating: no colons in values of the types
  ID, IDREF(S), ENTITY(IES) and NOTATION (Namespaces in XML §7).

## Consequences

- Trees cannot be validated against a DTD, only text.
- Content models that are not deterministic (§3.2.1) work and are not reported.
  The specification calls them an error, which a processor may ignore, and no
  validity constraint.
- The same holds for what the specification only recommends, such as warnings
  about several declarations of one attribute.
