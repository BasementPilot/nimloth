// Connects VS Code with `nimloth lsp`, without other packages: the part of the Language Server Protocol that it needs
// is small.
"use strict";

const { spawn } = require("node:child_process");
const vscode = require("vscode");

const LANGUAGES = ["xml", "xsl", "xquery"];
const WATCHED = "**/*.{xml,xsl,xslt,sch,xsd,xq,xqy,xql,xqm,xquery,dtd,ent,mod}";
/** The server starts again after a failure, but not more often than this within a minute. */
const MAX_STARTS = 4;

/** Speaks with one process of the server. */
class Server {
  constructor(path, { onDiagnostics, onEnd, log }) {
    this.pending = new Map();
    this.next = 1;
    this.buffer = Buffer.alloc(0);
    this.onDiagnostics = onDiagnostics;
    this.hasEnded = false;
    const end = (reason) => {
      if (this.hasEnded) return;
      this.hasEnded = true;
      for (const { resolve } of this.pending.values()) resolve(null);
      this.pending.clear();
      onEnd(reason);
    };
    this.process = spawn(path, ["lsp"], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.process.on("error", (error) => end(error));
    this.process.on("exit", (code, signal) => end(new Error(`it ended with ${signal ?? code}`)));
    this.process.stdin.on("error", () => {});
    this.process.stderr.on("data", (data) => log(String(data)));
    this.process.stdout.on("data", (data) => this.receive(data));
  }

  write(message) {
    if (this.hasEnded) return;
    const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
    this.process.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
    this.process.stdin.write(body);
  }

  notify(method, params) {
    this.write({ method, params });
  }

  /** The result, or `null` if there is none. */
  request(method, params) {
    if (this.hasEnded) return Promise.resolve(null);
    const id = this.next++;
    return new Promise((resolve) => {
      this.pending.set(id, { resolve });
      this.write({ id, method, params });
    });
  }

  receive(data) {
    this.buffer = Buffer.concat([this.buffer, data]);
    for (;;) {
      const end = this.buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      const length = Number(/content-length: *(\d+)/i.exec(this.buffer.toString("latin1", 0, end))?.[1]);
      const start = end + 4;
      if (this.buffer.length < start + length) return;
      const message = JSON.parse(this.buffer.toString("utf8", start, start + length));
      this.buffer = this.buffer.subarray(start + length);
      if (message.method === "textDocument/publishDiagnostics") {
        this.onDiagnostics(message.params);
      } else if (message.id !== undefined && this.pending.has(message.id)) {
        const { resolve } = this.pending.get(message.id);
        this.pending.delete(message.id);
        resolve(message.result ?? null);
      }
    }
  }

  async stop() {
    const ended = this.hasEnded || new Promise((resolve) => this.process.once("exit", resolve));
    await Promise.race([this.request("shutdown", null), new Promise((resolve) => setTimeout(resolve, 1000))]);
    this.notify("exit", null);
    await Promise.race([ended, new Promise((resolve) => setTimeout(resolve, 1000))]);
    if (!this.hasEnded) this.process.kill();
  }
}

const toPosition = (p) => new vscode.Position(p.line, p.character);
const toRange = (r) => new vscode.Range(toPosition(r.start), toPosition(r.end));
const fromPosition = (p) => ({ line: p.line, character: p.character });
const at = (document, position) => ({
  textDocument: { uri: document.uri.toString() },
  position: fromPosition(position),
});

function toSymbol(symbol) {
  // The protocol counts the kinds from 1.
  const result = new vscode.DocumentSymbol(
    symbol.name, "", symbol.kind - 1, toRange(symbol.range), toRange(symbol.selectionRange),
  );
  result.children = symbol.children.map(toSymbol);
  return result;
}

function toCompletion(proposal) {
  const item = new vscode.CompletionItem(proposal.label, proposal.kind - 1);
  const { newText, range } = proposal.textEdit;
  item.insertText = proposal.insertTextFormat === 2 ? new vscode.SnippetString(newText) : newText;
  item.range = toRange(range);
  item.filterText = proposal.filterText;
  item.detail = proposal.detail;
  return item;
}

class Client {
  constructor(context) {
    this.diagnostics = vscode.languages.createDiagnosticCollection("nimloth");
    this.output = vscode.window.createOutputChannel("Nimloth");
    this.server = null;
    this.starts = [];
    this.isOver = false;
    this.restarting = Promise.resolve();
    context.subscriptions.push(this.diagnostics, this.output);
  }

  isKnown(document) {
    return LANGUAGES.includes(document.languageId) && ["file", "untitled"].includes(document.uri.scheme);
  }

  async start() {
    if (this.isOver) return;
    const path = vscode.workspace.getConfiguration("nimloth").get("path") || "nimloth";
    const now = Date.now();
    this.starts = [...this.starts.filter((time) => now - time < 60_000), now];
    const server = new Server(path, {
      log: (text) => this.output.append(text),
      onDiagnostics: ({ uri, diagnostics }) => {
        if (this.server === server) this.show(uri, diagnostics);
      },
      onEnd: (reason) => {
        if (this.server !== server) return;
        this.server = null;
        this.diagnostics.clear();
        this.failed(path, reason);
      },
    });
    this.server = server;
    const folders = vscode.workspace.workspaceFolders ?? [];
    await server.request("initialize", {
      processId: process.pid,
      clientInfo: { name: "Visual Studio Code", version: vscode.version },
      rootUri: folders[0]?.uri.toString() ?? null,
      workspaceFolders: folders.map((folder) => ({ uri: folder.uri.toString(), name: folder.name })),
      capabilities: { textDocument: { completion: { completionItem: { snippetSupport: true } } } },
    });
    if (this.server !== server) return;
    server.notify("initialized", {});
    vscode.workspace.textDocuments.forEach((document) => this.open(document));
  }

