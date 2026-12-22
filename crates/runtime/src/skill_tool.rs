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
    (name, query, offset): (Option<String>, Option<String>, usize),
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
                query.as_deref(),
                offset,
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

fn load_from_registry(
    registry: &SkillRegistry,
    user_root_missing: bool,
    name: &str,
) -> ToolOutcome {
    let name = name.trim().trim_start_matches('/');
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
        Err(SkillLoadError::NotFound) => unavailable_with_suggestions(registry, name),
        Err(_) => unavailable_with_message("skill is unavailable or cannot be loaded"),
    }
}

pub(super) fn invoke_registry(
    registry: &SkillRegistry,
    user_root_missing: bool,
    name: Option<&str>,
    query: Option<&str>,
    offset: usize,
) -> ToolOutcome {
    if let Some(name) = name {
        return load_from_registry(registry, user_root_missing, name);
    }
    if let Some(query) = query {
        return search_registry(registry, user_root_missing, query);
    }
    let page = registry.list(offset);
    let mut text = String::from(
        "Available skills (metadata only). Call skill with a name to load one explicitly.\n",
    );
    if page.entries.is_empty() {
        text.push_str("No skills found.\n");
    }
    for entry in &page.entries {
        let scope = match entry.scope {
            SkillScope::BuiltIn => "Hull",
            SkillScope::Project => "project",
            SkillScope::User => "user",
        };
        let _format_result = writeln!(text, "- {} [{scope}]: {}", entry.name, entry.description);
    }
    if page.omitted > 0 {
        let _format_result = writeln!(
            text,
            "[{} more skills; call skill with offset {} to continue]",
            page.omitted,
            offset + page.entries.len()
        );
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

fn search_registry(registry: &SkillRegistry, user_root_missing: bool, query: &str) -> ToolOutcome {
    let entries = registry.search(query);
    let mut text = String::from(
        "Matching skills (metadata only). Call skill with an exact name to load one.\n",
    );
    if entries.is_empty() {
        text.push_str("No matching skills found.\n");
    }
    for entry in entries {
        let scope = match entry.scope {
            SkillScope::BuiltIn => "Hull",
            SkillScope::Project => "project",
            SkillScope::User => "user",
        };
        let _format_result = writeln!(text, "- {} [{scope}]: {}", entry.name, entry.description);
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

fn unavailable_with_suggestions(registry: &SkillRegistry, name: &str) -> ToolOutcome {
    let query = name.to_lowercase();
    let matches = registry
        .entries()
        .iter()
        .filter(|entry| !entry.disable_model_invocation)
        .filter(|entry| {
            entry.name.to_lowercase().contains(&query)
                || entry.description.to_lowercase().contains(&query)
        })
        .take(5)
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();
    let message = if matches.is_empty() {
        "This skill is unavailable.".to_owned()
    } else {
        format!(
            "This skill is unavailable. Similar available skills: {}. Call skill with an exact name.",
            matches.join(", ")
        )
    };
    unavailable_with_message(&message)
}

#[cfg(test)]
mod tests;
