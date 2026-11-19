use super::{
    DiscoverySource, DiscoveryState, SkillDefinitionIdentity, SkillDiagnostic, SkillDiagnosticKind,
    SkillRegistry, SkillScope, SkillSourceId,
};
use std::{fs, path::PathBuf};

pub(crate) struct SkillSourceRoot {
    pub(crate) id: SkillSourceId,
    pub(crate) scope: SkillScope,
    pub(crate) path: PathBuf,
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) fixed_project_root: bool,
    pub(crate) registered_custom: bool,
}

pub(super) fn discover(
    roots: &[SkillSourceRoot],
    disabled: &[SkillDefinitionIdentity],
    directory_limit: usize,
) -> SkillRegistry {
    let mut discovery = DiscoveryState::default();
    let mut priority = 0;

    for source in roots {
        if let Some(diagnostic) = source_validation_issue(source) {
            discovery.diagnostics.push(diagnostic);
            break;
        }
        let context = DiscoverySource {
            id: &source.id,
            scope: source.scope,
            priority,
        };
        let candidate_start = discovery.candidates.len();
        let diagnostic_start = discovery.diagnostics.len();
        discovery.discover_root(&source.path, &context, directory_limit);
        if discovery.has_incomplete_since(diagnostic_start) {
            discovery.candidates.truncate(candidate_start);
            break;
        }
        priority += 1;
    }

    if !discovery.is_incomplete() {
        discovery.append_builtins(priority);
    }
    SkillRegistry::from_candidates(
        discovery.candidates,
        disabled,
        discovery.diagnostics,
        discovery.invalid_definition_names,
    )
}

fn source_validation_issue(source: &SkillSourceRoot) -> Option<SkillDiagnostic> {
    if let Some(project_root) = &source.project_root
        && hull_store::validate_project_root(project_root).is_err()
    {
        return Some(incomplete(
            project_root,
            "Project folder changed or is unavailable.",
        ));
    }
    if source.fixed_project_root
        && source.project_root.as_ref().is_some_and(|root| {
            fs::canonicalize(&source.path).is_ok_and(|path| !path.starts_with(root))
        })
    {
        return Some(incomplete(
            &source.path,
            "Skill folder resolves outside the registered project.",
        ));
    }
    if source.registered_custom
        && let Err(message) = registered_root_is_unchanged(&source.path)
    {
        return Some(incomplete(&source.path, message));
    }
    None
}

fn registered_root_is_unchanged(path: &std::path::Path) -> Result<(), &'static str> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| "Registered skill folder is unavailable.")?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Registered skill folder is no longer a regular directory.");
    }
    let canonical =
        fs::canonicalize(path).map_err(|_| "Registered skill folder is unavailable.")?;
    if canonical != path {
        return Err("Registered skill folder changed location.");
    }
    Ok(())
}

fn incomplete(path: &std::path::Path, message: &str) -> SkillDiagnostic {
    SkillDiagnostic {
        source: path.to_path_buf(),
        message: message.to_owned(),
        kind: SkillDiagnosticKind::IncompleteDiscovery,
    }
}
