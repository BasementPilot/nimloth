//! Formatting numbers, integers and dates with picture strings
//! (F&O 3.1 §4.6, §4.7, §9.8).

mod calendars;
pub(crate) mod datetime;
pub(crate) mod number;
pub(crate) mod numbering;

pub use number::DecimalFormat;
