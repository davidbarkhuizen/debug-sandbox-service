//! The time by which contexts grow old, and `connect` waits. Tests can move it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, Default)]
pub struct Clock {
    /// In milliseconds.
    ahead: Arc<AtomicU64>,
}

impl Clock {
    pub fn now(&self) -> Instant {
        Instant::now() + self.ahead()
    }

    /// The time of the calendar.
    pub fn today(&self) -> SystemTime {
        SystemTime::now() + self.ahead()
    }

    fn ahead(&self) -> Duration {
        Duration::from_millis(self.ahead.load(Ordering::Relaxed))
    }

    /// Only for tests.
    pub fn move_on(&self, time: Duration) {
        let time = u64::try_from(time.as_millis()).unwrap_or(0);
        self.ahead.fetch_add(time, Ordering::Relaxed);
    }
}
