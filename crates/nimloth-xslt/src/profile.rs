//! Where the time of a transformation goes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nimloth_xdm::Origin;

/// What a [`ProfileEntry`] is about.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProfileKind {
    /// The content of an `xsl:template`.
    Template,
    /// Testing whether items match the pattern of a template rule.
    Pattern,
    /// The content of an `xsl:function`.
    Function,
    /// The value of a global variable or parameter.
    Variable,
    /// An expression in an attribute of an instruction, in a pattern or in a text.
    Expression,
}

impl ProfileKind {
    fn name(self) -> &'static str {
        match self {
            Self::Template => "template",
            Self::Pattern => "pattern",
            Self::Function => "function",
            Self::Variable => "variable",
            Self::Expression => "expression",
        }
    }
}

impl fmt::Display for ProfileKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A place in the stylesheet.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub text: Arc<str>,
    pub module: Option<Arc<str>>,
    pub line: Option<u32>,
}

/// What can be measured: a kind, and the index of the template, function or variable, or the address of
/// the pattern or expression.
pub(crate) type Key = (ProfileKind, usize);

/// The places of everything that can be measured.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    places: HashMap<Key, Place>,
    /// The module of the last place, as there are few of them.
    module: Option<Arc<str>>,
}

impl Places {
    pub fn add(&mut self, key: Key, text: impl Into<Arc<str>>, module: Option<&str>, line: Option<u32>) {
        if self.module.as_deref() != module {
            self.module = module.map(Arc::from);
        }
        self.places.insert(key, Place { text: text.into(), module: self.module.clone(), line });
    }

    /// What it is called.
    pub fn text(&self, key: Key) -> Option<&str> {
        self.places.get(&key).map(|place| &*place.text)
    }

    /// Where something is, for its errors.
    pub fn origin(&self, key: Key) -> Option<Arc<Origin>> {
        let Place { module, line, .. } = self.places.get(&key)?;
        Some(Arc::new(Origin { module: module.clone(), line: *line, expression: None }))
    }

    /// The new form of a pattern, which is at the same place in the stylesheet.
    pub fn moved<T>(&mut self, old: &Arc<T>, new: Arc<T>) -> Arc<T> {
        let key = |pattern: &Arc<T>| (ProfileKind::Pattern, Arc::as_ptr(pattern) as usize);
        if let Some(place) = self.places.get(&key(old)).cloned() {
            self.places.insert(key(&new), place);
        }
        new
    }
}

/// What one part of a stylesheet took. The steps are always the same for the same input, the time is not.
#[derive(Clone, Debug)]
pub struct ProfileEntry {
    kind: ProfileKind,
    place: Place,
    calls: u64,
    steps: u64,
    own_steps: u64,
    time: Duration,
    own_time: Duration,
}

impl ProfileEntry {
    /// What it is.
    pub fn kind(&self) -> ProfileKind {
        self.kind
    }

    /// The pattern or name of a template, the name of a function or variable, or the text of an expression.
    pub fn text(&self) -> &str {
        &self.place.text
    }

    /// The URI of the module, if it is known.
    pub fn module(&self) -> Option<&str> {
        self.place.module.as_deref()
    }

    /// The line in the module, if the module was parsed with line numbers.
    pub fn line(&self) -> Option<u32> {
        self.place.line
    }

    /// How often it was executed.
    pub fn calls(&self) -> u64 {
        self.calls
    }

    /// The steps that it took, with everything that it called (see [`WorkBudget`](nimloth_xdm::WorkBudget)).
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// The steps that it took, without other entries that it called.
    pub fn own_steps(&self) -> u64 {
        self.own_steps
    }

    /// The time that it took, with everything that it called. Measuring takes time as well, which counts most for
    /// what is called very often. It is zero where there is no clock, which is so on
    /// `wasm32-unknown-unknown`.
    pub fn time(&self) -> Duration {
        self.time
    }

    /// The time that it took, without other entries that it called.
    pub fn own_time(&self) -> Duration {
        self.own_time
    }
}

impl fmt::Display for ProfileEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let milliseconds = |time: Duration| time.as_secs_f64() * 1e3;
        write!(
            f,
            "{:>10.3} {:>10.3} {:>12} {:>9}  {} ",
            milliseconds(self.own_time),
            milliseconds(self.time),
            self.own_steps,
            self.calls,
            self.kind.name()
        )?;
        let mut words = self.place.text.split_whitespace();
        let mut length = 0;
        for word in words.by_ref() {
            if length > 0 {
                f.write_str(" ")?;
            }
            length += word.chars().count() + 1;
            if length > 100 {
                f.write_str("…")?;
                break;
            }
            f.write_str(word)?;
        }
        let file = self.place.module.as_deref().map(|uri| uri.rsplit('/').next().unwrap_or(uri));
        match (file, self.place.line) {
            (Some(file), Some(line)) => write!(f, " ({file}:{line})"),
            (None, Some(line)) => write!(f, " (line {line})"),
            (Some(file), None) => write!(f, " ({file})"),
            (None, None) => Ok(()),
        }
    }
}

