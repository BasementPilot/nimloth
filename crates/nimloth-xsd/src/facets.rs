//! Constraining facets of simple types (XSD 1.1 Part 2 §4.3).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use nimloth_functions::SchemaPattern;
use nimloth_xdm::atomic::{DateTime, Decimal, Duration, compare, days_from_civil};
use nimloth_xdm::chars::{collapse_whitespace, is_xml_whitespace, replace_whitespace};
use nimloth_xdm::schema::{SimpleType, ValueContext, Variety};
use nimloth_xdm::{AtomicType, AtomicValue, Error, ErrorCategory, Result, SchemaType, WorkBudget};

use crate::assertion::Assertion;

/// The `whiteSpace` facet, weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WhiteSpace {
    Preserve,
    Replace,
    Collapse,
}

/// The `explicitTimezone` facet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Timezone {
    Optional,
    Required,
    Prohibited,
}

/// A facet value and whether derived types may change it.
#[derive(Clone, Debug)]
pub(crate) struct Facet<T> {
    pub value: T,
    pub fixed: bool,
}

/// `minInclusive`, `minExclusive`, `maxInclusive` or `maxExclusive`.
#[derive(Clone, Debug)]
pub(crate) struct Bound {
    pub value: AtomicValue,
    pub inclusive: bool,
}

/// The patterns of one derivation step: any of them may match.
pub(crate) struct PatternStep {
    pub sources: Vec<String>,
    pub patterns: Vec<SchemaPattern>,
}

/// The effective facets of a simple type, including inherited ones.
#[derive(Clone, Default)]
pub(crate) struct Facets {
    pub white_space: Option<Facet<WhiteSpace>>,
    pub patterns: Vec<Arc<PatternStep>>,
    /// Keys of the enumerated values.
    pub enumeration: Option<Arc<HashSet<String>>>,
    pub min: Option<Facet<Bound>>,
    pub max: Option<Facet<Bound>>,
    pub length: Option<Facet<u64>>,
    pub min_length: Option<Facet<u64>>,
    pub max_length: Option<Facet<u64>>,
    pub total_digits: Option<Facet<u64>>,
    pub fraction_digits: Option<Facet<u64>>,
    pub timezone: Option<Facet<Timezone>>,
    pub assertions: Vec<Arc<Assertion>>,
}

/// A key that is equal for two values exactly if they are equal in the
/// sense of XSD 1.1 Part 2 §2.2.2: values of different primitive types are
/// never equal, NaN equals NaN, and instants with and without timezone
/// differ.
pub(crate) fn value_key(value: &AtomicValue) -> String {
    let v = value.plain();
    let text = match v {
        AtomicValue::Integer(i, _) => i.to_string(),
        AtomicValue::Decimal(_) => v.string_value(),
        AtomicValue::Float(f) if *f == 0.0 => "0".to_owned(),
        AtomicValue::Double(d) if *d == 0.0 => "0".to_owned(),
        AtomicValue::DateTime(d, _) => format!("{}:{}", d.timezone().is_some(), d.timeline(0)),
        AtomicValue::Duration(d, _) => format!("{}:{}", d.months(), d.seconds()),
        AtomicValue::QName(q) | AtomicValue::Notation(q) => q.eqname(),
        _ => v.string_value(),
    };
    format!("{}|{text}", v.atomic_type().primitive().local_name())
}

/// The key of a sequence of values (a list value). A list of one item and
/// the item alone are the same value.
pub(crate) fn values_key(values: &[AtomicValue]) -> String {
    let mut out = String::new();
    for v in values {
        let key = value_key(v);
        out.push_str(&format!("{}:{key}", key.len()));
    }
    out
}

/// Days from the epoch to the first of the month `months` after `year-month`.
fn month_start(year: i64, month: i64, months: i64) -> i64 {
    let total = year.saturating_mul(12).saturating_add(month - 1).saturating_add(months);
    days_from_civil(total.div_euclid(12), (total.rem_euclid(12) + 1) as u8, 1)
}

