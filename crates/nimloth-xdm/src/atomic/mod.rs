//! Atomic values and the built-in atomic type hierarchy.
//!
//! Specification references:
//! * XDM 3.1 §2.7 (atomic values) and §2.7.4 (built-in types),
//! * F&O 3.1 §19 (casting) and §4 (numeric operators),
//! * XML Schema 1.1 Part 2 (lexical spaces).

mod arith;
mod bigint;
mod binary;
mod cast;
mod compare;
mod datetime;
mod decimal;
mod duration;
mod format;
mod integer;
mod types;
mod value;

pub use arith::{ArithmeticOp, arithmetic, common_numeric_type, negate, round_half_up};
pub use cast::{cast, cast_from_str, cast_string_to_qname};
pub use compare::{ComparisonOp, compare, value_compare, values_equal_for_grouping};
pub use datetime::{DateTime, civil_from_days, days_from_civil, days_in_month, format_timezone, is_leap};
pub use decimal::{Decimal, DecimalParseError, RoundingMode};
pub use duration::Duration;
pub use format::{format_double, format_float, parse_double_lexical};
pub use integer::Integer;
pub use types::{ALL_TYPES, AtomicType};
pub use value::AtomicValue;
