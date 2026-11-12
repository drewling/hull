use std::time::{Duration, Instant};

use futures_util::{StreamExt as _, future::Either};
use gpui::{Context, Entity, TestAppContext, VisualTestContext};

pub(crate) async fn wait_for_view<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
    timeout: Duration,
    mut check: impl FnMut(&mut T, &mut Context<T>) -> bool,
) {
    let mut notifications = cx.notifications(entity);
    let deadline = Instant::now() + timeout;
    loop {
        if entity.update(cx, &mut check) {
            return;
        }
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "view did not settle");
            // Wake GPUI before its parking limit without polling the view state.
            let timer = cx.executor().timer(remaining.min(Duration::from_secs(10)));
            match futures_util::future::select(Box::pin(notifications.next()), Box::pin(timer))
                .await
            {
                Either::Left((notification, _)) => {
                    assert!(notification.is_some(), "view dropped while waiting");
                    break;
                }
                Either::Right(_) => {}
            }
        }
    }
}

pub(crate) async fn wait_for_rendered_view<T: 'static>(
    window: &mut VisualTestContext,
    entity: &Entity<T>,
    timeout: Duration,
    mut check: impl FnMut(&[gpui_kit::base::test_support::ElementSnapshot]) -> bool,
) -> Vec<gpui_kit::base::test_support::ElementSnapshot> {
    let mut notifications = window.notifications(entity);
    let deadline = Instant::now() + timeout;
    loop {
        let snapshots = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
        });
        if check(&snapshots) {
            return snapshots;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "view did not render the expected snapshot"
        );
        let timer = window.executor().timer(remaining);
        match futures_util::future::select(Box::pin(notifications.next()), Box::pin(timer)).await {
            Either::Left((notification, _)) => {
                assert!(notification.is_some(), "view dropped while waiting");
            }
            Either::Right(_) => {}
        }
    }
}