/// The order of durations (§3.3.6.1): determined only if adding both to
/// each of four reference instants gives the same answer.
fn compare_durations(a: &Duration, b: &Duration) -> Option<Ordering> {
    // Beyond this many months the seconds cannot matter (and the day
    // arithmetic would overflow).
    const HUGE: u64 = 1 << 40;
    if a.months() != b.months() && a.months().unsigned_abs().max(b.months().unsigned_abs()) > HUGE {
        return Some(a.months().cmp(&b.months()));
    }
    let mut result = None;
    for (year, month) in [(1696, 9), (1697, 2), (1903, 3), (1903, 7)] {
        let days = month_start(year, month, a.months()) - month_start(year, month, b.months());
        let difference = Decimal::from_parts(i128::from(days) * 86_400, 0);
        let seconds = a.seconds().checked_sub(b.seconds())?.checked_add(&difference)?;
        let ordering = seconds.signum().cmp(&0);
        if result.is_some_and(|r| r != ordering) {
            return None;
        }
        result = Some(ordering);
    }
    result
}

/// The order of instants (§3.3.7.1): a value without timezone stands for
/// all instants of the 28-hour range it may mean.
fn compare_instants(a: &DateTime, b: &DateTime) -> Option<Ordering> {
    const LIMIT: i16 = 14 * 60;
    if a.timezone().is_some() == b.timezone().is_some() {
        return Some(a.timeline(0).cmp(&b.timeline(0)));
    }
    if a.timezone().is_none() {
        return compare_instants(b, a).map(Ordering::reverse);
    }
    let t = a.timeline(0);
    if t < b.timeline(LIMIT) {
        Some(Ordering::Less)
    } else if t > b.timeline(-LIMIT) {
        Some(Ordering::Greater)
    } else {
        None
    }
}

/// The order relation of the value space (`None`: not comparable).
pub(crate) fn schema_order(a: &AtomicValue, b: &AtomicValue) -> Option<Ordering> {
    match (a.plain(), b.plain()) {
        (AtomicValue::Duration(x, _), AtomicValue::Duration(y, _)) => compare_durations(x, y),
        (AtomicValue::DateTime(x, _), AtomicValue::DateTime(y, _)) => compare_instants(x, y),
        (x, y) if x.is_nan() && y.is_nan() => Some(Ordering::Equal),
        (x, y) if x.is_numeric() && y.is_numeric() => compare(x, y, 0).ok().flatten(),
        _ => None,
    }
}

/// The length of a value: characters, octets or, for QName and NOTATION,
/// nothing that the facets constrain (§4.3.1.3).
fn atomic_length(value: &AtomicValue) -> Option<u64> {
    match value.plain() {
        AtomicValue::QName(_) | AtomicValue::Notation(_) => None,
        AtomicValue::Binary(bytes, _) => Some(bytes.len() as u64),
        v => Some(v.string_value().chars().count() as u64),
    }
}

fn digits(value: &AtomicValue) -> (u64, u64) {
    let text = match value.plain() {
        AtomicValue::Integer(i, _) => i.to_string(),
        v => v.string_value(),
    };
    let text = text.trim_start_matches('-');
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let (whole, fraction) = (whole.trim_start_matches('0'), fraction.trim_end_matches('0'));
    let total =
        if whole.is_empty() { fraction.trim_start_matches('0').len().max(1) } else { whole.len() + fraction.len() };
    // Digits after the point count even if they are leading zeros of a
    // fraction: 0.001 is 1 × 10^-3, whose scale must not exceed the total.
    (total.max(fraction.len()) as u64, fraction.len() as u64)
}

impl Facets {
    /// The `whiteSpace` normalization applied before validation.
    pub(crate) fn white_space(&self) -> WhiteSpace {
        self.white_space.as_ref().map_or(WhiteSpace::Collapse, |w| w.value)
    }

    /// Checks the bounds of one atomic value; returns the violated facet.
    pub(crate) fn check_bounds(&self, value: &AtomicValue) -> std::result::Result<(), String> {
        let checks = [
            (&self.min, Ordering::Greater, "minInclusive", "minExclusive"),
            (&self.max, Ordering::Less, "maxInclusive", "maxExclusive"),
        ];
        for (bound, wanted, inclusive, exclusive) in checks {
            let Some(Facet { value: bound, .. }) = bound else { continue };
            let ordering = schema_order(value, &bound.value);
            if ordering != Some(wanted) && !(bound.inclusive && ordering == Some(Ordering::Equal)) {
                let name = if bound.inclusive { inclusive } else { exclusive };
                return Err(format!("it violates {name} {}", bound.value.string_value()));
            }
        }
        Ok(())
    }

    fn check_lengths(&self, length: u64) -> std::result::Result<(), String> {
        if let Some(f) = self.length.as_ref().filter(|f| length != f.value) {
            return Err(format!("its length is {length}, not {}", f.value));
        }
        if let Some(f) = self.min_length.as_ref().filter(|f| length < f.value) {
            return Err(format!("its length {length} is less than minLength {}", f.value));
        }
        if let Some(f) = self.max_length.as_ref().filter(|f| length > f.value) {
            return Err(format!("its length {length} is greater than maxLength {}", f.value));
        }
        Ok(())
    }

