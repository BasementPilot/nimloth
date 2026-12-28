# nimloth-cli

The program `nimloth`: XPath 3.1, XSLT 3.0, XQuery 3.1 and the validation of XML documents on the command line. It is a
single file without dependencies.

```sh
nimloth xpath "//book[@price > 20]/title" books.xml
nimloth xslt books.xsl books.xml
nimloth xquery books.xq books.xml
nimloth validate --schema books.xsd books.xml
nimloth validate --schematron rules.sch books.xml
nimloth xslt --profile books.xsl books.xml
nimloth help xslt
```

`nimloth lsp` is a language server: it shows errors in editors while you write
([how to set it up](https://github.com/BasementPilot/nimloth/blob/main/docs/editors.md)).

Exit codes: 0 success, 1 error in an expression, query or stylesheet, or a document that `validate` finds not valid, 2 usage error,
3 input error, such as a document that is malformed or not valid for `--schema` of the other commands.

The program is meant for expressions, queries and stylesheets that you trust: they can read files and the environment.
It is a part of [Nimloth](https://github.com/BasementPilot/nimloth); for programs of your own use the crate
[`nimloth`](https://crates.io/crates/nimloth).

## License

MIT or Apache-2.0, at your option.
