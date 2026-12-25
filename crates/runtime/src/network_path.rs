//! Whether the Mac has a working connection, from the system's network path monitor.

use crate::Runtime;
use tokio::sync::watch;

/// The system's answer as it changes, true while it can reach a network. One monitor serves the
/// process and runs until it exits.
#[cfg(target_os = "macos")]
pub(crate) fn system_network_path() -> watch::Receiver<bool> {
    use block2::{Block, RcBlock};
    use dispatch2::{DispatchQueue, DispatchQueueAttr};
    use std::{ffi::c_void, sync::OnceLock};

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: &DispatchQueue);
        fn nw_path_monitor_set_update_handler(
            monitor: *mut c_void,
            handler: &Block<dyn Fn(*mut c_void)>,
        );
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_get_status(path: *mut c_void) -> i32;
    }
    /// `nw_path_status_unsatisfied`. A satisfiable path connects when something asks it to.
    const UNSATISFIED: i32 = 2;

    static PATH: OnceLock<watch::Sender<bool>> = OnceLock::new();
    PATH.get_or_init(|| {
        let (sender, _) = watch::channel(true);
        let update = sender.clone();
        let handler = RcBlock::new(move |path: *mut c_void| {
            // SAFETY: the monitor passes a path that is valid for the length of this call.
            let online = unsafe { nw_path_get_status(path) } != UNSATISFIED;
            update.send_if_modified(|current| std::mem::replace(current, online) != online);
        });
        let queue = DispatchQueue::new("app.hull.network-path", DispatchQueueAttr::SERIAL);
        // SAFETY: the monitor is used only here and never released. It retains the queue and
        // copies the handler, which owns everything it captures.
        unsafe {
            let monitor = nw_path_monitor_create();
            nw_path_monitor_set_queue(monitor, &queue);
            nw_path_monitor_set_update_handler(monitor, &handler);
            nw_path_monitor_start(monitor);
        }
        sender
    })
    .subscribe()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn system_network_path() -> watch::Receiver<bool> {
    watch::channel(true).1
}

impl Runtime {
    /// Keeps runs waiting while `path` is false. The host openers pass the system's network path;
    /// only the first call counts.
    pub fn follow_network(&self, path: watch::Receiver<bool>) {
        if self.inner.network_path.set(path).is_err() {
            tracing::debug!("the network path is already followed");
        }
    }

    /// The path to wait on, only while it is down.
    pub(crate) fn offline_network(&self) -> Option<watch::Receiver<bool>> {
        let path = self.inner.network_path.get()?;
        (!*path.borrow()).then(|| path.clone())
    }
}
