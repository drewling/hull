use gpui::{Context, Entity, TestAppContext};
use std::time::{Duration, Instant};

/// Waits for state driven by a real worker while continuing to pump GPUI.
pub(crate) trait RealCondition {
    async fn real_condition<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        timeout: Duration,
        expected: &'static str,
        predicate: impl FnMut(&mut T, &mut Context<T>) -> bool,
    );
}

impl RealCondition for TestAppContext {
    #[expect(
        clippy::disallowed_methods,
        reason = "Real worker-thread state does not advance on the GPUI test executor's simulated timer."
    )]
    async fn real_condition<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        timeout: Duration,
        expected: &'static str,
        mut predicate: impl FnMut(&mut T, &mut Context<T>) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            if entity.update(self, &mut predicate) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for {expected}");
            self.run_until_parked();
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}
