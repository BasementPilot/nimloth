//! Equal values: the keys of grouping in XSLT and XQuery.

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_xdm::{AtomicValue, Decimal, Item, Sequence, XdmMap};

use crate::Collation;

/// Gives equal values the same number (XSLT 3.0 §14.1, XQuery 3.1 §3.12.7:
/// equal by `eq`, with `NaN` equal to itself, and different if they cannot be
/// compared).
#[derive(Debug)]
pub struct Interner {
    collation: Collation,
    timezone: i16,
    numbers: XdmMap,
    numeric: Numbers,
    next: u32,
}

impl Interner {
    /// No values yet. The time zone is the implicit one in minutes.
    pub fn new(collation: Collation, timezone: i16) -> Self {
        Self { collation, timezone, numbers: XdmMap::new(), numeric: Numbers::default(), next: 0 }
    }

    /// The value that stands for all that are equal to it.
    fn canonical(&self, value: &AtomicValue) -> AtomicValue {
        let value = value.plain();
        if let Some(text) = value.as_str() {
            return AtomicValue::string(self.collation.key(text).into_owned());
        }
        if let AtomicValue::DateTime(time, ty) = value {
            if time.timezone().is_none() {
                if let Ok(time) = time.adjust_timezone_public(Some(self.timezone), self.timezone) {
                    return AtomicValue::DateTime(Arc::new(time), *ty);
                }
            }
        }
        value.clone()
    }

    /// The number of a value, a new one if it was not there.
    pub fn intern(&mut self, value: &AtomicValue) -> u32 {
        let value = self.canonical(value);
        if let Some(number) = self.find(&value) {
            return number;
        }
        let number = self.next;
        self.next += 1;
        if value.is_numeric() {
            self.numeric.insert(&value, number);
        } else {
            let number = AtomicValue::integer(i64::from(number));
            self.numbers.insert(value, Sequence::one(Item::Atomic(number)));
        }
        number
    }

    /// The number of a value, if it was there.
    pub fn get(&self, value: &AtomicValue) -> Option<u32> {
        self.find(&self.canonical(value))
    }

    fn find(&self, value: &AtomicValue) -> Option<u32> {
        if value.is_numeric() {
            return self.numeric.find(value);
        }
        let found = self.numbers.get(value)?.first()?.as_atomic()?.to_f64()?;
        Some(found as u32)
    }
}

/// How a number is found by numbers of its own type and of others.
#[derive(Debug, PartialEq, Eq, Hash)]
enum NumberKey {
    /// The exact value of an integer or decimal.
    Small(i64),
    Exact(Decimal),
    /// An integer or decimal as the `xs:double` or `xs:float` that it is compared as.
    AsDouble(u64),
    AsFloat(u32),
    Double(u64),
    Float(u32),
}

fn double_bits(value: f64) -> u64 {
    match value {
        v if v.is_nan() => f64::NAN.to_bits(),
        // Both zeros are equal.
        0.0 => 0,
        v => v.to_bits(),
    }
}

fn float_bits(value: f32) -> u32 {
    match value {
        v if v.is_nan() => f32::NAN.to_bits(),
        0.0 => 0,
        v => v.to_bits(),
    }
}

/// Finds the first of the known numbers that is equal to another one by `eq`, or `NaN` as well.
///
/// That is not transitive: two integers can be equal to the same `xs:double`. So there is a key for
/// each way in which two types are compared, and never a search among numbers that are near.
#[derive(Debug, Default)]
pub(crate) struct Numbers(HashMap<NumberKey, u32>);

impl Numbers {
    /// Adds a number that is not equal to a known one. `number` must be higher than those before.
    pub fn insert(&mut self, value: &AtomicValue, number: u32) {
        let mut add = |key| _ = self.0.entry(key).or_insert(number);
        match value.plain() {
            AtomicValue::Double(d) => add(NumberKey::Double(double_bits(*d))),
            AtomicValue::Float(f) => add(NumberKey::Float(float_bits(*f))),
            exact => {
                add(Self::exact(exact));
                add(NumberKey::AsDouble(double_bits(exact.to_f64().unwrap_or(f64::NAN))));
                add(NumberKey::AsFloat(float_bits(Self::as_float(exact))));
            }
        }
    }

