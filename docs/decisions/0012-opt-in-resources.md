# 0012 — External resources are opt-in

Status: accepted (milestone 6)

## Context

`fn:doc`, `fn:unparsed-text`, `fn:collection`, `fn:json-doc` and the
environment variable functions reach outside the expression. A library
embedded in a server must not read files or leak environment variables
because an expression asked for them.

## Decision

A `Resources` value (in `nimloth-functions`, re-exported by the facade) is
attached to the dynamic context (`Evaluation::resources`). By default it is
empty: every resource function reports the resource as unavailable
(`FODC0002`, `FOUT1170`), and no environment variables exist. Hosts opt in:

- `add_document`, `add_text`, `add_collection`, `add_uri_collection`
  register resources under absolute URIs;
- `allow_file_access(true)` lets `file:` URIs (and directory collections)
  be read;
- `set_environment_variables` / `expose_process_environment` make
  variables visible.

Documents loaded by `fn:doc` are cached per evaluation, so repeated calls
return the same node (F&O §14.6.1 stability). External entities in parsed
documents are a separate choice (ADR 0015).

## Consequences

Safe defaults for embedding; the CLI and the QT3 runner enable file access
explicitly.
