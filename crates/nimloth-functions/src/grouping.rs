//! Equal values: the keys of grouping in XSLT and XQuery.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use nimloth_xdm::atomic::compare;
use nimloth_xdm::{AtomicValue, Item, Sequence, XdmMap};

use crate::Collation;

/// Gives equal values the same number (XSLT 3.0 §14.1, XQuery 3.1 §3.12.7:
/// equal by `eq`, with `NaN` equal to itself, and different if they cannot be
/// compared).
#[derive(Debug)]
pub struct Interner {
    collation: Collation,
    timezone: i16,
    numbers: XdmMap,
    /// Numeric values, in buckets by their values as `xs:float`: equality
    /// by `eq` is not transitive among the numeric types.
    numeric: HashMap<u32, Vec<(AtomicValue, u32)>>,
    next: u32,
}

impl Interner {
    /// No values yet. The time zone is the implicit one in minutes.
    pub fn new(collation: Collation, timezone: i16) -> Self {
        Self { collation, timezone, numbers: XdmMap::new(), numeric: HashMap::new(), next: 0 }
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
        match bucket(&value) {
            Some(bucket) => self.numeric.entry(bucket).or_default().push((value, number)),
            None => {
                let number = AtomicValue::integer(i64::from(number));
                self.numbers.insert(value, Sequence::one(Item::Atomic(number)));
            }
        }
        number
    }

    /// The number of a value, if it was there.
    pub fn get(&self, value: &AtomicValue) -> Option<u32> {
        self.find(&self.canonical(value))
    }

    fn find(&self, value: &AtomicValue) -> Option<u32> {
        if let Some(bucket) = bucket(value) {
            let equal = |other: &AtomicValue| {
                (value.is_nan() && other.is_nan()) || matches!(compare(value, other, 0), Ok(Some(Ordering::Equal)))
            };
            return self.numeric.get(&bucket)?.iter().find(|(v, _)| equal(v)).map(|(_, number)| *number);
        }
        let found = self.numbers.get(value)?.first()?.as_atomic()?.to_f64()?;
        Some(found as u32)
    }
}

/// The value of a number as `xs:float`; numbers that are equal have the same.
fn bucket(value: &AtomicValue) -> Option<u32> {
    let number = value.to_f64().filter(|_| value.is_numeric())? as f32;
    Some(if number.is_nan() {
        f32::NAN.to_bits()
    } else if number == 0.0 {
        0
    } else {
        number.to_bits()
    })
}
