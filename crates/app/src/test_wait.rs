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

/// Click the thumbnail and dismiss the lightbox before interacting with the next row.
pub(crate) async fn open_and_close_image(
    window: &mut gpui::VisualTestContext,
    thumbnail: gpui::Bounds<gpui::Pixels>,
) -> gpui::Bounds<gpui::Pixels> {
    window.simulate_click(thumbnail.center(), gpui::Modifiers::default());
    let mut opened = None;
    for _ in 0..120 {
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        opened = window.debug_bounds("transcript-lightbox");
        if opened.is_some() {
            break;
        }
        window.executor().timer(Duration::from_millis(16)).await;
    }
    let bounds = opened.expect("clicking the thumbnail opens the image");
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(!window.update(gpui_component::WindowExt::has_active_dialog));
    // The closing lightbox covers the window until its exit finishes.
    window.executor().timer(Duration::from_millis(500)).await;
    bounds
}
