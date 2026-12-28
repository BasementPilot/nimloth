//! Results that are sequences and come item by item, for all methods. For JSON,
//! the parts of a map or an array can come one by one as well.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

use nimloth_xdm::{AtomicValue, Error, Item, NimlothCode, Result, Sequence, WorkBudget, XdmMap};

use super::{
    Indenter, ItemMarkup, Method, OutputParams, Writer, adaptive_node_params, check_length, declaration, encode_part,
    is_entity_wanted, json_string, json_value,
};

/// What is open in JSON.
enum Level {
    /// A place for one value, and whether it is taken. Without one it is `null`.
    Value(bool),
    /// An array whose members are single items, and whether it has any.
    Items(bool),
    /// An array whose members are sequences.
    Members(bool),
    Map(Box<Keys>),
}

/// The keys of a map, which is all of it that stays in memory.
#[derive(Default)]
struct Keys {
    any: bool,
    strings: HashSet<Box<str>>,
    others: XdmMap,
    /// How the others are written.
    names: HashSet<String>,
}

impl Keys {
    /// Adds a key, and returns `false` if it is there. With `unique`, none may be
    /// written as another one.
    fn add(&mut self, key: &AtomicValue, name: &str, unique: bool) -> Result<bool> {
        let is_string =
            matches!(key.plain(), AtomicValue::String(..) | AtomicValue::UntypedAtomic(_) | AtomicValue::AnyUri(_));
        let is_written = if is_string {
            if !self.strings.insert(name.into()) {
                return Ok(false);
            }
            self.names.contains(name)
        } else {
            if !self.others.insert_new(key.clone(), Sequence::empty()) {
                return Ok(false);
            }
            unique && (self.strings.contains(name) || !self.names.insert(name.to_owned()))
        };
        if unique && is_written {
            return Err(Error::new("SERE0022", format!("duplicate key '{name}' in JSON output")));
        }
        Ok(true)
    }
}

enum Kind {
    Json { levels: Vec<Level>, indenter: Option<Indenter> },
    Adaptive { separator: String, params: Box<OutputParams>, any: bool },
    Markup(Box<ItemMarkup<'static>>),
}

/// Writes a sequence that comes in parts, as
/// [`serialize_to_bytes`](super::serialize_to_bytes) would as a whole.
pub struct ItemWriter {
    params: OutputParams,
    kind: Kind,
    /// What is not yet encoded.
    text: String,
    /// Whether nothing was encoded yet.
    first: bool,
}

impl fmt::Debug for ItemWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItemWriter").field("params", &self.params).finish_non_exhaustive()
    }
}

/// For callers that do not keep to the order of parts.
fn misused(message: &str) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, message)
}

fn too_many() -> Error {
    Error::new("SERE0023", "a sequence of more than one item cannot be serialized as JSON")
}

impl ItemWriter {
    /// Starts a sequence.
    ///
    /// # Errors
    ///
    /// The errors of parameters that [`serialize_to_bytes`](super::serialize_to_bytes)
    /// raises.
    pub fn new(params: OutputParams) -> Result<Self> {
        params.max_char()?;
        let mut text = String::new();
        let kind = match params.method {
            Method::Json => {
                Kind::Json { levels: vec![Level::Value(false)], indenter: params.indent.then(Indenter::default) }
            }
            Method::Adaptive => Kind::Adaptive {
                separator: params.item_separator.clone().unwrap_or_else(|| "\n".to_owned()),
                params: Box::new(adaptive_node_params(&params)),
                any: false,
            },
            _ => {
                params.check_markup()?;
                declaration(&params, &mut text);
                let mut writer = Writer::of(Cow::Owned(params.clone()));
                writer.top.elements = is_entity_wanted(&params).then_some(0);
                Kind::Markup(Box::new(ItemMarkup::new(writer)))
            }
        };
        Ok(Self { params, kind, text, first: true })
    }

    /// Whether the parts of maps and arrays can come one by one, where a
    /// value is expected.
    pub fn takes_parts(&self) -> bool {
        matches!(&self.kind, Kind::Json { levels, .. } if !matches!(levels.last(), Some(Level::Map(_))))
    }

    /// Whether the last thing that is open is a map.
    pub fn in_map(&self) -> bool {
        matches!(&self.kind, Kind::Json { levels, .. } if matches!(levels.last(), Some(Level::Map(_))))
    }

    /// How many bytes wait for [`ItemWriter::take`].
    pub fn waiting(&self) -> usize {
        self.text.len()
    }

