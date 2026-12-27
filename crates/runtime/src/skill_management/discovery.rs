use super::{
    RegisteredSource, SkillConfiguration, SkillDefinitionStatus, SkillDefinitionView,
    SkillManagementSnapshot, SkillSourceAvailability, SkillSourceKind, SkillSourceScope,
    SkillSourceView,
};
use crate::skills::{
    SkillDefinitionIdentity, SkillDiagnostic, SkillMetadata, SkillRegistry, SkillScope,
    SkillSourceId,
    management::{self, SkillSourceRoot},
    project_folders,
};
use hull_core::ProjectId;
use std::{fs, path::Path};

pub(super) fn source_priority(source_id: &SkillSourceId, roots: &[SkillSourceRoot]) -> usize {
    roots
        .iter()
        .position(|root| &root.id == source_id)
        .unwrap_or(roots.len())
}

pub(super) fn source_views(
    project: Option<ProjectId>,
    configuration: &SkillConfiguration,
    roots: &[SkillSourceRoot],
    diagnostics: &[SkillDiagnostic],
) -> Vec<SkillSourceView> {
    let mut views = Vec::new();
    for root in roots {
        let source = configuration
            .sources
            .iter()
            .find(|source| source.id == root.id);
        let fixed = source.is_none();
        let path = &root.path;
        let incomplete = diagnostics.iter().any(|diagnostic| {
            diagnostic.source == *path
                && diagnostic.kind == crate::skills::SkillDiagnosticKind::IncompleteDiscovery
        });
        let availability = if !path.is_dir() {
            if fixed {
                SkillSourceAvailability::Missing
            } else {
                SkillSourceAvailability::Unavailable
            }
        } else if incomplete {
            SkillSourceAvailability::Incomplete
        } else {
            SkillSourceAvailability::Available
        };
        views.push(SkillSourceView {
            id: root.id.clone(),
            scope: if root.scope == SkillScope::Project {
                project.map(SkillSourceScope::Project)
            } else {
                Some(SkillSourceScope::User)
            },
            path: Some(path.clone()),
            kind: if fixed {
                SkillSourceKind::Fixed
            } else {
                SkillSourceKind::Custom
            },
            availability,
            can_unregister: !fixed,
        });
    }
    views.push(SkillSourceView {
        id: SkillSourceId("builtin".to_owned()),
        scope: None,
        path: None,
        kind: SkillSourceKind::BuiltIn,
        availability: SkillSourceAvailability::Available,
        can_unregister: false,
    });
    views
}

