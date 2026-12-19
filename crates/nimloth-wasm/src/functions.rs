//! Functions of programs that JavaScript answers (ADR 0035).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use nimloth::{AtomicType, Error, FunctionCall, FunctionHost, Item, NimlothCode, QName, Result, Sequence};
use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::chars::is_ncname;

use crate::convert::{Exporter, sequence};
use crate::host::Host;
use crate::request::{Options, list, name, whole, wrong};
use crate::wire::Value;

const ERRORS: &str = "http://www.w3.org/2005/xqt-errors";

/// A function that a program declares.
pub(crate) struct Declaration<'a> {
    pub name: QName,
    pub parameters: Vec<&'a str>,
    pub result: &'a str,
}

/// The option `functions` of compilers: a list of objects. The names have
/// prefixes of the option `namespaces`.
pub(crate) fn declarations<'a>(
    options: &Options<'a>,
    namespaces: &[(&str, &str)],
) -> Result<(Vec<Declaration<'a>>, Declared)> {
    let mut found = Vec::new();
    for function in options.list("functions")? {
        let function = Options::new(function)?;
        let text = function.text("name")?.ok_or_else(|| wrong("a function has no name"))?;
        let parameters = function.names("parameters")?;
        let result = function.text("result")?.unwrap_or("item()*");
        function.finish()?;
        found.push(Declaration { name: name(text, namespaces)?, parameters, result });
    }
    let results = found.iter().map(|f| ((f.name.clone(), f.parameters.len()), atomic_type(f.result)));
    let declared = Arc::new(results.collect());
    Ok((found, declared))
}

/// The atomic types of the results, by name and number of parameters. `None`
/// stands for any other type.
pub(crate) type Declared = Arc<HashMap<(QName, usize), Option<AtomicType>>>;

fn atomic_type(text: &str) -> Option<AtomicType> {
    let local = text.trim().trim_end_matches(['?', '*', '+']).trim_end().strip_prefix("xs:")?;
    AtomicType::from_qname(&QName::new(Some(nimloth_xdm::namespaces::XS), local))
}

/// The nodes and functions of responses, by the number of the response.
#[derive(Clone, Default)]
pub(crate) struct Scopes(Arc<Mutex<HashMap<u32, Vec<Item>>>>);

impl Scopes {
    fn with<T>(&self, work: impl FnOnce(&mut HashMap<u32, Vec<Item>>) -> T) -> T {
        work(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn len(&self) -> usize {
        self.with(|scopes| scopes.len())
    }

    pub fn contains(&self, number: u32) -> bool {
        self.with(|scopes| scopes.contains_key(&number))
    }

    pub fn insert(&self, number: u32, items: Vec<Item>) {
        self.with(|scopes| scopes.insert(number, items));
    }

    pub fn remove(&self, number: u32) {
        // Dropping a function can take long, but nothing that needs the scopes.
        drop(self.with(|scopes| scopes.remove(&number)));
    }

    /// The item with a place: the number of a response, and that in its list.
    pub fn find(&self, place: &Value) -> Result<Item> {
        let [scope, at] = list(place).unwrap_or(&[]) else { return Err(wrong("an item has no place")) };
        let number = |value: &Value| match value {
            Value::Number(number) => whole(*number),
            _ => None,
        };
        let scope = number(scope).and_then(|scope| u32::try_from(scope).ok());
        let at = number(at).and_then(|at| usize::try_from(at).ok());
        self.with(|scopes| {
            let items = scope.and_then(|scope| scopes.get(&scope));
            let items = items.ok_or_else(|| wrong("the object has been freed"))?;
            at.and_then(|at| items.get(at)).cloned().ok_or_else(|| wrong("an item has no place"))
        })
    }
}

/// Asks JavaScript for the results of functions during one request.
pub(crate) struct Caller {
    pub host: Host,
    pub scopes: Scopes,
    pub declared: Declared,
    /// The number of the request that is being answered.
    pub current: Arc<AtomicU32>,
    /// That of the request which the functions belong to.
    pub request: u32,
}

impl FunctionHost for Caller {
    fn call(&self, call: &FunctionCall<'_>) -> Result<Sequence> {
        let name = call.name().eqname();
        // A function item can be called after its program. JavaScript has forgotten then who
        // answers.
        if self.current.load(Ordering::Relaxed) != self.request {
            let message = format!("the program that answered the calls of {name} has ended");
            return Err(Error::new("XPDY0002", message));
        }
        let mut exporter = Exporter::of_call();
        let arguments = call.arguments().iter().map(|argument| exporter.sequence(argument));
        let arguments = Value::List(arguments.collect::<Result<_>>()?);
        let request = Value::map([("name", Value::text(&name)), ("arguments", arguments)]);
        let answer = self.host.call(request).map_err(|e| {
            Error::nimloth(NimlothCode::Resource, format!("there is no answer to the call of {name}: {e}"))
        })?;
        let Some(value) = answer.get("ok").filter(|_| answer.get("error").is_none()) else {
            return Err(failure(&answer));
        };
        let value = sequence(value, &|place| self.scopes.find(place))?;
        let arity = call.arguments().len();
        match self.declared.get(&(call.name().clone(), arity)) {
            Some(Some(ty)) => value.iter().map(|item| typed(item, *ty)).collect(),
            _ => Ok(value),
        }
    }
}

/// JavaScript has strings and numbers for many types. They become the one that
/// the function declares, unless that would lose something; the other values are
/// checked as they are.
fn typed(item: &Item, ty: AtomicType) -> Result<Item> {
    let Item::Atomic(value) = item else { return Ok(item.clone()) };
    let own = value.atomic_type();
    let converts = match own {
        AtomicType::String => ty != AtomicType::AnyAtomic && ty != AtomicType::QName,
        AtomicType::Integer | AtomicType::Double => {
            matches!(ty, AtomicType::Decimal | AtomicType::Double | AtomicType::Float)
                || own == AtomicType::Integer && ty.derives_from(AtomicType::Integer)
        }
        _ => false,
    };
    if !converts || own == ty {
        return Ok(item.clone());
    }
    let text = value.string_value();
    // A large double has an exponent, which a decimal number does not.
    let converted = cast_from_str(&text, ty).or_else(|e| nimloth_xdm::atomic::cast(value, ty).map_err(|_| e))?;
    Ok(Item::Atomic(converted))
}

/// Which error of JavaScript ended a call, by its number.
#[derive(Debug)]
pub(crate) struct Thrown(pub f64);

impl std::fmt::Display for Thrown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an error of JavaScript")
    }
}

