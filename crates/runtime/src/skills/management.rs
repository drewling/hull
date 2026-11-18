use super::{
    BUILTIN_SKILLS, Candidate, SkillDefinitionIdentity, SkillDiagnostic, SkillDiagnosticKind,
    SkillMetadata, SkillRegistry, SkillScope, SkillSourceId, discover_from_root,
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
    let mut candidates = Vec::new();
    let mut diagnostics = Vec::new();
    let mut invalid_definition_names = Vec::new();
    let mut priority = 0;

    for source in roots {
        if let Some(project_root) = &source.project_root
            && hull_store::validate_project_root(project_root).is_err()
        {
            diagnostics.push(incomplete(
                project_root,
                "Project folder changed or is unavailable.",
            ));
            break;
        }
        if source.fixed_project_root
            && source.project_root.as_ref().is_some_and(|root| {
                fs::canonicalize(&source.path).is_ok_and(|path| !path.starts_with(root))
            })
        {
            diagnostics.push(incomplete(
                &source.path,
                "Skill folder resolves outside the registered project.",
            ));
            break;
        }
        if source.registered_custom
            && let Err(message) = registered_root_is_unchanged(&source.path)
        {
            diagnostics.push(incomplete(&source.path, message));
            break;
        }

        let candidate_start = candidates.len();
        let diagnostic_start = diagnostics.len();
        discover_from_root(
            &source.path,
            source.id.clone(),
            source.scope,
            priority,
            directory_limit,
            &mut candidates,
            &mut diagnostics,
            &mut invalid_definition_names,
        );
        if diagnostics[diagnostic_start..]
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
        {
            candidates.truncate(candidate_start);
            break;
        }
        priority += 1;
    }

    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
    {
        candidates.extend(
            BUILTIN_SKILLS
                .iter()
                .map(|(name, description, _)| Candidate {
                    metadata: SkillMetadata {
                        name: (*name).to_owned(),
                        description: (*description).to_owned(),
                        source: PathBuf::from(format!("hull:skill/{name}")),
                        scope: SkillScope::BuiltIn,
                        source_id: SkillSourceId("builtin".to_owned()),
                        definition_hash: None,
                        disable_model_invocation: false,
                        shadowed_sources: Vec::new(),
                    },
                    priority,
                }),
        );
    }
    SkillRegistry::from_candidates(candidates, disabled, diagnostics, invalid_definition_names)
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
