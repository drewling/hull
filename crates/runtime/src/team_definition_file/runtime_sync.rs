use super::*;
use crate::runtime_error::RuntimeStoreFailure;
use hull_core::{ContentBlock, ToolOutcome};
use std::cell::Cell;

tokio::task_local! {
    /// The team file Hull wrote during the current tool call.
    static WRITTEN_BY_CALL: Cell<Option<PathBuf>>;
}

/// Runs a tool call and adds the team file Hull wrote during it to a successful result. Whoever
/// reports what changed would otherwise not know the project folder did.
pub(crate) async fn name_team_file_write(
    call: impl Future<Output = Result<ToolOutcome, RuntimeError>>,
) -> Result<ToolOutcome, RuntimeError> {
    // A script parses the results of its own calls, so `code_mode` names the file instead.
    if WRITTEN_BY_CALL.try_with(|_| ()).is_ok() {
        return call.await;
    }
    let (mut outcome, note) = watch_team_file_write(call).await;
    if let Some(text) = note
        && let Ok(ToolOutcome::Success { content }) = &mut outcome
    {
        content.push(ContentBlock::Text { text });
    }
    outcome
}

/// Runs `call` and returns the sentence naming the team file Hull wrote during it.
pub(crate) async fn watch_team_file_write<T>(
    call: impl Future<Output = T>,
) -> (T, Option<String>) {
    WRITTEN_BY_CALL
        .scope(Cell::new(None), async {
            let result = call.await;
            let note = WRITTEN_BY_CALL.with(Cell::take).map(|path| {
                format!(
                    "Hull saved this team change to {}, a file in the project folder.",
                    path.display()
                )
            });
            (result, note)
        })
        .await
}

impl Runtime {
    /// Applies a hand-edited team file to the store. Used when a project opens and on import.
    pub(crate) async fn prepare_project_team_definition(
        &self,
        project: ProjectId,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        let (snapshot, bound) = self.read_team_file_state(project).await?;
        let Some((bound_root, file)) = bound else {
            return Ok(unpinned_team_definition(snapshot));
        };
        self.reconcile_project_team_file(project, snapshot, bound_root, file)
            .await
    }

    /// Reads the team file without importing it, so an ordinary change commits once in the
    /// store and is exported afterwards. A file that differs from the store was hand-edited and
    /// is preserved until the next project open imports it.
    pub(crate) async fn prepare_project_team_export(
        &self,
        project: ProjectId,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        let (snapshot, bound) = self.read_team_file_state(project).await?;
        let Some((bound_root, file)) = bound else {
            return Ok(unpinned_team_definition(snapshot));
        };
        let preserved = match &file.status {
            ProjectTeamFileStatus::Found(definition) => {
                *definition != snapshot.definition
                    && !hash_is_synced(&snapshot, file.expected_hash.as_ref())
            }
            ProjectTeamFileStatus::Missing => false,
            ProjectTeamFileStatus::Invalid(_) | ProjectTeamFileStatus::Unavailable(_) => true,
        };
        if preserved {
            self.set_team_definition_issue(
                project,
                Some(ProjectTeamDefinitionIssueKind::SyncWriteFailed),
            );
            report_team_definition_issue(file.issue());
        }
        Ok(prepared_team_definition(
            snapshot,
            bound_root,
            file.expected_hash,
            preserved,
        ))
    }

