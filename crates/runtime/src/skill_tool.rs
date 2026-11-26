use std::{fmt::Write as _, future::Future};

use hull_core::{ContentBlock, ToolOutcome};
use tokio_util::sync::CancellationToken;

use crate::skills::{SkillLoadError, SkillRegistry, SkillScope};

pub(super) async fn configured(
    runtime: &crate::Runtime,
    roots: (
        Option<hull_core::ProjectId>,
        Option<std::path::PathBuf>,
        Option<std::path::PathBuf>,
    ),
    name: Option<String>,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let (project, project_root, user_root) = roots;
    let config_path = crate::skill_management::configuration_path(&runtime.inner.artifact_root);
    let config_lock = std::sync::Arc::clone(&runtime.inner.skill_config_lock);
    dispatch(
        cancellation,
        runtime.blocking_call(move || {
            let _guard = config_lock
                .lock()
                .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
            let registry = crate::skill_management::configured_registry(
                &config_path,
                project,
                project_root.as_deref(),
                user_root.as_deref(),
            )?;
            Ok(invoke_registry(
                &registry,
                user_root.is_none(),
                name.as_deref(),
            ))
        }),
    )
    .await
}

pub(super) async fn dispatch<F>(cancellation: CancellationToken, work: F) -> ToolOutcome
where
    F: Future<Output = Result<ToolOutcome, crate::RuntimeError>>,
{
    tokio::select! {
        biased;
        () = cancellation.cancelled() => ToolOutcome::Cancelled,
        result = work => result.unwrap_or_else(|_| {
            unavailable_with_message("skill is unavailable or cannot be loaded")
        }),
    }
}

#[cfg(test)]
pub(super) fn load(
    project_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
    name: &str,
) -> ToolOutcome {
    let registry = SkillRegistry::discover(project_root, user_root);
    load_from_registry(&registry, user_root.is_none(), name)
}

#[cfg(test)]
pub(super) fn invoke(
    project_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
    name: Option<&str>,
) -> ToolOutcome {
    let registry = SkillRegistry::discover(project_root, user_root);
    invoke_registry(&registry, user_root.is_none(), name)
}

pub(super) fn invoke_registry(
    registry: &SkillRegistry,
    user_root_missing: bool,
    name: Option<&str>,
) -> ToolOutcome {
    match name {
        Some(name) => load_from_registry(registry, user_root_missing, name),
        None => list_from_registry(registry, user_root_missing),
    }
}

fn load_from_registry(
    registry: &SkillRegistry,
    user_root_missing: bool,
    name: &str,
) -> ToolOutcome {
    match registry.load_for_model(name) {
        Ok(skill) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("# {}\nSource: {}\n\n{}", skill.metadata.name, skill.metadata.source.display(), skill.body),
            }],
        },
        Err(SkillLoadError::Disabled) => unavailable_with_message("This skill is disabled for model invocation."),
        Err(SkillLoadError::InvalidDefinition) => unavailable_with_message("This skill has an invalid definition and cannot be loaded."),
        Err(SkillLoadError::NotFound)
            if user_root_missing && !registry.entries().iter().any(|entry| entry.name == name) =>
        {
            ToolOutcome::Error {
                code: "skill_unavailable".into(),
                message: "Could not find this skill in the project. User-level skills are unavailable because HOME is not set; set HOME to enable them.".into(),
            }
        }
        Err(_) => unavailable_with_message("skill is unavailable or cannot be loaded"),
    }
}

fn list_from_registry(registry: &SkillRegistry, user_root_missing: bool) -> ToolOutcome {
    let page = registry.list();
    let mut text = String::from(
        "Available skills (metadata only). Call skill with a name to load one explicitly.\n",
    );
    if page.entries.is_empty() {
        text.push_str("No skills found.\n");
    }
    for entry in page.entries {
        let scope = match entry.scope {
            SkillScope::BuiltIn => "Hull",
            SkillScope::Project => "project",
            SkillScope::User => "user",
        };
        let _format_result = writeln!(text, "- {} [{scope}]: {}", entry.name, entry.description);
    }
    if page.omitted > 0 {
        let _format_result = writeln!(text, "[{} more skills omitted]", page.omitted);
    }
    if page.discovery_incomplete {
        text.push_str(
            "Discovery is incomplete. Some skill sources could not be fully inspected, so additional skills may be missing; treat this listing as partial.\n",
        );
    }
    if user_root_missing {
        text.push_str("Fixed user-level skill folders are unavailable because HOME is not set; registered custom sources remain available.\n");
    }
    ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
    }
}

fn unavailable_with_message(message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: "skill_unavailable".into(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, future};

    use super::*;
    use crate::{ShutdownMode, tests::canonical_tempfile as tempfile};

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
    fn skill_unavailable_explains_disabled_and_invalid_definitions_without_leaking_content() {
        let project = tempfile::tempdir().expect("temporary project root");
        let user = tempfile::tempdir().expect("temporary user root");
        let disabled = project.path().join(".agents/skills/disabled");
        let invalid = project.path().join(".agents/skills/beta");
        fs::create_dir_all(&disabled).expect("create disabled skill");
        fs::create_dir_all(&invalid).expect("create invalid skill");
        fs::write(
            disabled.join("SKILL.md"),
            "---\nname: disabled\ndescription: Disabled skill.\ndisable-model-invocation: true\n---\nprivate disabled body",
        )
        .expect("write disabled skill");
        fs::write(
            invalid.join("SKILL.md"),
            "---\nname: beta\ndescription: [unclosed\n---\nprivate invalid body",
        )
        .expect("write invalid skill");

        let disabled = load(Some(project.path()), Some(user.path()), "disabled");
        let invalid = load(Some(project.path()), Some(user.path()), "beta");

        for outcome in [&disabled, &invalid] {
            let ToolOutcome::Error { code, message } = outcome else {
                panic!("expected a skill load error, got {outcome:?}");
            };
            assert_eq!(code, "skill_unavailable");
            assert!(!message.contains("private"));
            assert!(!message.contains("SKILL.md"));
        }
        let ToolOutcome::Error { message, .. } = disabled else {
            unreachable!();
        };
        assert!(message.contains("disabled for model invocation"));
        let ToolOutcome::Error { message, .. } = invalid else {
            unreachable!();
        };
        assert!(message.contains("invalid definition"));
    }

    #[test]
    fn skill_listing_shows_visible_precedence_and_notes_omitted_skills() {
        let project = tempfile::tempdir().expect("temporary project root");
        let user = tempfile::tempdir().expect("temporary user root");
        let project = project.path();
        let user = user.path();

        let builtins = success_text(invoke(Some(project), Some(user), None));
        assert!(builtins.contains("hull-team [Hull]"));
        assert!(builtins.contains("hull-work [Hull]"));
        assert!(builtins.contains("hull-questions [Hull]"));

        for index in 0..52 {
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

        let listing = success_text(invoke(Some(project), Some(user), None));
        assert!(listing.contains("skill-00 [project]"));
        assert!(!listing.contains("skill-disabled"));
        assert!(!listing.contains("User definition is shadowed."));
        assert!(listing.contains("[6 more skills omitted]"));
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
                let _test_result = worker_started_tx.send(());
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
                    let _test_result = started_tx.send(());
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
            runtime.inner.store_workers.len(),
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
        let _test_result = release_tx.send(());
        shutdown
            .await
            .expect("shutdown task should finish")
            .expect("shutdown should drain");
    }
}
