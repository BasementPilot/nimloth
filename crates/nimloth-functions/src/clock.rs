//! The current date and time.

use std::sync::{Arc, OnceLock};

use nimloth_xdm::atomic::DateTime;
use nimloth_xdm::{Error, Result};

/// Where the current date and time of an evaluation come from. Clones have the
/// same time.
#[derive(Clone, Debug)]
pub struct Clock(Kind);

#[derive(Clone, Debug)]
enum Kind {
    Fixed(Arc<DateTime>),
    /// The system clock, which is read when the time is needed for the first time.
    System {
        timezone: i16,
        time: Arc<OnceLock<DateTime>>,
    },
    Absent,
}

impl Clock {
    /// The system clock, in a time zone given in minutes east of UTC. It is read
    /// once, as soon as something needs the time, and then stands still (F&O 3.1 §9.2).
    pub fn system(timezone: i16) -> Self {
        Self(Kind::System { timezone, time: Arc::default() })
    }

    /// A clock that shows this time.
    pub fn fixed(time: DateTime) -> Self {
        Self(Kind::Fixed(Arc::new(time)))
    }

    /// The same, but a fixed time without a time zone is one in `timezone`: the current date and time
    /// always have one (XPath 3.1 §2.1.2).
    pub fn in_timezone(self, timezone: i16) -> Self {
        match &self.0 {
            Kind::Fixed(time) if time.timezone().is_none() => {
                time.adjust_timezone_public(Some(timezone), timezone).map_or(self, Self::fixed)
            }
            _ => self,
        }
    }

    /// No clock: what needs the time fails.
    pub fn absent() -> Self {
        Self(Kind::Absent)
    }

    /// Whether there is no clock.
    pub fn is_absent(&self) -> bool {
        matches!(self.0, Kind::Absent)
    }

    /// The current date and time.
    ///
    /// # Errors
    ///
    /// `err:XPDY0002` if there is no clock.
    pub fn now(&self) -> Result<&DateTime> {
        match &self.0 {
            Kind::Fixed(time) => Ok(time),
            Kind::System { timezone, time } => {
                if let Some(time) = time.get() {
                    return Ok(time);
                }
                let read = read_system_clock(*timezone)?;
                Ok(time.get_or_init(|| read))
            }
            Kind::Absent => Err(no_clock()),
        }
    }
}

fn no_clock() -> Error {
    Error::new("XPDY0002", "the current date and time are absent")
}

fn read_system_clock(timezone: i16) -> Result<DateTime> {
    // There the standard library has no clock, and panics.
    if cfg!(all(target_family = "wasm", target_os = "unknown")) {
        return Err(no_clock());
    }
    let since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    // Millisecond precision, as is common for current-dateTime().
    let millis = i128::try_from(since_epoch.as_millis()).unwrap_or(0);
    DateTime::from_unix_seconds(&nimloth_xdm::Decimal::from_parts(millis, 3), timezone)
}