    async fn read_team_file_state(
        &self,
        project: ProjectId,
    ) -> Result<
        (
            hull_store::ProjectTeamDefinitionSnapshot,
            Option<(std::sync::Arc<BoundProjectRoot>, ProjectTeamFileRead)>,
        ),
        RuntimeError,
    > {
        let snapshot = self
            .store_call(move |store| store.project_team_definition(project))
            .await?;
        let root_is_pinned = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&project);
        if !root_is_pinned {
            return Ok((snapshot, None));
        }
        let bound_root = self.bound_project_root(project).await?;
        if bound_root.path() != snapshot.root.as_path() {
            return Err(RuntimeError::ProjectRootChanged);
        }
        let file = self.read_bound_team_file(bound_root.clone()).await?;
        Ok((snapshot, Some((bound_root, file))))
    }

    async fn reconcile_project_team_file(
        &self,
        project: ProjectId,
        snapshot: hull_store::ProjectTeamDefinitionSnapshot,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        file: ProjectTeamFileRead,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        let issue = file.issue();
        let expected_hash = file.expected_hash.clone();
        match file.status {
            ProjectTeamFileStatus::Found(definition) => {
                self.reconcile_found_team_file(
                    project,
                    snapshot,
                    bound_root,
                    expected_hash,
                    definition,
                )
                .await
            }
            ProjectTeamFileStatus::Missing => {
                self.materialize_missing_team_file(project, snapshot, bound_root, expected_hash)
                    .await
            }
            status
            @ (ProjectTeamFileStatus::Invalid(_) | ProjectTeamFileStatus::Unavailable(_)) => {
                let kind = if matches!(status, ProjectTeamFileStatus::Invalid(_)) {
                    ProjectTeamDefinitionIssueKind::InvalidFile
                } else {
                    ProjectTeamDefinitionIssueKind::SyncWriteFailed
                };
                self.set_team_definition_issue(project, Some(kind));
                report_team_definition_issue(issue);
                Ok(ProjectTeamDefinitionPreparation {
                    bound_root: Some(bound_root),
                    definition: snapshot.definition,
                    expected_hash,
                    invalid_file: true,
                })
            }
        }
    }

    async fn reconcile_found_team_file(
        &self,
        project: ProjectId,
        snapshot: hull_store::ProjectTeamDefinitionSnapshot,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        expected_hash: Option<ContentHash>,
        definition: ProjectTeamDefinition,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        if definition == snapshot.definition {
            self.set_team_definition_issue(project, None);
            self.record_team_file_hash(project, expected_hash.clone())
                .await?;
            return Ok(prepared_team_definition(
                snapshot,
                bound_root,
                expected_hash,
                false,
            ));
        }
        if hash_is_synced(&snapshot, expected_hash.as_ref()) {
            // The file is stale because the last export failed; the store is newer.
            return self
                .finish_team_definition_reconciliation(
                    project,
                    snapshot,
                    bound_root,
                    expected_hash,
                    definition,
                )
                .await;
        }
        if !self
            .apply_project_team_definition(snapshot.root.clone(), &definition)
            .await?
        {
            self.set_team_definition_issue(
                project,
                Some(ProjectTeamDefinitionIssueKind::InvalidFile),
            );
            return Ok(prepared_team_definition(
                snapshot,
                bound_root,
                expected_hash,
                true,
            ));
        }
        let current = self
            .store_call(move |store| store.project_team_definition(project))
            .await?;
        self.finish_team_definition_reconciliation(
            project,
            current,
            bound_root,
            expected_hash,
            definition,
        )
        .await
    }

    async fn finish_team_definition_reconciliation(
        &self,
        project: ProjectId,
        current: hull_store::ProjectTeamDefinitionSnapshot,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        expected_hash: Option<ContentHash>,
        definition: ProjectTeamDefinition,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        if current.definition == definition {
            self.set_team_definition_issue(project, None);
            return Ok(prepared_team_definition(
                current,
                bound_root,
                expected_hash,
                false,
            ));
        }
        match self
            .write_team_definition_file(
                project,
                bound_root.clone(),
                current.definition.clone(),
                expected_hash.clone(),
            )
            .await
        {
            Ok(hash) => {
                self.set_team_definition_issue(project, None);
                Ok(prepared_team_definition(
                    current,
                    bound_root,
                    Some(hash),
                    false,
                ))
            }
            Err(error) => {
                self.record_team_definition_write_issue(project, &error);
                let invalid_file = matches!(error, ProjectTeamFileWriteError::InvalidFile);
                Ok(prepared_team_definition(
                    current,
                    bound_root,
                    expected_hash,
                    invalid_file,
                ))
            }
        }
    }

    async fn materialize_missing_team_file(
        &self,
        project: ProjectId,
        snapshot: hull_store::ProjectTeamDefinitionSnapshot,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        expected_hash: Option<ContentHash>,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
        match self
            .write_team_definition_file(
                project,
                bound_root.clone(),
                snapshot.definition.clone(),
                expected_hash,
            )
            .await
        {
            Ok(hash) => {
                self.set_team_definition_issue(project, None);
                Ok(prepared_team_definition(
                    snapshot,
                    bound_root,
                    Some(hash),
                    false,
                ))
            }
            Err(error) => {
                self.record_team_definition_write_issue(project, &error);
                Ok(prepared_team_definition(snapshot, bound_root, None, false))
            }
        }
    }

    pub(crate) fn notify_project_team_definition_change(&self, project: Option<ProjectId>) {
        drop(self.inner.changes.send(RuntimeChange::Data {
            project,
            decision: None,
        }));
        drop(self.inner.changes.send(RuntimeChange::Tools { project }));
        self.inner.routine_scheduler_changed.notify_one();
    }

    fn set_team_definition_issue(
        &self,
        project: ProjectId,
        issue: Option<ProjectTeamDefinitionIssueKind>,
    ) {
        let mut issues = self
            .inner
            .project_team_definition_issues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(issue) = issue {
            issues.insert(project, issue);
        } else {
            issues.remove(&project);
        }
    }

    fn record_team_definition_write_issue(
        &self,
        project: ProjectId,
        error: &ProjectTeamFileWriteError,
    ) {
        self.set_team_definition_issue(
            project,
            Some(ProjectTeamDefinitionIssueKind::SyncWriteFailed),
        );
        report_team_definition_issue(Some(ProjectTeamDefinitionIssue {
            path: TEAM_DEFINITION_FILE_PATH.to_owned(),
            reason: error.to_string(),
        }));
    }

    async fn record_team_file_hash(
        &self,
        project: ProjectId,
        hash: Option<ContentHash>,
    ) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.set_project_team_file_hash(project, hash.as_ref()))
            .await
    }

    /// Audit comments for the file: the model and effort each saved route resolves to now.
    fn team_file_model_notes(
        &self,
        definition: &ProjectTeamDefinition,
    ) -> std::collections::BTreeMap<String, String> {
        let registry = self.route_registry_snapshot().ok();
        definition
            .seats
            .iter()
            .filter_map(|seat| seat.model.as_ref())
            .map(|route| {
                let resolved = registry.as_ref().and_then(|registry| {
                    match crate::team_composition::seat_model_and_effort(registry, Some(route)) {
                        (Some(model), effort) => Some((model, effort)),
                        (None, _) => None,
                    }
                });
                let note = match resolved {
                    Some((model, Some(effort))) => {
                        format!("model at export: {model}, effort {effort}")
                    }
                    Some((model, None)) => format!("model at export: {model}"),
                    None => "model at export: unresolved".to_owned(),
                };
                (route.route_id.clone(), note)
            })
            .collect()
    }

    async fn write_team_definition_file(
        &self,
        project: ProjectId,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        definition: ProjectTeamDefinition,
        expected_hash: Option<ContentHash>,
    ) -> Result<ContentHash, ProjectTeamFileWriteError> {
        let model_notes = self.team_file_model_notes(&definition);
        let path = bound_root.path().join(TEAM_DEFINITION_FILE_PATH);
        let hash = tokio::task::spawn_blocking(move || {
            if bound_root.verify_current().is_err() {
                return Err(ProjectTeamFileWriteError::Conflict);
            }
            let hash = write_project_team_file(
                &bound_root,
                &definition,
                &model_notes,
                expected_hash.as_ref(),
            )?;
            if bound_root.verify_current().is_err() {
                return Err(ProjectTeamFileWriteError::Conflict);
            }
            Ok(hash)
        })
        .await
        .map_err(|_| ProjectTeamFileWriteError::Io)??;
        self.record_team_file_hash(project, Some(hash.clone()))
            .await
            .map_err(|_| ProjectTeamFileWriteError::Io)?;
        // Only a write made by a tool call has a result to name it in.
        WRITTEN_BY_CALL
            .try_with(|written| written.set(Some(path)))
            .ok();
        Ok(hash)
    }

    /// Commits one change in the store, then exports the team file once. A failed export is
    /// reported on Project Home and never undoes the committed change.
    pub(crate) async fn store_change_with_team_definition<T, F>(
        &self,
        project: ProjectId,
        event_project: Option<ProjectId>,
        decision: Option<DecisionId>,
        operation: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        let preparation = self.prepare_project_team_export(project).await?;
        let result = self.store_call(operation).await?;
        let write_result = self
            .write_project_team_definition_after_change(project, preparation)
            .await;
        if decision.is_none() {
            self.notify_project_team_definition_change(event_project);
        } else {
            drop(self.inner.changes.send(RuntimeChange::Data {
                project: event_project,
                decision,
            }));
            self.inner.routine_scheduler_changed.notify_one();
        }
        write_result?;
        Ok(result)
    }

    pub(crate) async fn write_project_team_definition_after_change(
        &self,
        project: ProjectId,
        preparation: ProjectTeamDefinitionPreparation,
    ) -> Result<(), RuntimeError> {
        if preparation.invalid_file {
            return Ok(());
        }
        let Some(bound_root) = preparation.bound_root.clone() else {
            return Ok(());
        };
        let current = self
            .store_call(move |store| store.project_team_definition(project))
            .await?;
        if current.definition == preparation.definition {
            return Ok(());
        }
        match self
            .write_team_definition_file(
                project,
                bound_root,
                current.definition,
                preparation.expected_hash,
            )
            .await
        {
            Ok(_) => self.set_team_definition_issue(project, None),
            Err(error) => self.record_team_definition_write_issue(project, &error),
        }
        Ok(())
    }

    async fn read_bound_team_file(
        &self,
        bound_root: std::sync::Arc<BoundProjectRoot>,
    ) -> Result<ProjectTeamFileRead, RuntimeError> {
        tokio::task::spawn_blocking(move || {
            bound_root.verify_current()?;
            let file = read_project_team_file(&bound_root);
            bound_root.verify_current()?;
            Ok::<_, RuntimeError>(file)
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)?
    }

    pub(crate) async fn import_project_team_definition(
        &self,
        selected_root: PathBuf,
    ) -> Result<Option<ProjectFolderImport>, ProjectFolderImportError> {
        let Some((root, bound, definition)) = self
            .read_project_team_definition_for_import(selected_root)
            .await?
        else {
            return Ok(None);
        };
        let project = definition.project;
        let name = definition.name.clone();
        let inner = self.inner.clone();
        let outcome = self
            .store_change(None, None, move |store| {
                let outcome = store.sync_project_team_definition(&root, &definition)?;
                inner
                    .project_roots
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .entry(project)
                    .or_insert_with(|| crate::project_root::PinnedRoot::bound(bound));
                Ok(outcome)
            })
            .await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(RuntimeError::Store(RuntimeStoreFailure(error)))
                if is_invalid_team_definition(&error) =>
            {
                report_store_team_definition_issue(&error);
                return Ok(None);
            }
            Err(error) => return Err(ProjectFolderImportError::Runtime(error)),
        };
        let created = matches!(
            outcome,
            hull_store::ProjectTeamDefinitionSyncOutcome::Created
        );
        Ok(Some(ProjectFolderImport {
            project,
            name,
            created,
        }))
    }

    async fn read_project_team_definition_for_import(
        &self,
        selected_root: PathBuf,
    ) -> Result<
        Option<(
            PathBuf,
            std::sync::Arc<BoundProjectRoot>,
            ProjectTeamDefinition,
        )>,
        ProjectFolderImportError,
    > {
        let (root, bound) = tokio::task::spawn_blocking(move || {
            let root =
                fs::canonicalize(selected_root).map_err(|_| crate::ProjectDefinitionError::Read)?;
            let bound = BoundProjectRoot::open(root.clone())
                .map_err(|_| crate::ProjectDefinitionError::Read)?;
            Ok::<_, crate::ProjectDefinitionError>((root, bound))
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)??;
        let bound = std::sync::Arc::new(bound);
        let file = self
            .read_bound_team_file(bound.clone())
            .await
            .map_err(|error| match error {
                RuntimeError::ProjectRootChanged => {
                    ProjectFolderImportError::Definition(crate::ProjectDefinitionError::Read)
                }
                error => ProjectFolderImportError::Runtime(error),
            })?;
        let issue = file.issue();
        match file.status {
            ProjectTeamFileStatus::Found(definition) => Ok(Some((root, bound, definition))),
            ProjectTeamFileStatus::Missing => Ok(None),
            ProjectTeamFileStatus::Invalid(_) | ProjectTeamFileStatus::Unavailable(_) => {
                report_team_definition_issue(issue);
                Ok(None)
            }
        }
    }

    async fn apply_project_team_definition(
        &self,
        root: PathBuf,
        definition: &ProjectTeamDefinition,
    ) -> Result<bool, RuntimeError> {
        let definition = (*definition).clone();
        match self
            .store_change(None, None, move |store| {
                store.sync_project_team_definition(&root, &definition)
            })
            .await
        {
            Ok(_) => {
                self.deliver_messages_waiting_for_a_model();
                Ok(true)
            }
            Err(RuntimeError::Store(RuntimeStoreFailure(error)))
                if is_invalid_team_definition(&error) =>
            {
                report_store_team_definition_issue(&error);
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

fn hash_is_synced(
    snapshot: &hull_store::ProjectTeamDefinitionSnapshot,
    hash: Option<&ContentHash>,
) -> bool {
    hash.is_some() && snapshot.synced_file_hash.as_ref() == hash
}

fn unpinned_team_definition(
    snapshot: hull_store::ProjectTeamDefinitionSnapshot,
) -> ProjectTeamDefinitionPreparation {
    ProjectTeamDefinitionPreparation {
        bound_root: None,
        definition: snapshot.definition,
        expected_hash: None,
        invalid_file: false,
    }
}

fn prepared_team_definition(
    snapshot: hull_store::ProjectTeamDefinitionSnapshot,
    bound_root: std::sync::Arc<BoundProjectRoot>,
    expected_hash: Option<ContentHash>,
    invalid_file: bool,
) -> ProjectTeamDefinitionPreparation {
    ProjectTeamDefinitionPreparation {
        bound_root: Some(bound_root),
        definition: snapshot.definition,
        expected_hash,
        invalid_file,
    }
}

fn is_invalid_team_definition(error: &hull_store::StoreError) -> bool {
    matches!(
        error,
        hull_store::StoreError::Project(hull_store::ProjectErrorKind::InvalidDefinition)
            | hull_store::StoreError::Project(hull_store::ProjectErrorKind::InvalidName)
            | hull_store::StoreError::Team(hull_store::TeamErrorKind::InvalidSeatInput(
                hull_store::SeatInputKind::Identity | hull_store::SeatInputKind::ModelRoute
            ))
            | hull_store::StoreError::Project(hull_store::ProjectErrorKind::DefinitionConflict)
    )
}

fn report_store_team_definition_issue(error: &hull_store::StoreError) {
    report_team_definition_issue(Some(ProjectTeamDefinitionIssue {
        path: TEAM_DEFINITION_FILE_PATH.to_owned(),
        reason: format!("definition was not applied: {error}"),
    }));
}

fn report_team_definition_issue(issue: Option<ProjectTeamDefinitionIssue>) {
    if let Some(issue) = issue {
        tracing::warn!(path = %issue.path, reason = %issue.reason, "project team definition was not applied");
    }
}