    pub fn find(&self, value: &AtomicValue) -> Option<u32> {
        let get = |key| self.0.get(&key).copied();
        let found = match value.plain() {
            AtomicValue::Double(d) => {
                let bits = double_bits(*d);
                let float = *d as f32;
                let float = (d.is_nan() || f64::from(float) == *d).then(|| NumberKey::Float(float_bits(float)));
                [get(NumberKey::AsDouble(bits)), get(NumberKey::Double(bits)), float.and_then(get)]
            }
            AtomicValue::Float(f) => {
                let bits = float_bits(*f);
                let double = NumberKey::Double(double_bits(f64::from(*f)));
                [get(NumberKey::AsFloat(bits)), get(NumberKey::Float(bits)), get(double)]
            }
            exact => [
                get(Self::exact(exact)),
                get(NumberKey::Double(double_bits(exact.to_f64().unwrap_or(f64::NAN)))),
                get(NumberKey::Float(float_bits(Self::as_float(exact)))),
            ],
        };
        found.into_iter().flatten().min()
    }

    fn exact(value: &AtomicValue) -> NumberKey {
        // Text of long numbers would take time with the square of their length.
        let decimal = match value {
            AtomicValue::Integer(i, _) => match i.to_i64() {
                Some(small) => return NumberKey::Small(small),
                None => Decimal::from_integer(i),
            },
            AtomicValue::Decimal(d) => Some(d.clone()),
            _ => None,
        };
        let decimal = decimal.unwrap_or(Decimal::ZERO);
        let small = if decimal.is_integral() { decimal.trunc_to_integer().to_i64() } else { None };
        small.map_or(NumberKey::Exact(decimal), NumberKey::Small)
    }

    fn as_float(value: &AtomicValue) -> f32 {
        match value {
            AtomicValue::Integer(i, _) => i.to_f32(),
            AtomicValue::Decimal(d) => d.to_f32(),
            _ => f32::NAN,
        }
    }
}

#[cfg(test)]
mod tests {
    use nimloth_xdm::atomic::values_equal_for_grouping;

    use super::*;

    /// The first equal number, as a search through all finds it.
    #[test]
    fn numbers_are_found_as_by_comparing_all() {
        let mut values = Vec::new();
        let whole = [0, 1, -1, 16_777_216, 16_777_217, 1 << 53, (1 << 53) + 1, 1_152_921_573_326_323_713, i64::MAX];
        for i in whole {
            values.push(AtomicValue::integer(i));
            values.push(AtomicValue::Double(i as f64));
            values.push(AtomicValue::Float(i as f32));
            values.push(AtomicValue::Decimal(Decimal::parse(&format!("{i}.0")).unwrap()));
            values.push(AtomicValue::Decimal(Decimal::parse(&format!("{i}.1")).unwrap()));
        }
        for x in [0.1, -0.0, f64::NAN, f64::INFINITY, 1.2, 1e300, 9_223_372_036_854_775_807.0] {
            values.push(AtomicValue::Double(x));
            values.push(AtomicValue::Float(x as f32));
        }
        values.push(AtomicValue::Decimal(Decimal::parse("0.1").unwrap()));
        values.push(AtomicValue::Decimal(Decimal::parse("1.2").unwrap()));
        values.push(AtomicValue::Decimal(Decimal::parse("123456789012345678901234567890").unwrap()));
        for first in 0..values.len() {
            let (mut numbers, mut known) = (Numbers::default(), Vec::<AtomicValue>::new());
            for value in values.iter().cycle().skip(first).step_by(1 + first % 3).take(2 * values.len()) {
                let expected = known.iter().position(|k| values_equal_for_grouping(k, value, 0));
                assert_eq!(numbers.find(value), expected.map(|n| n as u32), "{value:?} in {known:?}");
                if expected.is_none() {
                    numbers.insert(value, known.len() as u32);
                    known.push(value.clone());
                }
            }
        }
    }
}
