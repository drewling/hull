//! Skill preparation keeps filesystem traversal off async executor threads.

use crate::{Runtime, ToolRegistration, skills::SkillRegistry};
use hull_core::ProjectId;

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
                    .find(|registration| registration.tool.skill_roots().is_some())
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
        let (_, user_root) = registration.tool.skill_roots()?;
        let user_root = user_root.map(std::path::Path::to_path_buf);
        let root = self.project_roster(project, 1).await.ok()?.project.root;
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
        let (registered_project_root, user_root) = registration.tool.skill_roots()?;
        let roster = self.project_roster(project, 1).await.ok()?;
        let project_root =
            registered_project_root.map_or(roster.project.root, std::path::Path::to_path_buf);
        let user_root = user_root.map(std::path::Path::to_path_buf);
        self.blocking_call(move || {
            let mut index =
                SkillRegistry::discover(Some(&project_root), user_root.as_deref()).model_index();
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
