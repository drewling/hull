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

pub(super) fn invoke_registry(
    registry: &SkillRegistry,
    user_root_missing: bool,
    name: Option<&str>,
) -> ToolOutcome {
    if let Some(name) = name {
        return load_from_registry(registry, user_root_missing, name);
    }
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
    crate::tools::tool_success(text)
}

fn unavailable_with_message(message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: "skill_unavailable".into(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests;
