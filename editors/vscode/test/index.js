// Runs in VS Code (see README.md): what one sees in the editor.
"use strict";

const assert = require("node:assert");
const path = require("node:path");
const vscode = require("vscode");

async function until(what, test) {
  for (let i = 0; i < 300; i++) {
    const found = await test();
    if (found) return found;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`timeout: ${what}`);
}

const HEAD = '<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">\n';

async function write(document, text) {
  const edit = new vscode.WorkspaceEdit();
  edit.replace(document.uri, new vscode.Range(0, 0, document.lineCount, 0), text);
  assert.ok(await vscode.workspace.applyEdit(edit));
}

const shown = (document) =>
  vscode.languages.getDiagnostics(document.uri).map((d) => `${document.getText(d.range)}: ${d.message}`);

exports.run = async () => {
  const settings = vscode.workspace.getConfiguration("nimloth");
  await settings.update("path", process.env.NIMLOTH, vscode.ConfigurationTarget.Global);
  const document = await vscode.workspace.openTextDocument({
    language: "xsl",
    content: `${HEAD}<xsl:variable name="a" select="$b + 1"/></xsl:stylesheet>`,
  });
  await vscode.window.showTextDocument(document);
  const found = await until("errors", () => shown(document).length && shown(document));
  assert.deepStrictEqual(found, ["$b: variable $b is not declared"]);

  const text = `${HEAD}<xsl:variable name="a" select="count(1)"/>\n<xsl:variable name="b" select="$a"/></xsl:stylesheet>`;
  await write(document, text);
  await until("no errors", () => shown(document).length === 0);
  const place = new vscode.Position(2, 32);
  const [definition] = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", document.uri, place);
  assert.deepStrictEqual([definition.range.start.line, document.getText(definition.range)], [1, "a"]);
  const [hover] = await vscode.commands.executeCommand("vscode.executeHoverProvider", document.uri, place);
  assert.match(hover.contents[0].value, /\$a := count\(1\)/);
  const symbols = await vscode.commands.executeCommand("vscode.executeDocumentSymbolProvider", document.uri);
  assert.deepStrictEqual(symbols.map((s) => [s.name, s.kind]), [["$a", vscode.SymbolKind.Variable], ["$b", vscode.SymbolKind.Variable]]);
  const { items } = await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", document.uri, place, "$");
  assert.deepStrictEqual(items.filter((i) => i.label === "$a").length, 1);

  const file = vscode.Uri.file(path.join(__dirname, "rules.sch"));
  const rules = await vscode.workspace.openTextDocument(file);
  assert.strictEqual(rules.languageId, "xml");
  const wrong = await until("errors in rules", () => shown(rules).length && shown(rules));
  assert.deepStrictEqual(wrong, ["$limit: variable $limit is not declared"]);
  console.log("the extension works");
};
