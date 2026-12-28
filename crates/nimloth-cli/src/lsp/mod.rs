//! `nimloth lsp`: a server for editors with the Language Server Protocol (ADR 0037). It shows what is wrong in
//! stylesheets, rules, schemas, queries and documents while one writes them.

mod check;
mod complete;
mod json;
mod names;
mod project;
mod query;
mod scan;
mod scopes;
mod text;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::Status;
use check::{Checker, Problem};
use json::Json;
use names::Program;
use project::{Language, Project, Source, is_entity, normalized};

pub(crate) const HELP: &str = "\
Start a language server for editors, which speak with it over the standard input
and output (Language Server Protocol). It shows errors in stylesheets,
Schematron rules, schemas, queries and XML documents while you write them, and
helps with names.

USAGE:
    nimloth lsp

Editors start it themselves: see docs/editors.md for the settings. It reads
files in the folders that are open in the editor and what they refer to, writes
none, and never uses the network. Schemas of a document are those of
xsi:schemaLocation, xsi:noNamespaceSchemaLocation and <?xml-model?>.

OPTIONS:
        --stdio                 Has no effect; some editors give it
    -h, --help                  Print this help";

/// How long nobody writes before the documents are checked.
const PAUSE: Duration = Duration::from_millis(200);
/// The largest message.
const MAX_MESSAGE: usize = 256 << 20;

