//! Skill preparation keeps filesystem traversal off async executor threads.

use crate::{Runtime, ToolBackend, ToolRegistration};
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
                    .find(|registration| matches!(registration.backend, ToolBackend::Skill { .. }))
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
        let ToolBackend::Skill { user_root, .. } = registration.backend else {
            return None;
        };
        let root = self
            .project_roster_internal(project, 1)
            .await
            .ok()?
            .project
            .root;
        self.blocking_call(move || {
            Ok(hull_store::validate_project_root(&root)
                .ok()
                .map(|()| ToolRegistration::skill_for_project(project, &root, user_root)))
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn skill_model_index(&self, project: ProjectId) -> Option<String> {
        let registration = self.project_skill_registration(project).await?;
        let ToolBackend::Skill { user_root, .. } = registration.backend else {
            return None;
        };
        let project_root = self
            .project_roster_internal(project, 1)
            .await
            .ok()?
            .project
            .root;
        let config_path = crate::skill_management::configuration_path(&self.inner.artifact_root);
        let config_lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            hull_store::validate_project_root(&project_root).map_err(|_| crate::RuntimeError::InvalidProjectRoot)?;
            let _guard = config_lock.lock().map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
            let registry = crate::skill_management::configured_registry(
                &config_path,
                Some(project),
                Some(&project_root),
                user_root.as_deref(),
            )?;
            let mut index = registry.model_index();
            if user_root.is_none() {
                index.push_str(
                    "\nFixed user-level skill folders are unavailable because HOME is not set; registered custom sources remain available.\n",
                );
            }
            Ok(index)
        })
        .await
        .ok()
    }
}
