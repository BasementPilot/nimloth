//! What a response says besides its value.

use std::sync::{Arc, Mutex, PoisonError};

use nimloth::xslt::Outcome;
use nimloth::{Node, QName, Result, Sequence};

use crate::convert::Exporter;
use crate::wire::Value;

/// The calls of `fn:trace`: the values and their labels.
type Traced = Arc<Mutex<Vec<(Sequence, Option<String>)>>>;

#[derive(Default)]
pub(crate) struct Report {
    traced: Traced,
    /// The content, the error code and whether the message is the last one.
    messages: Vec<(Node, Option<QName>, bool)>,
    pub warnings: Vec<String>,
    pub steps: Option<u64>,
}

impl Report {
    /// A handler for `fn:trace`.
    pub fn handler(&self) -> impl Fn(&Sequence, Option<&str>) + Send + Sync + 'static {
        let traced = Arc::clone(&self.traced);
        move |value, label| {
            let mut traced = traced.lock().unwrap_or_else(PoisonError::into_inner);
            traced.push((value.clone(), label.map(str::to_owned)));
        }
    }

    pub fn take(&mut self, outcome: &Outcome) {
        let messages = outcome.messages().iter();
        self.messages = messages.map(|m| (m.content().clone(), m.code().cloned(), m.is_terminating())).collect();
        self.warnings = outcome.warnings().to_vec();
        self.steps = Some(outcome.steps());
    }

    /// The parts of the response that are not empty. They are there only once.
    pub fn export(&mut self, exporter: &mut Exporter) -> Result<Vec<(String, Value)>> {
        let mut entries = Vec::new();
        let traced = std::mem::take(&mut *self.traced.lock().unwrap_or_else(PoisonError::into_inner));
        if !traced.is_empty() {
            let calls = traced.iter().map(|(value, label)| {
                let label = label.as_deref().map_or(Value::Null, Value::text);
                Ok(Value::map([("value", exporter.sequence(value)?), ("label", label)]))
            });
            entries.push(("trace".to_owned(), Value::List(calls.collect::<Result<_>>()?)));
        }
        if !self.messages.is_empty() {
            let messages = std::mem::take(&mut self.messages);
            let messages = messages.iter().map(|(content, code, terminate)| {
                Ok(Value::map([
                    ("content", exporter.node(content)?),
                    ("text", exporter.text(content.string_value())?),
                    ("code", code.as_ref().map_or(Value::Null, |code| Value::Text(code.eqname()))),
                    ("terminate", Value::Bool(*terminate)),
                ]))
            });
            entries.push(("messages".to_owned(), Value::List(messages.collect::<Result<_>>()?)));
        }
        if !self.warnings.is_empty() {
            let warnings = std::mem::take(&mut self.warnings).into_iter().map(Value::Text).collect();
            entries.push(("warnings".to_owned(), Value::List(warnings)));
        }
        if let Some(steps) = self.steps {
            #[allow(clippy::cast_precision_loss, reason = "nobody counts that far")]
            entries.push(("steps".to_owned(), Value::Number(steps as f64)));
        }
        Ok(entries)
    }
}