pub(crate) fn run(arguments: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> Status {
    for argument in arguments {
        match argument.as_str() {
            "--stdio" => {}
            "--help" | "-h" => {
                let _ = writeln!(stdout, "{HELP}");
                return Status::Success;
            }
            other => {
                let _ = writeln!(stderr, "nimloth: unknown option '{other}' for 'lsp'");
                return Status::Usage;
            }
        }
    }
    if !crate::HAS_THREADS {
        let _ = writeln!(stderr, "nimloth: 'lsp' needs threads, which this platform does not have");
        return Status::Usage;
    }
    let (sender, receiver) = mpsc::channel::<Result<Json, &str>>();
    // It ends with the input or the program.
    let reader = move || {
        let mut input = BufReader::new(std::io::stdin());
        while let Some(message) = read(&mut input).transpose() {
            // Where the next message begins is not known after an error.
            let is_last = message.is_err();
            if sender.send(message).is_err() || is_last {
                return;
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().spawn(reader) {
        let _ = writeln!(stderr, "nimloth: cannot start a thread: {error}");
        return Status::ExpressionError;
    }
    let mut server = Server { out: stdout, state: State::default() };
    loop {
        let message = match server.state.due() {
            Some(wait) => receiver.recv_timeout(wait),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let done = match message {
            Ok(Ok(message)) => server.handle(&message),
            Ok(Err(error)) => {
                let _ = writeln!(stderr, "nimloth: {error}");
                Ok(Some(Status::Input))
            }
            Err(RecvTimeoutError::Timeout) => server.check().map(|()| None),
            Err(RecvTimeoutError::Disconnected) => Ok(Some(Status::Success)),
        };
        match done {
            Ok(None) => {}
            Ok(Some(status)) => return status,
            // Nobody reads the answers any more.
            Err(_) => return Status::Input,
        }
    }
}

/// Reads a message, or `None` at the end of the input. What is not JSON is `Null`.
fn read(input: &mut impl BufRead) -> Result<Option<Json>, &'static str> {
    let mut length = None;
    let mut is_first = true;
    loop {
        let mut line = String::new();
        // A header is short.
        match input.take(8192).read_line(&mut line) {
            Ok(0) if is_first => return Ok(None),
            Ok(0) => return Err("the input ends within the header of a message"),
            Ok(_) => is_first = false,
            Err(_) => return Err("the header of a message cannot be read"),
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(length) = length else { return Err("a message has no Content-Length") };
    if length > MAX_MESSAGE {
        return Err("a message is too long");
    }
    let mut bytes = Vec::new();
    let read = input.take(u64::try_from(length).unwrap_or(u64::MAX)).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() < length {
        return Err("the input ends within a message");
    }
    Ok(Some(String::from_utf8(bytes).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null)))
}

#[derive(Default)]
struct State {
    project: Project,
    checker: Checker,
    /// The documents that have changed since the last check, by their normalized URIs.
    changed: BTreeSet<String>,
    /// When the check begins.
    wake: Option<Instant>,
    /// What was found, by the programs of which the documents are parts.
    problems: HashMap<String, Vec<Problem>>,
    /// The documents for which the editor shows something, with the names under which it does.
    shown: BTreeMap<String, String>,
    has_snippets: bool,
    is_shut_down: bool,
}

impl State {
    fn due(&self) -> Option<Duration> {
        self.wake.map(|at| at.saturating_duration_since(Instant::now()))
    }

    fn touch(&mut self, uri: String) {
        if is_entity(&uri) {
            self.changed.extend(self.project.with_entities());
        }
        self.changed.insert(uri);
        self.wake = Some(Instant::now() + PAUSE);
    }

    /// Checks everything again, since files have changed.
    fn touch_all(&mut self) {
        self.project.refresh();
        self.checker.forget();
        let open = self.project.open_documents();
        self.changed.extend(open.iter().map(|source| source.uri.clone()));
        self.wake = Some(Instant::now() + PAUSE);
    }

    /// The document that a request is about, and the offset in it.
    fn place(&mut self, params: &Json) -> Option<(Rc<Source>, usize)> {
        let source = self.project.source(&normalized(params.at("textDocument/uri").text()?))?;
        let offset = source.text.offset(params.get("position"));
        Some((source, offset))
    }

    /// The documents of the program that a document is a part of, with the document first.
    fn program(&mut self, source: &Rc<Source>) -> Program {
        let main = self.project.main_of(&source.uri);
        let mut parts = self.project.closure(&main);
        parts.retain(|part| part.uri != source.uri);
        parts.insert(0, Rc::clone(source));
        let own = parts.len();
        let used: BTreeSet<String> = parts.iter().flat_map(|part| names::used_packages(part)).collect();
        for package in self.project.packages(&main) {
            if package.scan.value(0, "name").is_some_and(|name| used.contains(name.trim())) {
                for part in self.project.closure(&package.uri) {
                    if parts.iter().all(|known| known.uri != part.uri) {
                        parts.push(part);
                    }
                }
            }
        }
        Program { parts, own }
    }

    fn definition(&mut self, params: &Json) -> Option<Json> {
        let (source, offset) = self.place(params)?;
        if let Some(uri) = names::linked(&source, offset) {
            let linked = self.project.source(&uri)?;
            return Some(Json::List(vec![self.location(&linked, &(0..0))]));
        }
        let target = names::target(&source, offset)?;
        let program = self.program(&source);
        let found = names::find(&target, &program);
        let places = found.iter().filter_map(|(i, d)| Some(self.location(program.parts.get(*i)?, &d.name)));
        Some(Json::List(places.collect()))
    }

    fn location(&self, source: &Source, range: &Range<usize>) -> Json {
        Json::map([("uri", self.project.name(&source.uri).into()), ("range", source.text.range(range))])
    }

    fn hover(&mut self, params: &Json) -> Option<Json> {
        let (source, offset) = self.place(params)?;
        let target = names::target(&source, offset)?;
        let program = self.program(&source);
        let text = complete::describe(&target, &program)?;
        let contents = Json::map([("kind", "markdown".into()), ("value", text.into())]);
        Some(Json::map([("contents", contents), ("range", source.text.range(&target.range))]))
    }

    fn completion(&mut self, params: &Json) -> Option<Json> {
        let (source, offset) = self.place(params)?;
        let program = self.program(&source);
        Some(complete::complete(&program, offset, self.has_snippets))
    }

    /// Checks the programs that a change has an effect on.
    fn check(&mut self) {
        self.wake = None;
        let changed = std::mem::take(&mut self.changed);
        let open = self.project.open_documents();
        let mut mains: BTreeMap<String, bool> = BTreeMap::new();
        // Those that an editor has closed come from their files again, all of them.
        let sources: Vec<_> = changed.iter().map(|uri| (uri, self.project.source(uri))).collect();
        // What a schema was made of counts whatever it is now. Rules can use the functions of a stylesheet.
        let has_schema = sources.into_iter().any(|(uri, source)| {
            self.checker.has_part(uri)
                || source.is_none_or(|source| matches!(source.language, Language::Xsd | Language::Schematron))
        });
        if has_schema {
            self.checker.forget();
        }
        for source in &open {
            let mut main = self.project.main_of(&source.uri);
            // A file that is gone is no longer the one that this is a part of.
            while main != source.uri && self.project.source(&main).is_none() {
                main = self.project.main_of(&source.uri);
            }
            let is_affected = mains.get(&main).copied().unwrap_or(false)
                || !self.problems.contains_key(&main)
                || has_schema && source.language == Language::Xml
                || changed.contains(&source.uri)
                || self.project.depends_on(&main, &changed);
            mains.insert(main, is_affected);
        }
        self.problems.retain(|main, _| mains.contains_key(main));
        for (main, _) in mains.into_iter().filter(|(_, is_affected)| *is_affected) {
            let Some(source) = self.project.source(&main) else { continue };
            let problems = self.checker.check(&mut self.project, &source);
            self.problems.insert(main, problems);
        }
    }

    /// The messages that show the problems, also for documents that have none any more.
    fn diagnostics(&mut self) -> Vec<Json> {
        let before = std::mem::take(&mut self.shown);
        let mut by_document: BTreeMap<String, Vec<&Problem>> =
            before.keys().map(|uri| (uri.clone(), Vec::new())).collect();
        let mut seen = HashSet::new();
        for problem in self.problems.values().flatten() {
            // Several programs can have the same part.
            let Problem { uri, range, code, message, .. } = problem;
            if seen.insert((uri, range.clone(), code, message)) {
                by_document.entry(problem.uri.clone()).or_default().push(problem);
            }
        }
        let mut messages = Vec::new();
        for (uri, mut problems) in by_document {
            problems.sort_by_key(|p| (p.range.start, p.range.end));
            let source = self.project.source(&uri);
            let list = source.map(|source| problems.iter().map(|p| p.to_json(&source)).collect()).unwrap_or_default();
            // An editor that has closed a document or calls it differently now still has the list under the old name.
            let name = self.project.name(&uri);
            if let Some(old) = before.get(&uri).filter(|old| **old != name) {
                messages.push(Json::map([("uri", old.clone().into()), ("diagnostics", Json::List(Vec::new()))]));
            }
            messages.push(Json::map([("uri", name.clone().into()), ("diagnostics", Json::List(list))]));
            if !problems.is_empty() {
                self.shown.insert(uri, name);
            }
        }
        messages
    }
}

struct Server<'a> {
    out: &'a mut dyn Write,
    state: State,
}

impl Server<'_> {
    fn send(&mut self, entries: Vec<(&str, Json)>) -> std::io::Result<()> {
        let mut message = vec![("jsonrpc".to_owned(), Json::from("2.0"))];
        message.extend(entries.into_iter().map(|(name, value)| (name.to_owned(), value)));
        let message = Json::Map(message).to_string();
        write!(self.out, "Content-Length: {}\r\n\r\n{message}", message.len())?;
        self.out.flush()
    }

    fn check(&mut self) -> std::io::Result<()> {
        self.state.check();
        for params in self.state.diagnostics() {
            self.send(vec![("method", "textDocument/publishDiagnostics".into()), ("params", params)])?;
        }
        Ok(())
    }

    /// Handles a message. The result is a status for the end of the program.
    fn handle(&mut self, message: &Json) -> std::io::Result<Option<Status>> {
        let params = message.get("params");
        let id = message.get("id").clone();
        let Some(method) = message.get("method").text() else {
            // An answer, or something that is not a message.
            if *message == Json::Null {
                let error = Json::map([("code", Json::Number(-32700.0)), ("message", "this is not JSON".into())]);
                self.send(vec![("id", Json::Null), ("error", error)])?;
            }
            return Ok(None);
        };
        if method == "exit" {
            return Ok(Some(if self.state.is_shut_down { Status::Success } else { Status::ExpressionError }));
        }
        if id == Json::Null {
            self.state.notice(method, params);
            return Ok(None);
        }
        if self.state.is_shut_down {
            let error = Json::map([("code", Json::Number(-32600.0)), ("message", "the server is shut down".into())]);
            return self.send(vec![("id", id), ("error", error)]).map(|()| None);
        }
        let result = match method {
            "initialize" => Some(self.state.initialize(params)),
            "shutdown" => {
                self.state.is_shut_down = true;
                None
            }
            "textDocument/definition" => self.state.definition(params),
            "textDocument/hover" => self.state.hover(params),
            "textDocument/completion" => self.state.completion(params),
            "textDocument/documentSymbol" => self.state.place(params).map(|(source, _)| names::symbols(&source)),
            _ => {
                let what = format!("'{method}' is not supported");
                let error = Json::map([("code", Json::Number(-32601.0)), ("message", what.into())]);
                return self.send(vec![("id", id), ("error", error)]).map(|()| None);
            }
        };
        self.send(vec![("id", id), ("result", result.unwrap_or(Json::Null))])?;
        Ok(None)
    }
}

impl State {
    fn initialize(&mut self, params: &Json) -> Json {
        let completion = params.at("capabilities/textDocument/completion/completionItem/snippetSupport");
        self.has_snippets = completion.flag();
        let folders = params.get("workspaceFolders").list();
        folders.iter().filter_map(|f| f.get("uri").text()).for_each(|uri| self.project.add_folder(uri));
        if folders.is_empty() {
            params.get("rootUri").text().into_iter().for_each(|uri| self.project.add_folder(uri));
        }
        let triggers = ["<", "/", "$", "\"", "'", ":", "{", " "].map(Json::from).to_vec();
        let sync = Json::map([("openClose", Json::Bool(true)), ("change", 1_usize.into()), ("save", Json::Bool(true))]);
        let capabilities = Json::map([
            ("textDocumentSync", sync),
            ("definitionProvider", Json::Bool(true)),
            ("hoverProvider", Json::Bool(true)),
            ("documentSymbolProvider", Json::Bool(true)),
            ("completionProvider", Json::map([("triggerCharacters", Json::List(triggers))])),
        ]);
        let info = Json::map([("name", "nimloth".into()), ("version", nimloth::VERSION.into())]);
        Json::map([("capabilities", capabilities), ("serverInfo", info)])
    }

    /// Messages that need no answer. Unknown ones have no effect.
    fn notice(&mut self, method: &str, params: &Json) {
        let document = params.get("textDocument");
        let uri = document.get("uri").text().unwrap_or_default();
        match method {
            "textDocument/didOpen" | "textDocument/didChange" => {
                // With whole texts, the last change is all that counts.
                let change = params.get("contentChanges").list().last();
                let text = change.unwrap_or(document).get("text").text();
                if let Some(text) = text.filter(|_| !uri.is_empty()) {
                    self.project.open(uri, text.to_owned());
                    self.touch(normalized(uri));
                }
            }
            "textDocument/didClose" => {
                let uri = self.project.close(uri);
                self.touch(uri);
            }
            "textDocument/didSave" | "workspace/didChangeWatchedFiles" => self.touch_all(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