    fn check_atomic(&self, value: &AtomicValue) -> std::result::Result<(), String> {
        self.check_bounds(value)?;
        if self.length.is_some() || self.min_length.is_some() || self.max_length.is_some() {
            if let Some(length) = atomic_length(value) {
                self.check_lengths(length)?;
            }
        }
        if self.total_digits.is_some() || self.fraction_digits.is_some() {
            let (total, fraction) = digits(value);
            if let Some(f) = self.total_digits.as_ref().filter(|f| total > f.value) {
                return Err(format!("it has more than {} digits", f.value));
            }
            if let Some(f) = self.fraction_digits.as_ref().filter(|f| fraction > f.value) {
                return Err(format!("it has more than {} fraction digits", f.value));
            }
        }
        if let (Some(f), AtomicValue::DateTime(d, _)) = (&self.timezone, value.plain()) {
            match (f.value, d.timezone().is_some()) {
                (Timezone::Required, false) => return Err("it has no timezone".to_owned()),
                (Timezone::Prohibited, true) => return Err("it must not have a timezone".to_owned()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Checks the facets that apply to the value (everything but
    /// `whiteSpace` and `pattern`).
    pub(crate) fn check_values(&self, variety: &Variety, values: &[AtomicValue], budget: &WorkBudget) -> Result<()> {
        let outcome = match variety {
            Variety::List(_) => self.check_lengths(values.len() as u64),
            Variety::Atomic(_) => values.iter().try_for_each(|v| self.check_atomic(v)),
            _ => Ok(()),
        };
        outcome.map_err(|m| Error::new("FORG0001", m))?;
        if let Some(allowed) = &self.enumeration {
            if !allowed.contains(&values_key(values)) {
                return Err(Error::new("FORG0001", "it is not one of the enumerated values"));
            }
        }
        for assertion in &self.assertions {
            if !assertion.holds_for_value(values, budget)? {
                return Err(Error::new("FORG0001", format!("the assertion {} is not satisfied", assertion.source())));
            }
        }
        Ok(())
    }

    /// Applies the `whiteSpace` facet.
    fn normalize_text(&self, text: &str) -> String {
        match self.white_space() {
            WhiteSpace::Preserve => text.to_owned(),
            WhiteSpace::Replace => replace_whitespace(text),
            WhiteSpace::Collapse => collapse_whitespace(text),
        }
    }

    fn check_patterns(&self, text: &str, budget: &WorkBudget) -> Result<()> {
        for step in &self.patterns {
            let mut matched = false;
            for p in &step.patterns {
                matched = matched || p.matches_within(text, budget)?;
            }
            if !matched {
                return Err(Error::new(
                    "FORG0001",
                    format!("it does not match the pattern {}", step.sources.join(" | ")),
                ));
            }
        }
        Ok(())
    }

    fn parse_text(&self, ty: &Arc<SchemaType>, text: &str, context: &ValueContext<'_>) -> Result<Vec<AtomicValue>> {
        if let Variety::Union(members) = &ty.variety {
            let mut found = None;
            for member in members {
                match member.parse(text, context) {
                    Ok(values) => {
                        found = Some((member, values));
                        break;
                    }
                    Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                    Err(_) => {}
                }
            }
            let (member, values) =
                found.ok_or_else(|| Error::new("FORG0001", "it is not valid for any member type of the union"))?;
            self.check_patterns(&member.normalize(text, context), context.budget)?;
            self.check_values(&ty.variety, &values, context.budget)?;
            return Ok(values);
        }
        let text = self.normalize_text(text);
        self.check_patterns(&text, context.budget)?;
        let values = match &ty.variety {
            Variety::Atomic(builtin) => {
                let values = SchemaType::of_atomic(*builtin).parse(&text, context)?;
                values.into_iter().map(|v| v.annotate(ty)).collect()
            }
            Variety::List(item) => {
                let mut out = Vec::new();
                for token in text.split(is_xml_whitespace).filter(|t| !t.is_empty()) {
                    out.extend(item.parse(token, context)?);
                }
                out
            }
            _ => vec![AtomicValue::untyped(text.as_str())],
        };
        self.check_values(&ty.variety, &values, context.budget)?;
        Ok(values)
    }
}

impl SimpleType for Facets {
    fn parse(&self, ty: &Arc<SchemaType>, text: &str, context: &ValueContext<'_>) -> Result<Vec<AtomicValue>> {
        self.parse_text(ty, text, context).map_err(|e| {
            if !e.is("FORG0001") {
                return e;
            }
            let shown: String = text.chars().take(60).collect();
            Error::new("FORG0001", format!("'{shown}' is not valid for {}: {}", ty.describe(), e.message()))
        })
    }

    fn normalize(&self, _ty: &SchemaType, text: &str) -> String {
        self.normalize_text(text)
    }

    fn check_value(&self, value: &AtomicValue, context: &ValueContext<'_>) -> Result<bool> {
        let values = std::slice::from_ref(value);
        if self.check_atomic(value).is_err()
            || self.enumeration.as_ref().is_some_and(|e| !e.contains(&values_key(values)))
        {
            return Ok(false);
        }
        for assertion in &self.assertions {
            if !assertion.holds_for_value(values, context.budget)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The facets that apply to a primitive type (§4.1.5); list and union types
/// are handled by the caller.
pub(crate) fn is_applicable(facet: &str, primitive: AtomicType) -> bool {
    use AtomicType::*;
    match facet {
        "pattern" | "whiteSpace" | "assertion" => true,
        "enumeration" => primitive != Boolean,
        "length" | "minLength" | "maxLength" => {
            matches!(primitive, String | AnyUri | HexBinary | Base64Binary | QName | Notation)
        }
        "minInclusive" | "minExclusive" | "maxInclusive" | "maxExclusive" => {
            matches!(primitive, Decimal | Float | Double | Duration) || primitive.is_date_time()
        }
        "totalDigits" | "fractionDigits" => primitive == Decimal,
        "explicitTimezone" => primitive.is_date_time(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str, t: AtomicType) -> AtomicValue {
        nimloth_xdm::atomic::cast_from_str(text, t).unwrap()
    }

    #[test]
    fn order_of_durations() {
        let order = |a: &str, b: &str| schema_order(&v(a, AtomicType::Duration), &v(b, AtomicType::Duration));
        assert_eq!(order("P1Y", "P12M"), Some(Ordering::Equal));
        assert_eq!(order("P1M", "P30D"), None);
        assert_eq!(order("P1M", "P27D"), Some(Ordering::Greater));
        assert_eq!(order("P5M", "P154D"), Some(Ordering::Less));
        assert_eq!(order("PT36H", "P1D"), Some(Ordering::Greater));
    }

    #[test]
    fn order_of_instants() {
        let order = |a: &str, b: &str| schema_order(&v(a, AtomicType::DateTime), &v(b, AtomicType::DateTime));
        assert_eq!(order("2000-01-15T00:00:00", "2000-02-15T00:00:00"), Some(Ordering::Less));
        assert_eq!(order("2000-01-15T12:00:00", "2000-01-16T12:00:00Z"), Some(Ordering::Less));
        assert_eq!(order("2000-01-01T12:00:00", "1999-12-31T23:00:00Z"), None);
        assert_eq!(order("2000-01-16T12:00:00", "2000-01-15T12:00:00Z"), Some(Ordering::Greater));
    }

    #[test]
    fn keys() {
        let same = |a: (&str, AtomicType), b: (&str, AtomicType)| value_key(&v(a.0, a.1)) == value_key(&v(b.0, b.1));
        use AtomicType::*;
        assert!(same(("1.0", Decimal), ("1", Integer)));
        assert!(!same(("1", Decimal), ("1", Double)));
        assert!(same(("-0", Double), ("0", Double)) && same(("NaN", Double), ("NaN", Double)));
        assert!(!same(("a", String), ("a", AnyUri)));
        assert!(!same(("2000-01-01T00:00:00", DateTime), ("2000-01-01T00:00:00Z", DateTime)));
        assert!(same(("2000-01-01T01:00:00+01:00", DateTime), ("2000-01-01T00:00:00Z", DateTime)));
        assert!(same(("P1D", Duration), ("PT24H", Duration)));
    }

    #[test]
    fn digit_counts() {
        let d = |s: &str| digits(&v(s, AtomicType::Decimal));
        assert_eq!(d("123.45"), (5, 2));
        assert_eq!(d("-0012.500"), (3, 1));
        assert_eq!(d("0"), (1, 0));
        assert_eq!(d("0.001"), (3, 3));
        assert_eq!(d("1000"), (4, 0));
    }
}
