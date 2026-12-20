# Nimloth for Visual Studio Code

Errors and help for XSLT 3.0, Schematron, XML Schema 1.1, XQuery 3.1 and XML while you write. The work is done by the program
`nimloth`; the extension only connects it, and has no dependencies. [What it can do](../../docs/editors.md).

## Installation

The extension is not in the marketplace.

1. Install the program `nimloth`, version 0.4 or later.
2. Make the file for VS Code and install it. This needs Node.js 22.2 or later, and nothing else:

   ```sh
   node package.mjs
   code --install-extension nimloth-0.4.0.vsix
   ```

3. If `nimloth` is not in the `PATH`, set `nimloth.path` to the program.

The setting `nimloth.path` is only read from your own settings, never from those of a folder that you open: otherwise the folder could
choose which program runs.

## Tests

They run in a real VS Code with settings of its own, and need the path to the program in `NIMLOTH`:

```sh
cargo build --release -p nimloth-cli
NIMLOTH=/path/to/target/release/nimloth code --disable-extensions --user-data-dir /tmp/vsc/data \
  --extensions-dir /tmp/vsc/extensions --extensionDevelopmentPath=$PWD --extensionTestsPath=$PWD/test/index.js
```

On Windows start `Code.exe` itself instead of `code`, to see the result.