/// Where the time of a transformation went (see [`Transformation::profile`](crate::Transformation::profile)).
#[derive(Clone, Debug, Default)]
pub struct Profile {
    entries: Vec<ProfileEntry>,
}

impl Profile {
    /// All that was executed. What took most by itself is first.
    pub fn entries(&self) -> &[ProfileEntry] {
        &self.entries
    }

    /// Adds what another transformation took. Entries for the same place become one.
    pub fn add(&mut self, other: Profile) {
        let same = |e: &ProfileEntry| (e.kind, e.place.line, e.place.module.clone(), Arc::clone(&e.place.text));
        let mut known: HashMap<_, usize> = self.entries.iter().enumerate().map(|(i, e)| (same(e), i)).collect();
        for entry in other.entries {
            let index = *known.entry(same(&entry)).or_insert(self.entries.len());
            match self.entries.get_mut(index) {
                Some(sum) => {
                    sum.calls += entry.calls;
                    sum.steps += entry.steps;
                    sum.own_steps += entry.own_steps;
                    sum.time += entry.time;
                    sum.own_time += entry.own_time;
                }
                None => self.entries.push(entry),
            }
        }
        self.sort();
    }

    /// Keeps the entries for which `keep` is true.
    pub fn retain(&mut self, keep: impl FnMut(&ProfileEntry) -> bool) {
        self.entries.retain(keep);
    }

    fn sort(&mut self) {
        self.entries.sort_by(|a, b| {
            let order = (b.own_time, b.own_steps).cmp(&(a.own_time, a.own_steps));
            order.then_with(|| (a.kind, a.line(), a.text()).cmp(&(b.kind, b.line(), b.text())))
        });
    }
}

/// A table with a line for each entry, for people to read.
impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{:>10} {:>10} {:>12} {:>9}", "own ms", "total ms", "own steps", "calls")?;
        self.entries.iter().try_for_each(|entry| writeln!(f, "{entry}"))
    }
}

#[derive(Debug, Default)]
struct Record {
    calls: u64,
    steps: u64,
    own_steps: u64,
    time: Duration,
    own_time: Duration,
    /// How many calls have not ended. Only the outermost one counts for the totals.
    open: usize,
}

/// A call that has not ended.
#[derive(Debug)]
struct Call {
    key: Key,
    start: Option<Instant>,
    steps: u64,
    /// What calls in it took.
    inner_steps: u64,
    inner_time: Duration,
}

/// Measures a transformation.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    state: RefCell<(HashMap<Key, Record>, Vec<Call>)>,
}

/// The time, where there is a clock.
fn now() -> Option<Instant> {
    (!cfg!(all(target_family = "wasm", target_os = "unknown"))).then(Instant::now)
}

impl Recorder {
    /// `steps` is what was spent so far.
    pub fn enter(&self, key: Key, steps: u64) {
        let (records, calls) = &mut *self.state.borrow_mut();
        let record = records.entry(key).or_default();
        record.calls += 1;
        record.open += 1;
        calls.push(Call { key, start: now(), steps, inner_steps: 0, inner_time: Duration::ZERO });
    }

    /// Ends the last call.
    pub fn leave(&self, steps: u64) {
        let (records, calls) = &mut *self.state.borrow_mut();
        let Some(call) = calls.pop() else { return };
        let time = call.start.map_or(Duration::ZERO, |start| start.elapsed());
        let steps = steps.saturating_sub(call.steps);
        if let Some(outer) = calls.last_mut() {
            outer.inner_steps += steps;
            outer.inner_time += time;
        }
        if let Some(record) = records.get_mut(&call.key) {
            record.own_steps += steps.saturating_sub(call.inner_steps);
            record.own_time += time.saturating_sub(call.inner_time);
            record.open = record.open.saturating_sub(1);
            if record.open == 0 {
                record.steps += steps;
                record.time += time;
            }
        }
    }

    /// What was measured.
    pub fn profile(&self, places: &Places) -> Profile {
        let (records, _) = &mut *self.state.borrow_mut();
        let entries = records.drain().filter_map(|(key, record)| {
            Some(ProfileEntry {
                kind: key.0,
                place: places.places.get(&key)?.clone(),
                calls: record.calls,
                steps: record.steps,
                own_steps: record.own_steps,
                time: record.time,
                own_time: record.own_time,
            })
        });
        // Parts of a union and instances of the same text are one entry.
        let mut profile = Profile::default();
        profile.add(Profile { entries: entries.collect() });
        profile
    }
}
