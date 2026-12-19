//! Skill preparation keeps filesystem traversal off async executor threads.

use crate::{Runtime, ToolRegistration};
use hull_core::ProjectId;
use std::sync::Arc;

impl Runtime {
    pub(super) async fn project_skill_registration(
        &self,
        project: ProjectId,
    ) -> Option<ToolRegistration> {
        let registration = self
            .inner
            .project_host_contexts
            .read()
            .ok()
            .and_then(|contexts| {
                contexts
                    .get(&project)
                    .and_then(|context| context.tools.get("skill").cloned())
            })
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(Some(project), "skill".to_owned()))
                    .cloned()
            })
            .or_else(|| self.inner.tools.get(&(None, "skill".to_owned())).cloned())
            .or_else(|| {
                self.inner
                    .tools
                    .values()
                    .find(|registration| registration.skill_user_root.is_some())
                    .cloned()
            })?;
        if self
            .inner
            .project_host_contexts
            .read()
            .is_ok_and(|contexts| contexts.contains_key(&project))
            || self
                .inner
                .tools
                .contains_key(&(Some(project), "skill".to_owned()))
        {
            return Some(registration);
        }
        let registered_user_root = registration.skill_user_root.clone()?;
        let user_root = registered_user_root.or_else(|| {
            self.inner
                .shell_environment
                .current()
                .and_then(|environment| environment.user_root().map(std::path::PathBuf::from))
        });
        let root = self
            .project_roster_internal(project, 1)
            .await
            .ok()?
            .project
            .root;
        self.blocking_call(move || {
            Ok(hull_store::validate_project_root(&root)
                .ok()
                .map(|()| ToolRegistration::skill_with_scope(Some(project), user_root)))
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn skill_model_index(&self, project: Option<ProjectId>) -> Option<String> {
        self.with_skill_registry(project, |registry, user_root_missing| {
            let mut index = registry.model_index();
            if user_root_missing {
                index.push_str(
                    "\nFixed user-level skill folders are unavailable because HOME is not set; registered custom sources remain available.\n",
                );
            }
            index
        })
        .await
    }

    /// The first installed skill a message names as a `/name` word, when the model may load it. A URL
    /// path is not a word of its own, so it never counts.
    pub(super) async fn invoked_skill(
        &self,
        project: Option<ProjectId>,
        text: &str,
    ) -> Option<String> {
        let words = text
            .split_whitespace()
            .filter_map(|word| word.strip_prefix('/'))
            .map(|word| word.trim_end_matches(|c: char| c.is_ascii_punctuation() && c != '_'))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        // A plain message names no skill, so it never touches the registry.
        if words.is_empty() {
            return None;
        }
        self.with_skill_registry(project, move |registry, _| {
            words.into_iter().find(|name| {
                registry
                    .entries()
                    .iter()
                    .any(|entry| entry.name == *name && !entry.disable_model_invocation)
            })
        })
        .await
        .flatten()
    }

    async fn with_skill_registry<T: Send + 'static>(
        &self,
        project: Option<ProjectId>,
        read: impl FnOnce(&crate::skills::SkillRegistry, bool) -> T + Send + 'static,
    ) -> Option<T> {
        let (registration, project_root) = match project {
            Some(project) => (
                self.project_skill_registration(project).await?,
                Some(
                    self.project_roster_internal(project, 1)
                        .await
                        .ok()?
                        .project
                        .root,
                ),
            ),
            None => (
                self.inner.tools.get(&(None, "skill".to_owned())).cloned()?,
                None,
            ),
        };
        let registered_user_root = registration.skill_user_root.clone()?;
        let user_root = registered_user_root.or_else(|| {
            self.inner
                .shell_environment
                .current()
                .and_then(|environment| environment.user_root().map(std::path::PathBuf::from))
        });
        let config_path = crate::skill_management::configuration_path(&self.inner.artifact_root);
        let config_lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            if let Some(root) = &project_root {
                hull_store::validate_project_root(root)
                    .map_err(|_| crate::RuntimeError::InvalidProjectRoot)?;
            }
            let _guard = config_lock
                .lock()
                .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
            let registry = crate::skill_management::configured_registry(
                &config_path,
                project,
                project_root.as_deref(),
                user_root.as_deref(),
            )?;
            Ok(read(&registry, user_root.is_none()))
        })
        .await
        .ok()
    }
}
