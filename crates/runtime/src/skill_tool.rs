use std::future::Future;

use hull_core::{ContentBlock, ToolOutcome};
use tokio_util::sync::CancellationToken;

use crate::skills::SkillRegistry;

pub(super) async fn dispatch<F>(cancellation: CancellationToken, work: F) -> ToolOutcome
where
    F: Future<Output = Result<ToolOutcome, crate::RuntimeError>>,
{
    tokio::select! {
        biased;
        () = cancellation.cancelled() => ToolOutcome::Cancelled,
        result = work => result.unwrap_or_else(|_| unavailable()),
    }
}

pub(super) fn load(
    project_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
    name: &str,
) -> ToolOutcome {
    let registry = SkillRegistry::discover(project_root, user_root);
    match registry.load_for_model(name) {
        Ok(skill) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("# {}\n\n{}", skill.metadata.name, skill.body),
            }],
        },
        Err(_) if user_root.is_none() && !registry.entries().iter().any(|entry| entry.name == name) => {
            ToolOutcome::Error {
                code: "skill_unavailable".into(),
                message: "Could not find this skill in the project. User-level skills are unavailable because HOME is not set; set HOME to enable them.".into(),
            }
        }
        Err(_) => unavailable(),
    }
}

fn unavailable() -> ToolOutcome {
    ToolOutcome::Error {
        code: "skill_unavailable".into(),
        message: "skill is unavailable or cannot be loaded".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, future};

    use super::*;
    use crate::ShutdownMode;

    #[test]
    fn missing_home_keeps_project_skills_available_and_explains_missing_user_skills() {
        let root = tempfile::tempdir().expect("temporary skill root");
        let skill_dir = root.path().join(".agents/skills/project-review");
        fs::create_dir_all(&skill_dir).expect("create project skill");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: project-review\ndescription: Review this project.\n---\nProject skill body.",
        )
        .expect("write project skill");

        assert!(matches!(
            load(Some(root.path()), None, "project-review"),
            ToolOutcome::Success { .. }
        ));
        assert_eq!(
            load(Some(root.path()), None, "personal-review"),
            ToolOutcome::Error {
                code: "skill_unavailable".into(),
                message: "Could not find this skill in the project. User-level skills are unavailable because HOME is not set; set HOME to enable them.".into(),
            }
        );
    }

    #[tokio::test]
    async fn cancelled_skill_dispatch_does_not_wait_for_blocking_work() {
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let outcome = dispatch(
            cancellation,
            future::pending::<Result<ToolOutcome, crate::RuntimeError>>(),
        )
        .await;

        assert_eq!(outcome, ToolOutcome::Cancelled);
    }

    #[tokio::test]
    async fn cancellation_interrupts_waiting_for_skill_worker() {
        let cancellation = CancellationToken::new();
        let worker_started = tokio::sync::oneshot::channel();
        let (worker_started_tx, worker_started_rx) = worker_started;
        let cancellation_for_task = cancellation.clone();
        let task = tokio::spawn(async move {
            dispatch(cancellation_for_task, async move {
                let _ = worker_started_tx.send(());
                future::pending::<Result<ToolOutcome, crate::RuntimeError>>().await
            })
            .await
        });

        worker_started_rx
            .await
            .expect("work future should be polled");
        cancellation.cancel();

        assert_eq!(
            task.await.expect("dispatch task should finish"),
            ToolOutcome::Cancelled
        );
    }

    #[tokio::test]
    async fn cancelled_skill_worker_stays_accounted_until_shutdown_drain() {
        let root = tempfile::tempdir().expect("temporary runtime root");
        let runtime = crate::Runtime::new(
            crate::Store::open(root.path().join("store.sqlite")).expect("open test store"),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .expect("construct runtime");
        let cancellation = CancellationToken::new();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let runtime_for_work = runtime.clone();
        let cancellation_for_dispatch = cancellation.clone();
        let dispatch_task = tokio::spawn(async move {
            dispatch(
                cancellation_for_dispatch,
                runtime_for_work.blocking_call(move || {
                    let _ = started_tx.send(());
                    release_rx
                        .blocking_recv()
                        .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
                    Ok(ToolOutcome::Success {
                        content: Vec::new(),
                    })
                }),
            )
            .await
        });

        started_rx.await.expect("blocking worker should start");
        cancellation.cancel();
        assert_eq!(
            dispatch_task.await.expect("dispatch should return"),
            ToolOutcome::Cancelled
        );
        assert_eq!(
            runtime
                .inner
                .in_flight_store_calls
                .load(std::sync::atomic::Ordering::Acquire),
            1,
            "the blocking worker must stay tracked after its async waiter is cancelled"
        );

        let shutdown_runtime = runtime.clone();
        let shutdown =
            tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
        tokio::task::yield_now().await;
        assert!(
            !shutdown.is_finished(),
            "shutdown must wait for the tracked blocking worker"
        );
        let _ = release_tx.send(());
        shutdown
            .await
            .expect("shutdown task should finish")
            .expect("shutdown should drain");
    }
}
