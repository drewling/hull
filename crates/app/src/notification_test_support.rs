use std::time::{Duration, Instant};

use futures_util::{StreamExt as _, future::Either};
use gpui::{Context, Entity, TestAppContext};

pub(crate) async fn wait_for_view<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
    timeout: Duration,
    mut check: impl FnMut(&mut T, &mut Context<T>) -> Result<(), String>,
) {
    let mut notifications = cx.notifications(entity);
    let deadline = Instant::now() + timeout;
    loop {
        let status = match entity.update(cx, &mut check) {
            Ok(()) => return,
            Err(status) => status,
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "view did not settle: {status}");
            // GPUI panics after parking for 15 seconds, even with a later test deadline.
            // Wake its scheduler without checking view state until a notification arrives.
            let timer = cx.executor().timer(remaining.min(Duration::from_secs(10)));
            match futures_util::future::select(Box::pin(notifications.next()), Box::pin(timer))
                .await
            {
                Either::Left((notification, _)) => {
                    assert!(
                        notification.is_some(),
                        "view dropped while waiting: {status}"
                    );
                    break;
                }
                Either::Right(_) => {}
            }
        }
    }
}
