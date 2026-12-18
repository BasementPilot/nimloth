# Security policy

## Supported versions

Fixes are made for the newest version. Nimloth is in early development, and there are no releases with longer support.

## Reporting a vulnerability

Please do not open a public issue. Report it on GitHub: open the tab **Security** of the repository and choose
**Report a vulnerability**. Only the maintainer sees the report.

Please include the document, expression, stylesheet, query or schema, the options, the version or commit, and what
happened.

## What counts

Nimloth is made for input that others control. These are vulnerabilities:

- a panic, a stack overflow or unbounded memory within the documented limits,
- work that goes on although the step limit is exceeded or the token is cancelled,
- files, network or environment variables that are read although the host did not allow it,
- a wrong result of a validation that makes an invalid document valid.

These are not, as [docs/security.md](docs/security.md) explains: work that takes long without a step limit, and what
expressions do with files after the host allowed file access. The command line program is meant for expressions, queries and
stylesheets that you trust.