impl std::error::Error for Thrown {}

/// The error of an answer: `error` is its text, and `code` and `namespace` are there if it was
/// one of Nimloth. Others have the code of `fn:error` without arguments.
fn failure(answer: &Value) -> Error {
    let text = |key: &str| match answer.get(key) {
        Some(Value::Text(text)) => Some(text.as_str()),
        _ => None,
    };
    let code = match text("code").filter(|code| is_ncname(code)) {
        Some(code) => QName::new(text("namespace"), code),
        None => QName::with_prefix(Some("err"), Some(ERRORS), "FOER0000"),
    };
    let error = Error::custom(code, text("error").unwrap_or("the answer is malformed"));
    match answer.get("failure") {
        Some(Value::Number(number)) => error.with_source(Thrown(*number)),
        _ => error,
    }
}

#[cfg(test)]
mod tests {
    use nimloth::AtomicValue;

    use super::*;

    #[test]
    fn results_get_the_declared_type() {
        let number = |n: f64| Item::Atomic(AtomicValue::Double(n));
        let text = |t: &str| Item::Atomic(AtomicValue::string(t));
        let integer = |n: i64| Item::Atomic(AtomicValue::from(n));
        for (item, ty, expected) in [
            (number(0.1), "xs:decimal", Some("0.1")),
            (number(1e21), "xs:decimal?", Some("1000000000000000000000")),
            (number(f64::NAN), "xs:decimal", None),
            (integer(3), "xs:double", Some("3")),
            (integer(-1), "xs:nonNegativeInteger", None),
            (integer(7), "xs:int", Some("7")),
            (text("2026-12-19"), "xs:date *", Some("2026-12-19")),
            (text("soon"), "xs:date", None),
            (text("42"), "xs:integer", Some("42")),
        ] {
            let Some(ty) = atomic_type(ty) else { panic!("{ty}") };
            let result = typed(&item, ty);
            match expected {
                None => assert!(result.is_err(), "{item:?} {ty:?}"),
                Some(expected) => {
                    let Ok(Item::Atomic(value)) = result else { panic!("{item:?} {ty:?}") };
                    assert_eq!((value.string_value().as_str(), value.atomic_type()), (expected, ty));
                }
            }
        }
        // Digits after the point do not get lost: the type of the result is wrong.
        let Ok(Item::Atomic(value)) = typed(&number(3.5), AtomicType::Integer) else { panic!() };
        assert_eq!(value.atomic_type(), AtomicType::Double);
        assert_eq!(atomic_type("element()*"), None);
    }
}