pub(super) fn source_roots(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> Vec<SkillSourceRoot> {
    let mut roots = Vec::new();
    if let (Some(project), Some(project_root)) = (project, project_root) {
        append_fixed_roots(
            &mut roots,
            SkillScope::Project,
            project_root,
            Some(project),
            &configuration.sources,
        );
    }
    roots.extend(configuration.sources.iter().filter_map(|source| {
        let SkillSourceScope::Project(source_project) = source.scope else {
            return None;
        };
        (Some(source_project) == project).then(|| custom_root(source, project_root))
    }));
    if let Some(user_root) = user_root {
        let canonical_user_root =
            fs::canonicalize(user_root).unwrap_or_else(|_| user_root.to_path_buf());
        append_fixed_roots(
            &mut roots,
            SkillScope::User,
            &canonical_user_root,
            None,
            &[],
        );
    }
    roots.extend(
        configuration
            .sources
            .iter()
            .filter(|source| source.scope == SkillSourceScope::User)
            .map(|source| custom_root(source, None)),
    );
    roots
}

pub(super) fn definition_view(
    metadata: &SkillMetadata,
    registry: &SkillRegistry,
    disabled_identities: &[SkillDefinitionIdentity],
    roots: &[SkillSourceRoot],
    discovery_complete: bool,
) -> SkillDefinitionView {
    let identity = metadata.identity();
    let disabled = disabled_identities.contains(&identity);
    let effective = registry
        .entries()
        .iter()
        .find(|candidate| candidate.name == metadata.name);
    let status = if disabled {
        SkillDefinitionStatus::Disabled
    } else if !discovery_complete {
        SkillDefinitionStatus::Indeterminate
    } else if effective.is_some_and(|candidate| candidate.identity() == identity) {
        SkillDefinitionStatus::Active
    } else {
        SkillDefinitionStatus::Shadowed
    };
    let effective_identity = if discovery_complete {
        effective.map(SkillMetadata::identity)
    } else {
        None
    };
    let shadowed_by = if status == SkillDefinitionStatus::Shadowed {
        effective.map(|candidate| candidate.source_id.clone())
    } else {
        None
    };
    let shadowed_by_if_enabled = if status == SkillDefinitionStatus::Disabled && discovery_complete
    {
        effective
            .filter(|candidate| {
                source_priority(&candidate.source_id, roots)
                    < source_priority(&metadata.source_id, roots)
            })
            .map(|candidate| candidate.source_id.clone())
    } else {
        None
    };
    let would_be_active = status == SkillDefinitionStatus::Disabled
        && discovery_complete
        && shadowed_by_if_enabled.is_none();
    SkillDefinitionView {
        identity,
        source_id: metadata.source_id.clone(),
        name: metadata.name.clone(),
        description: metadata.description.clone(),
        status,
        revision: metadata.definition_hash.clone(),
        effective_same_name: effective_identity,
        shadowed_by,
        shadowed_by_if_enabled,
        would_be_active,
        can_delete: metadata.scope != SkillScope::BuiltIn && !metadata.linked,
        can_disable: true,
        github: None,
    }
}

fn custom_root(source: &RegisteredSource, project_root: Option<&Path>) -> SkillSourceRoot {
    SkillSourceRoot {
        id: source.id.clone(),
        scope: match source.scope {
            SkillSourceScope::User => SkillScope::User,
            SkillSourceScope::Project(_) => SkillScope::Project,
        },
        path: source.canonical_root.clone(),
        project_root: matches!(source.scope, SkillSourceScope::Project(_))
            .then(|| project_root.map(Path::to_path_buf))
            .flatten(),
        fixed_project_root: false,
        registered_custom: true,
    }
}

fn append_fixed_roots(
    roots: &mut Vec<SkillSourceRoot>,
    scope: SkillScope,
    parent: &Path,
    project: Option<ProjectId>,
    added: &[RegisteredSource],
) {
    let folders = match scope {
        SkillScope::Project => project_folders(parent),
        _ => vec![parent.to_path_buf()],
    };
    for folder in folders {
        // Empty for the project or home folder itself.
        let repository = folder.strip_prefix(parent).unwrap_or(&folder);
        for (label, relative) in [("agents", ".agents/skills"), ("claude", ".claude/skills")] {
            let path = folder.join(relative);
            let nested = !repository.as_os_str().is_empty();
            // The top folders are always listed; a repository's only once it has them, and only
            // inside the project: one linking out would leave the whole discovery incomplete.
            if nested
                && !fs::canonicalize(&path).is_ok_and(|resolved| {
                    fs::canonicalize(parent).is_ok_and(|root| resolved.starts_with(root))
                })
            {
                continue;
            }
            // A repository folder the user already added keeps that source's ID, so what they
            // turned off stays off.
            if nested
                && fs::canonicalize(&path).is_ok_and(|resolved| {
                    added.iter().any(|source| source.canonical_root == resolved)
                })
            {
                continue;
            }
            let label = if nested {
                format!("{}:{label}", repository.display())
            } else {
                label.to_owned()
            };
            roots.push(SkillSourceRoot {
                id: SkillSourceId(match project {
                    Some(project) => format!("fixed:project:{project}:{label}"),
                    None => format!("fixed:user:{label}"),
                }),
                scope,
                path,
                project_root: (scope == SkillScope::Project).then(|| parent.to_path_buf()),
                fixed_project_root: scope == SkillScope::Project,
                registered_custom: false,
            });
        }
    }
}

pub(super) fn snapshot(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> SkillManagementSnapshot {
    let roots = source_roots(project, project_root, user_root, configuration);
    let registry = management::discover(&roots, &configuration.disabled, 512);
    let discovery_complete = !registry.diagnostics().iter().any(|diagnostic| {
        diagnostic.kind == crate::skills::SkillDiagnosticKind::IncompleteDiscovery
    });
    let sources = source_views(project, configuration, &roots, registry.diagnostics());
    let definitions = registry
        .definitions()
        .iter()
        .map(|metadata| {
            let mut view = definition_view(
                metadata,
                &registry,
                &configuration.disabled,
                &roots,
                discovery_complete,
            );
            if let SkillDefinitionIdentity::File { canonical_path, .. } = &view.identity {
                view.github = configuration
                    .github_installs
                    .iter()
                    .find(|install| Some(install.path.as_path()) == canonical_path.parent())
                    .cloned();
            }
            view
        })
        .collect();
    SkillManagementSnapshot {
        sources,
        definitions,
        diagnostics: registry.diagnostics().to_vec(),
        discovery_complete,
    }
}

pub(super) fn discover_registry(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> SkillRegistry {
    management::discover(
        &source_roots(project, project_root, user_root, configuration),
        &configuration.disabled,
        512,
    )
}
