# 0037 — A language server in the program

Status: accepted (2026-12-20)

## Context

Who writes stylesheets and rules wants to see errors while writing. Two things were missing: the compilers ended with the first error,
and their errors had only the line of an element. Besides, what is being written is most of the time not well-formed, so that the parser
of Nimloth has nothing to give for completion.

## Decision

- **A command, `nimloth lsp`**, and not a program or crate of its own: whoever has Nimloth has it. JSON and the protocol are written
  here, as everything else (ADR 0001); only the needed part of the protocol is there.
- **The compilers say what is wrong.** The server has no rules of its own. `StylesheetBuilder::check` and `SchemaBuilder::check` of
  Schematron go on after an error in an instruction, pattern or expression, and give all of them. A variable whose value is wrong is still
  declared, so that it does not cause others. Errors in the structure of the declarations still end the work.
- **`Origin::expression`** has the text of the expression and the place in it. The server looks for this text in the attributes of the
  elements in the line. So the node store needs no columns, which would cost memory in every document.
- **A second reader of XML, only for the editor** (`scan.rs`). It gives tags, attributes and their places for any text, and never fails. It
  decides nothing about correctness.
- **Words, not a parser, for expressions** (`scopes.rs`), as they are not complete most of the time either. One walk through the words knows
  strings, comments, elements and braces, and with them which variables are known at a place, whether there can be an expression at all, and where the
  declarations of a query end.
- **Whole texts, and one thread for the work.** Editors send the whole document at each change. After 200 ms without changes, the programs are
  checked that contain it. A stylesheet of common size takes a few milliseconds, the rules of EN 16931 about half a second.
- **Modules are checked as parts of what includes them.** The server looks for stylesheets, rules and schemas in the open folders once.
- **No network, no writing**, and a limit of steps for each check.

## Consequences

- `Origin` has a new field, which breaks programs that construct it.
- The errors are those that `nimloth xslt` and the others give, with the same codes.
- The extension for VS Code has its own small client instead of the usual package of npm.
- On WebAssembly there is no server, as it needs a thread for its input.