    /// Writes the next item. In an open map there is no place for one: its entries come with
    /// [`ItemWriter::key`].
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`](super::serialize_to_bytes).
    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        check_length(&self.text, &self.params)?;
        match &mut self.kind {
            Kind::Markup(markup) => return markup.item(item, budget, &mut self.text),
            Kind::Adaptive { separator, params, any } => {
                if std::mem::replace(any, true) {
                    self.text.push_str(separator);
                }
                let limit = self.params.max_length;
                return crate::serialize::adaptive(item, &mut self.text, Some(params), limit, budget);
            }
            Kind::Json { .. } => {}
        }
        self.begin_value()?;
        let mut json = String::new();
        json_value(item, &self.params, budget, &mut json)?;
        self.json(&json)
    }

    fn json(&mut self, json: &str) -> Result<()> {
        match &mut self.kind {
            Kind::Json { indenter: Some(indenter), .. } => indenter.push(json, self.params.max_length, &mut self.text),
            _ => {
                self.text.push_str(json);
                Ok(())
            }
        }
    }

    fn levels(&mut self) -> Result<&mut Vec<Level>> {
        match &mut self.kind {
            Kind::Json { levels, .. } => Ok(levels),
            _ => Err(misused("only JSON comes in parts of items")),
        }
    }

    /// Prepares for a value, with a comma before it if it needs one.
    fn begin_value(&mut self) -> Result<()> {
        let comma = match self.levels()?.last_mut() {
            Some(Level::Value(taken)) => {
                if std::mem::replace(taken, true) {
                    return Err(too_many());
                }
                false
            }
            Some(Level::Items(any)) => std::mem::replace(any, true),
            _ => return Err(misused("there is no place for a value")),
        };
        if comma { self.json(",") } else { Ok(()) }
    }

    /// Starts a map as the next value.
    ///
    /// # Errors
    ///
    /// `SERE0023` if there is already a value.
    pub fn start_map(&mut self) -> Result<()> {
        self.begin_value()?;
        self.levels()?.push(Level::Map(Box::default()));
        self.json("{")
    }

    /// Adds a key to the open map. Its value comes next, up to
    /// [`ItemWriter::end`]. Returns `false` if the map has the key; nothing
    /// is written then.
    ///
    /// # Errors
    ///
    /// `SERE0022` if another key is written in the same way.
    pub fn key(&mut self, key: &AtomicValue) -> Result<bool> {
        let unique = !self.params.allow_duplicate_names;
        let Some(Level::Map(keys)) = self.levels()?.last_mut() else {
            return Err(misused("there is no map for a key"));
        };
        let name = key.string_value();
        if !keys.add(key, &name, unique)? {
            return Ok(false);
        }
        let comma = std::mem::replace(&mut keys.any, true);
        self.levels()?.push(Level::Value(false));
        let mut json = String::from(if comma { "," } else { "" });
        json_string(&name, &self.params, &mut json)?;
        json.push(':');
        self.json(&json)?;
        Ok(true)
    }

    /// Starts an array as the next value. Its members are the items that
    /// follow, or with `sequences` what comes between [`ItemWriter::member`] and
    /// [`ItemWriter::end`].
    ///
    /// # Errors
    ///
    /// `SERE0023` if there is already a value.
    pub fn start_array(&mut self, sequences: bool) -> Result<()> {
        self.begin_value()?;
        self.levels()?.push(if sequences { Level::Members(false) } else { Level::Items(false) });
        self.json("[")
    }

    /// Starts a member of an array of sequences.
    ///
    /// # Errors
    ///
    /// There is no such array.
    pub fn member(&mut self) -> Result<()> {
        let Some(Level::Members(any)) = self.levels()?.last_mut() else {
            return Err(misused("there is no array for a member"));
        };
        let comma = std::mem::replace(any, true);
        self.levels()?.push(Level::Value(false));
        if comma { self.json(",") } else { Ok(()) }
    }

    /// Ends the last map, array, member or value of a key.
    ///
    /// # Errors
    ///
    /// Nothing is open.
    pub fn end(&mut self) -> Result<()> {
        let levels = self.levels()?;
        let end = match levels.pop() {
            Some(Level::Map(_)) => "}",
            Some(Level::Items(_) | Level::Members(_)) => "]",
            Some(Level::Value(false)) => "null",
            Some(Level::Value(true)) => "",
            None => return Err(misused("nothing is open")),
        };
        self.json(end)
    }

    /// The bytes for what was written since the last call.
    ///
    /// # Errors
    ///
    /// Characters that the encoding lacks.
    pub fn take(&mut self) -> Result<Vec<u8>> {
        encode_part(&self.params, &std::mem::take(&mut self.text), &mut self.first)
    }

    /// The bytes that are still left after the last item.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`](super::serialize_to_bytes).
    pub fn finish(mut self) -> Result<Vec<u8>> {
        match &mut self.kind {
            Kind::Json { .. } => self.end()?,
            Kind::Adaptive { .. } => {}
            Kind::Markup(markup) => markup.finish(&mut self.text)?,
        }
        check_length(&self.text, &self.params)?;
        self.take()
    }
}
