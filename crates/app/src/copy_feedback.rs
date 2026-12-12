use std::time::Duration;

use gpui::{Context, Task};

/// How long "Copied" stays up before the control returns to its resting label.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// The thing last copied, shown as "Copied" briefly. A second copy replaces the timer; dropping
/// the owner or calling [`CopyFeedback::clear`] cancels it.
pub(crate) struct CopyFeedback<T> {
    copied: Option<T>,
    expiry: Option<Task<()>>,
}

impl<T> Default for CopyFeedback<T> {
    fn default() -> Self {
        Self {
            copied: None,
            expiry: None,
        }
    }
}

impl<T: Copy + 'static> CopyFeedback<T> {
    pub(crate) fn get(&self) -> Option<T> {
        self.copied
    }

    pub(crate) fn clear(&mut self) {
        self.copied = None;
        self.expiry = None;
    }

    pub(crate) fn show<V: 'static>(
        &mut self,
        copied: T,
        reset: impl Fn(&mut V) -> &mut Self + 'static,
        cx: &mut Context<V>,
    ) {
        self.copied = Some(copied);
        self.expiry = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            // The view or window may already be closed.
            view.update(cx, |view, cx| {
                reset(view).copied = None;
                cx.notify();
            })
            .ok();
        }));
    }
}
