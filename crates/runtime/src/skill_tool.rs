use std::future::Future;

use hull_core::{ContentBlock, ToolOutcome};
use tokio_util::sync::CancellationToken;

use crate::skills::{SkillListCursorError, SkillRegistry, SkillScope};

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

pub(super) fn invoke(
    project_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
    name: Option<&str>,
    cursor: Option<&str>,
) -> ToolOutcome {
    match (name, cursor) {
        (Some(name), None) => load(project_root, user_root, name),
        (None, cursor) => list(project_root, user_root, cursor),
        (Some(_), Some(_)) => ToolOutcome::Error {
            code: "invalid_skill_request".into(),
            message: "Use either a skill name to load or a cursor to continue listing, not both."
                .into(),
        },
    }
}

pub(super) fn list(
    project_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
    cursor: Option<&str>,
) -> ToolOutcome {
    let registry = SkillRegistry::discover(project_root, user_root);
    let page = match registry.list_page(cursor) {
        Ok(page) => page,
        Err(SkillListCursorError) => {
            return ToolOutcome::Error {
                code: "invalid_skill_cursor".into(),
                message:
                    "The skill listing cursor is invalid. Restart the listing without a cursor."
                        .into(),
            };
        }
    };

    let mut text = String::from(
        "Available skills (metadata only). Call skill with a name to load one explicitly.\n",
    );
    if page.entries.is_empty() {
        text.push_str("No skills found after this cursor.\n");
    }
    for entry in page.entries {
        let scope = match entry.scope {
            SkillScope::Project => "project",
            SkillScope::User => "user",
        };
        text.push_str(&format!(
            "- {} [{scope}]: {}\n",
            entry.name, entry.description
        ));
    }
    if let Some(cursor) = page.next_cursor {
        text.push_str(&format!(
            "Continue with cursor `{cursor}` to see the next page.\n"
        ));
    }
    if page.discovery_incomplete {
        text.push_str(
            "Discovery is incomplete. Some skill sources could not be fully inspected, so additional skills may be missing; treat this listing as partial.\n",
        );
    }
    if user_root.is_none() {
        text.push_str("User-level skills are unavailable because HOME is not set.\n");
    }

    ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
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

    #[test]
    fn skill_listing_dispatch_pages_visible_precedence_and_rejects_bad_requests() {
        let project = tempfile::tempdir().expect("temporary project root");
        let user = tempfile::tempdir().expect("temporary user root");
        let project = project.path();
        let user = user.path();

        assert!(
            success_text(invoke(Some(project), Some(user), None, None))
                .contains("No skills found after this cursor.")
        );

        for index in 0..16 {
            write_skill(
                project,
                &format!("skill-{index:02}"),
                &format!("Project skill {index}."),
                false,
            );
        }
        write_skill(project, "skill-disabled", "Disabled skill.", true);
        write_skill(project, "skill-shadowed", "Project definition wins.", false);
        write_skill(
            user,
            "skill-shadowed",
            "User definition is shadowed.",
            false,
        );

        let first = success_text(invoke(Some(project), Some(user), None, None));
        assert!(first.contains("skill-00 [project]"));
        assert!(first.contains("skill-15 [project]"));
        assert!(!first.contains("skill-disabled"));
        assert!(!first.contains("skill-shadowed"));
        let cursor = first
            .split("Continue with cursor `")
            .nth(1)
            .and_then(|tail| tail.split('`').next())
            .expect("first page should provide a continuation cursor");
        assert_eq!(cursor, "skill-15");

        let second = success_text(invoke(Some(project), Some(user), None, Some(cursor)));
        assert!(second.contains("skill-shadowed [project]: Project definition wins."));
        assert!(!second.contains("User definition is shadowed."));
        assert!(!second.contains("skill-disabled"));
        assert!(!second.contains("Continue with cursor"));

        assert!(matches!(
            invoke(Some(project), Some(user), None, Some("invalid/cursor")),
            ToolOutcome::Error { code, .. } if code == "invalid_skill_cursor"
        ));
        assert!(matches!(
            invoke(Some(project), Some(user), Some("skill-00"), Some("skill-15")),
            ToolOutcome::Error { code, .. } if code == "invalid_skill_request"
        ));
    }

    fn success_text(outcome: ToolOutcome) -> String {
        match outcome {
            ToolOutcome::Success { content } => match content.as_slice() {
                [ContentBlock::Text { text }] => text.clone(),
                _ => panic!("skill listing should return one text block"),
            },
            other => panic!("expected successful skill listing, got {other:?}"),
        }
    }

    fn write_skill(root: &std::path::Path, name: &str, description: &str, disabled: bool) {
        let directory = root.join(".agents/skills").join(name);
        fs::create_dir_all(&directory).expect("create skill directory");
        fs::write(
            directory.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: {description}\ndisable-model-invocation: {disabled}\n---\nBody for {name}."
            ),
        )
        .expect("write skill definition");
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
            runtime.inner.store_workers.in_flight(),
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
