use crate::{ProjectRuntimeContexts, RouteId, Runtime, wake_scan::WAKE_POLL_INTERVAL};
use tokio::sync::oneshot;

/// Supervises independent host and project wake scans until the host signals stop.
/// Admitted dispatches drain before returning.
pub async fn run_wake_consumer(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    host_runtime: Runtime,
    host_route: Option<RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    let (host_stop, host_receiver) = oneshot::channel();
    let host_task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn({
        let runtime = host_runtime.clone();
        async move { runtime.run_host_wakes(host_route, host_receiver).await }
    }));
    run_project_wakes(contexts, &host_runtime, &mut stop).await;
    if host_stop.send(()).is_err() {
        tracing::debug!("host wake consumer already stopped");
    }
    if let Err(error) = host_task.await {
        tracing::error!(%error, "host wake consumer failed");
    }
}

async fn run_project_wakes(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    runtime: &Runtime,
    stop: &mut oneshot::Receiver<()>,
) {
    loop {
        let changed = contexts.changed().notified();
        tokio::pin!(changed);
        let paused_projects = contexts.discover_due_projects().await;
        for context in contexts.opened().await {
            if shutdown_requested(stop) {
                return;
            }
            if !paused_projects.contains(&context.project)
                && runtime
                    .scan_scheduled_wakes(
                        Some(context.project),
                        context.route_settings.default_route,
                        stop,
                    )
                    .await
            {
                return;
            }
        }

        tokio::select! {
            _ = &mut *stop => return,
            () = tokio::time::sleep(WAKE_POLL_INTERVAL) => {},
            () = &mut changed => {},
        }
    }
}

fn shutdown_requested(stop: &mut oneshot::Receiver<()>) -> bool {
    matches!(
        stop.try_recv(),
        Ok(()) | Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    )
}
