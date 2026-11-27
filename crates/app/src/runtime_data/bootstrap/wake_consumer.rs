use super::{Runtime, project_contexts::ProjectRuntimeContexts};
use std::time::Duration;
use tokio::sync::oneshot;
#[cfg(test)]
mod tests;

const WAKE_POLL_INTERVAL: Duration = Duration::from_secs(5);

pub(super) async fn run(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    host_runtime: Runtime,
    host_route: Option<hull_runtime::RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    let (host_stop, host_receiver) = oneshot::channel();
    let host_task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(run_host_wakes(
        host_runtime.clone(),
        host_route,
        host_receiver,
    )));
    run_project_wakes(contexts, &host_runtime, &mut stop).await;
    if host_stop.send(()).is_err() {
        tracing::debug!("host wake consumer already stopped");
    }
    if let Err(error) = host_task.await {
        tracing::error!(%error, "host wake consumer failed");
    }
}

async fn run_host_wakes(
    runtime: Runtime,
    route: Option<hull_runtime::RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    loop {
        if runtime
            .scan_scheduled_wakes(None, route.clone(), &mut stop)
            .await
        {
            return;
        }
        tokio::select! {
            _ = &mut stop => return,
            () = tokio::time::sleep_until(tokio::time::Instant::now() + WAKE_POLL_INTERVAL) => {},
        }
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
