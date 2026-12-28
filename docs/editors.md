# Nimloth in editors

`nimloth lsp` is a server for the Language Server Protocol, which most editors speak. While you write, it shows what is wrong in

- stylesheets (XSLT 3.0) with everything they include, all errors in expressions and templates at once,
- rules of Schematron, all errors in expressions at once,
- schemas (XML Schema 1.1),
- queries and modules of XQuery 3.1, with the first error,
- other XML documents: whether they are well-formed, and whether they are valid by the schemas and rules that they name with
  `xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation` or `<?xml-model?>`.

It also proposes elements, attributes, their values, variables, functions, templates, modes and types, goes to their definition, shows
signatures, and gives an outline. It proposes nothing for the elements of other XML documents.

Type errors that only count when an expression is evaluated are warnings, as are rules with the role `warning` or `info`.

## What it reads

The server reads the folders that are open in the editor, and what their files refer to. A module that another stylesheet includes is
checked as a part of it, so that variables from elsewhere are known; if several include it, one that is open in the editor comes first.
Packages of XSLT are found in the same folders. What you have changed but not saved counts for all documents.
DTDs and entities (`.dtd`, `.ent`, `.mod`) count for the documents that refer to them, and are not checked themselves.
Files of more than 4 MiB are not read for this: errors in such a module are shown in the document that includes it.

It never writes files and never uses the network: schemas that are only on the web have to be in a file.

## Settings

The program [`nimloth`](../crates/nimloth-cli/README.md) has to be installed.

### Visual Studio Code

The only editor for which the settings are tested. The extension is in [editors/vscode](../editors/vscode/README.md), with the way to install it.

### Neovim (0.11 or later)

This and the settings for Helix follow the documentation of the editors; they are not tested.

```lua
vim.filetype.add({ extension = { sch = "xml", xq = "xquery", xqm = "xquery" } })
vim.lsp.config("nimloth", {
  cmd = { "nimloth", "lsp" },
  filetypes = { "xml", "xslt", "xsd", "xquery" },
  root_markers = { ".git" },
})
vim.lsp.enable("nimloth")
```

### Helix

In `languages.toml`:

```toml
[language-server.nimloth]
command = "nimloth"
args = ["lsp"]

[[language]]
name = "xml"
language-servers = ["nimloth"]
```

Helix has its own list of files that are XML. Add others, such as `.sch`, with `file-types`.

### Others

Every editor that can start a language server for a kind of file needs only the command `nimloth lsp`, which speaks over standard input
and output. The kind of a document is found by its outermost element or, for queries, by the end of the file name, not by the language
that the editor gives.

## What it does not do

- Find all uses of a name, or rename it.
- Show more than one error of a query, or of a schema besides names that are not defined.
- Show more than the first error in the structure of a stylesheet or of rules, such as an unknown declaration or two templates with
  the same name. Errors in expressions are shown when it is gone.
- Format documents.

Why it is made like this: [ADR 0037](decisions/0037-language-server.md).
