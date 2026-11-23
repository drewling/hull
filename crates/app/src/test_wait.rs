use gpui::{Context, Entity, TestAppContext};
use std::time::{Duration, Instant};

/// Waits up to GPUI's default three seconds for state from a real worker.
pub(crate) trait RealCondition {
    async fn real_condition<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        expected: &'static str,
        predicate: impl FnMut(&mut T, &mut Context<T>) -> bool,
    );

    async fn real_condition_for<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        timeout: Duration,
        expected: &'static str,
        predicate: impl FnMut(&mut T, &mut Context<T>) -> bool,
    );
}

impl RealCondition for TestAppContext {
    async fn real_condition<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        expected: &'static str,
        predicate: impl FnMut(&mut T, &mut Context<T>) -> bool,
    ) {
        self.real_condition_for(entity, Duration::from_secs(3), expected, predicate)
            .await;
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "Real worker-thread state does not advance on the GPUI test executor's simulated timer."
    )]
    async fn real_condition_for<T: 'static>(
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