  async failed(path, reason) {
    this.output.appendLine(`${path}: ${reason.message}`);
    if (reason.code !== "ENOENT" && this.starts.length < MAX_STARTS) {
      await this.start();
      return;
    }
    const message =
      reason.code === "ENOENT"
        ? `The program '${path}' was not found. Install Nimloth, or set where it is.`
        : `The language server of Nimloth does not run: ${reason.message}`;
    const choice = await vscode.window.showErrorMessage(message, "Open settings");
    if (choice) await vscode.commands.executeCommand("workbench.action.openSettings", "nimloth.path");
  }

  /**
   * One after the other: a restart in the middle of another one would leave a server behind. None waits for the answer
   * of the server before, which may never come.
   */
  restart() {
    const next = async () => {
      if (this.isOver) return;
      this.starts = [];
      await this.stop();
      return { started: this.start() };
    };
    this.restarting = this.restarting.then(next, next);
    return this.restarting.then((restart) => restart?.started);
  }

  /** Stops the server for good. */
  async end() {
    this.isOver = true;
    await this.stop();
  }

  async stop() {
    const server = this.server;
    this.server = null;
    this.diagnostics.clear();
    await server?.stop();
  }

  show(uri, list) {
    const found = list.map((problem) => {
      const result = new vscode.Diagnostic(toRange(problem.range), problem.message, problem.severity - 1);
      result.source = problem.source;
      result.code = problem.code;
      return result;
    });
    this.diagnostics.set(vscode.Uri.parse(uri), found);
  }

  open(document) {
    if (!this.isKnown(document)) return;
    const { languageId, version } = document;
    const textDocument = { uri: document.uri.toString(), languageId, version, text: document.getText() };
    this.server?.notify("textDocument/didOpen", { textDocument });
  }

  change({ document, contentChanges }) {
    if (!this.isKnown(document) || contentChanges.length === 0) return;
    this.server?.notify("textDocument/didChange", {
      textDocument: { uri: document.uri.toString(), version: document.version },
      contentChanges: [{ text: document.getText() }],
    });
  }

  close(document) {
    if (!this.isKnown(document)) return;
    this.server?.notify("textDocument/didClose", { textDocument: { uri: document.uri.toString() } });
  }

  /** The answer to a request about a document, if it is still the same then. */
  async ask(method, params, token) {
    const result = await this.server?.request(method, params);
    return token.isCancellationRequested ? null : result;
  }

  register(context) {
    const { workspace, languages } = vscode;
    const files = LANGUAGES.flatMap((language) =>
      ["file", "untitled"].map((scheme) => ({ language, scheme })));
    const watcher = workspace.createFileSystemWatcher(WATCHED);
    let changed = [];
    const touched = (type) => (uri) => {
      // Many files can change at once.
      if (changed.length === 0) {
        setTimeout(() => {
          this.server?.notify("workspace/didChangeWatchedFiles", { changes: changed });
          changed = [];
        }, 100);
      }
      changed.push({ uri: uri.toString(), type });
    };
    context.subscriptions.push(
      workspace.onDidOpenTextDocument((document) => this.open(document)),
      workspace.onDidChangeTextDocument((event) => this.change(event)),
      workspace.onDidCloseTextDocument((document) => this.close(document)),
      workspace.onDidChangeWorkspaceFolders(() => this.restart()),
      workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration("nimloth.path")) this.restart();
      }),
      watcher, watcher.onDidCreate(touched(1)), watcher.onDidChange(touched(2)), watcher.onDidDelete(touched(3)),
      vscode.commands.registerCommand("nimloth.restart", () => this.restart()),
      languages.registerDefinitionProvider(files, {
        provideDefinition: async (document, position, token) => {
          const found = await this.ask("textDocument/definition", at(document, position), token);
          return found?.map(({ uri, range }) => new vscode.Location(vscode.Uri.parse(uri), toRange(range)));
        },
      }),
      languages.registerHoverProvider(files, {
        provideHover: async (document, position, token) => {
          const found = await this.ask("textDocument/hover", at(document, position), token);
          return found && new vscode.Hover(new vscode.MarkdownString(found.contents.value), toRange(found.range));
        },
      }),
      languages.registerDocumentSymbolProvider(files, {
        provideDocumentSymbols: async (document, token) => {
          const params = { textDocument: { uri: document.uri.toString() } };
          return (await this.ask("textDocument/documentSymbol", params, token))?.map(toSymbol);
        },
      }),
      languages.registerCompletionItemProvider(files, {
        provideCompletionItems: async (document, position, token) =>
          (await this.ask("textDocument/completion", at(document, position), token))?.map(toCompletion),
      }, "<", "/", "$", '"', "'", ":", "{", " "),
    );
  }
}

let client = null;

exports.activate = async (context) => {
  client = new Client(context);
  client.register(context);
  await client.restart();
};

exports.deactivate = () => client?.end();
