//! Questions to JavaScript in the middle of a request: the next piece of a
//! document, where the pieces of a result go (ADR 0032), and the results of
//! functions (ADR 0035).

use std::io::{Error, Read, Result, Write};
use std::sync::Arc;

use crate::wire::Value;

/// How much of a result is passed on at once, about.
const PIECE: usize = 1 << 16;

/// Passes a message on and returns the answer. The second argument says
/// whether JavaScript may take its time for it.
type Ask = dyn Fn(&[u8], bool) -> Result<Vec<u8>> + Send + Sync;

/// The way to JavaScript while a request is being answered.
#[derive(Clone)]
pub(crate) struct Host {
    ask: Arc<Ask>,
    /// Whether the answers may come later.
    pub waits: bool,
}

impl Host {
    pub fn new(ask: impl Fn(&[u8], bool) -> Result<Vec<u8>> + Send + Sync + 'static) -> Self {
        Self { ask: Arc::new(ask), waits: false }
    }

    /// For a session that nobody listens to.
    pub fn none() -> Self {
        Self::new(|_, _| Err(Error::other("there is nobody to ask")))
    }

    /// An answer is an object with `ok`, or with `error`, a text.
    fn ask(&self, what: &str, number: &Value, more: Option<Value>) -> Result<Value> {
        let answer = self.answer(what, number, more)?;
        match (answer.get("ok"), answer.get("error")) {
            (Some(value), None) => Ok(value.clone()),
            (_, Some(Value::Text(reason))) => Err(Error::other(reason.clone())),
            _ => Err(Error::other("the answer is malformed")),
        }
    }

    /// Calls a function; the answer can say more about an error.
    pub fn call(&self, call: Value) -> Result<Value> {
        self.answer("call", &Value::Null, Some(call))
    }

    fn answer(&self, what: &str, number: &Value, more: Option<Value>) -> Result<Value> {
        let mut message = vec![("do".to_owned(), Value::text(what)), ("number".to_owned(), number.clone())];
        message.extend(more.map(|more| ("value".to_owned(), more)));
        let answer = (self.ask)(&Value::Map(message).encode(), self.waits)?;
        Value::decode(&answer).map_err(|e| Error::other(e.to_string()))
    }

    /// Begins to read the source with this number.
    pub fn open(&self, source: &Value) -> Result<Box<dyn Read + Send>> {
        let number = self.ask("open", source, None)?;
        Ok(Box::new(Input { host: self.clone(), number, piece: Vec::new(), at: 0, ended: false }))
    }

    /// Begins to write the result with this URI.
    pub fn create(&self, uri: Option<&str>) -> Result<Box<dyn Write>> {
        let number = self.ask("create", &Value::Null, Some(uri.map_or(Value::Null, Value::text)))?;
        Ok(Box::new(Output { host: self.clone(), number, piece: Vec::new() }))
    }
}

struct Input {
    host: Host,
    number: Value,
    piece: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Read for Input {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        // Pieces can be empty.
        while self.at == self.piece.len() && !self.ended {
            self.at = 0;
            match self.host.ask("read", &self.number, None)? {
                Value::Bytes(piece) => self.piece = piece,
                Value::Null => {
                    self.piece = Vec::new();
                    self.ended = true;
                }
                _ => return Err(Error::other("the answer is malformed")),
            }
        }
        let count = self.piece.get(self.at..).unwrap_or_default().read(out)?;
        self.at += count;
        Ok(count)
    }
}

impl Drop for Input {
    /// Nobody wants the rest.
    fn drop(&mut self) {
        if !self.ended {
            let _ = self.host.ask("leave", &self.number, None);
        }
    }
}

struct Output {
    host: Host,
    number: Value,
    piece: Vec<u8>,
}

impl Output {
    fn pass_on(&mut self) -> Result<()> {
        if !self.piece.is_empty() {
            let piece = Value::Bytes(std::mem::take(&mut self.piece));
            self.host.ask("write", &self.number, Some(piece))?;
        }
        Ok(())
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.piece.extend_from_slice(bytes);
        if self.piece.len() >= PIECE {
            self.pass_on()?;
        }
        Ok(bytes.len())
    }

    /// A transformation does this once, when the result is complete.
    fn flush(&mut self) -> Result<()> {
        self.pass_on()?;
        self.host.ask("close", &self.number, None).map(|_| ())
    }
}
