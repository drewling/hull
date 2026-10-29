//! Skill preparation keeps filesystem traversal off async executor threads.

use crate::{Runtime, ToolBackend, ToolRegistration, skills::SkillRegistry};
use hull_core::ProjectId;
use std::path::PathBuf;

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
            || self.inner.tools.contains_key(&(None, "skill".to_owned()))
        {
            return Some(registration);
        }
        let ToolBackend::Skill { user_root, .. } = registration.backend else {
            return None;
        };
        let root = self.project_roster(project, 1).await.ok()?.project.root?;
        self.blocking_call(move || {
            Ok(std::fs::canonicalize(root)
                .ok()
                .map(|root| ToolRegistration::skill_for_project(project, &root, user_root)))
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn skill_model_index(&self, project: ProjectId) -> Option<String> {
        let registration = self.project_skill_registration(project).await?;
        let ToolBackend::Skill {
            project_root: registered_project_root,
            user_root,
        } = registration.backend
        else {
            return None;
        };
        let roster = self.project_roster(project, 1).await.ok()?;
        let project_root = registered_project_root
            .filter(|(registered_project, _)| *registered_project == project)
            .map(|(_, root)| root)
            .or_else(|| roster.project.root.map(PathBuf::from));
        self.blocking_call(move || {
            let mut index =
                SkillRegistry::discover(project_root.as_deref(), user_root.as_deref()).model_index();
            if user_root.is_none() {
                index.push_str(
                    "\nUser-level skills are unavailable because HOME is not set. Set HOME to enable them.\n",
                );
            }
            Ok(index)
        })
        .await
        .ok()
    }
}
