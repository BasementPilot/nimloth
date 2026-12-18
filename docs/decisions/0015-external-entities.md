# 0015 — External entities through a resolver of the host

Status: accepted

## Context

XML documents can refer to external entities and DTDs. Loading them by
default is the cause of a well-known class of attacks (XXE). Not supporting
them at all makes documents that rely on them unusable.

## Decision

- The parser loads external entities only through a `ResourceResolver` in
  `ParseOptions`. There is none by default, and file access for documents or
  schemas does not imply one. `Resources::set_entity_resolver` provides it
  for `fn:doc`, `fn:collection` and `fn:parse-xml`.
- `FileResolver` reads files below one directory, following symbolic links
  only within it. It does not tell missing files from forbidden ones. Nothing
  in Nimloth accesses the network.
- The resolver gets the identifier resolved against the entity that contains
  the declaration. It can decline an entity, which then stays unread, or
  raise an error, which ends parsing.
- Where something stays unread, the rules of XML 1.0 §5.1 for non-validating
  processors apply: declarations after a reference to an unread parameter
  entity do not count unless the document is `standalone`. A reference to an
  entity that may be declared there raises `nmlt:NMLT0002`; Nimloth never
  drops it silently.
- Internal parameter entities need no resolver and are always supported.
- External text counts toward the same limits as internal entities.
- Elements and processing instructions at the top level of an external entity
  have its URI as base URI (XML Infoset). The data model stores these few in
  a list beside the nodes.

## Consequences

- A reference to an undeclared entity is only a validity error if there is an
  external subset or a parameter-entity reference, even if everything was
  read. There is no text to put in place, so it raises `nmlt:NMLT0002`.
  Hosts that rather have the rest of the document set
  `ParseOptions::skip_unknown_entities`: then such references and those to
  entities that were not loaded leave nothing, and `Document::skipped_entities`
  names them. The default stays, as nothing else would show that text is missing.
- A parameter entity may contain the end of a declaration or conditional
  section that starts outside of it, and the beginning of one that ends
  outside. These are validity errors only, so the reader of declarations keeps
  what is open across entities (`Markup` in `parser/dtd.rs`).
- With validation (ADR 0020) undeclared entities are violations instead, and
  everything must be read.
