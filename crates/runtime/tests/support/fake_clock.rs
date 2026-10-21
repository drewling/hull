use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A monotonic test clock. Runtime clock-trait adaptation waits for the F1 interface freeze.
#[derive(Clone, Default)]
pub struct FakeClock {
    now: Arc<Mutex<Duration>>,
}

impl FakeClock {
    #[must_use]
    pub fn at(now: Duration) -> Self {
        Self {
            now: Arc::new(Mutex::new(now)),
        }
    }

    #[must_use]
    pub fn now(&self) -> Duration {
        *self.now.lock().expect("fake clock mutex poisoned")
    }

    pub fn advance(&self, by: Duration) -> Duration {
        let mut now = self.now.lock().expect("fake clock mutex poisoned");
        *now += by;
        *now
    }
}
