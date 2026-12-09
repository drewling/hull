use super::*;
use crate::runtime_error::RuntimeStoreFailure;
use std::fs;

impl Runtime {
    pub(crate) async fn prepare_project_team_definition(
        &self,
        project: ProjectId,
    ) -> Result<ProjectTeamDefinitionPreparation, RuntimeError> {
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
            return Ok(ProjectTeamDefinitionPreparation {
                root: snapshot.root,
                bound_root: None,
                definition: snapshot.definition,
                expected_hash: None,
                invalid_file: false,
                file_missing: true,
            });
        }
        let bound_root = self.bound_project_root(project).await?;
        if bound_root.path() != snapshot.root.as_path() {
            return Err(RuntimeError::ProjectRootChanged);
        }
        let file = self.read_bound_team_file(bound_root.clone()).await?;
        self.reconcile_project_team_file(project, snapshot, bound_root, file)
            .await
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
                    root: snapshot.root,
                    bound_root: Some(bound_root),
                    definition: snapshot.definition,
                    expected_hash,
                    invalid_file: true,
                    file_missing: false,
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
        if matches_team_file(&snapshot.definition, &definition) {
            self.set_team_definition_issue(project, None);
            return Ok(prepared_team_definition(
                snapshot,
                bound_root,
                expected_hash,
                false,
                false,
            ));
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
                false,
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
        if matches_team_file(&current.definition, &definition) {
            self.set_team_definition_issue(project, None);
            return Ok(prepared_team_definition(
                current,
                bound_root,
                expected_hash,
                false,
                false,
            ));
        }
        match self
            .write_team_definition_file(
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
                    false,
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
        // Lead provisioning supplies the complete graph for Windows' create-only publication.
        #[cfg(windows)]
        if snapshot.definition.project_lead_seat_id.is_none() {
            return Ok(prepared_team_definition(
                snapshot, bound_root, None, false, true,
            ));
        }
        match self
            .write_team_definition_file(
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
                    false,
                ))
            }
            Err(error) => {
                self.record_team_definition_write_issue(project, &error);
                Ok(prepared_team_definition(
                    snapshot, bound_root, None, false, true,
                ))
            }
        }
    }

    pub(crate) fn notify_project_team_definition_change(&self, project: Option<ProjectId>) {
        drop(self.inner.changes.send(RuntimeChange::Data {
            project,
            decision: None,
        }));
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

    async fn write_team_definition_file(
        &self,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        definition: ProjectTeamDefinition,
        expected_hash: Option<ContentHash>,
    ) -> Result<ContentHash, ProjectTeamFileWriteError> {
        tokio::task::spawn_blocking(move || {
            if bound_root.verify_current().is_err() {
                return Err(ProjectTeamFileWriteError::Conflict);
            }
            let hash = write_project_team_file(&bound_root, &definition, expected_hash.as_ref())?;
            if bound_root.verify_current().is_err() {
                return Err(ProjectTeamFileWriteError::Conflict);
            }
            Ok(hash)
        })
        .await
        .map_err(|_| ProjectTeamFileWriteError::Io)?
    }

    pub(crate) async fn store_change_with_team_definition<T, F>(
        &self,
        project: ProjectId,
        event_project: Option<ProjectId>,
        decision: Option<DecisionId>,
        policy: ProjectTeamDefinitionWritePolicy,
        operation: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        let preparation = self.prepare_project_team_definition(project).await?;
        if preparation.invalid_file && policy == ProjectTeamDefinitionWritePolicy::RollbackOnFailure
        {
            return Err(RuntimeError::ProjectTeamDefinitionSyncFailed);
        }
        let result = self.store_call(operation).await?;
        let write_result = self
            .write_project_team_definition_after_change(project, preparation, policy)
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
        policy: ProjectTeamDefinitionWritePolicy,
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
                bound_root.clone(),
                current.definition,
                preparation.expected_hash.clone(),
            )
            .await
        {
            Ok(_) => {
                self.set_team_definition_issue(project, None);
                Ok(())
            }
            Err(error) => {
                self.finish_team_definition_write_failure(
                    project,
                    preparation,
                    bound_root,
                    policy,
                    error,
                )
                .await
            }
        }
    }

    async fn finish_team_definition_write_failure(
        &self,
        project: ProjectId,
        preparation: ProjectTeamDefinitionPreparation,
        bound_root: std::sync::Arc<BoundProjectRoot>,
        policy: ProjectTeamDefinitionWritePolicy,
        error: ProjectTeamFileWriteError,
    ) -> Result<(), RuntimeError> {
        let (file_valid, kind) = match self.read_bound_team_file(bound_root).await {
            Ok(file) => match file.status {
                ProjectTeamFileStatus::Found(_) => {
                    (true, ProjectTeamDefinitionIssueKind::SyncWriteFailed)
                }
                ProjectTeamFileStatus::Missing | ProjectTeamFileStatus::Unavailable(_) => {
                    (false, ProjectTeamDefinitionIssueKind::SyncWriteFailed)
                }
                ProjectTeamFileStatus::Invalid(_) => {
                    (false, ProjectTeamDefinitionIssueKind::InvalidFile)
                }
            },
            Err(_) => (true, ProjectTeamDefinitionIssueKind::SyncWriteFailed),
        };
        self.set_team_definition_issue(project, Some(kind));
        report_team_definition_issue(Some(ProjectTeamDefinitionIssue {
            path: TEAM_DEFINITION_FILE_PATH.to_owned(),
            reason: error.to_string(),
        }));
        if policy == ProjectTeamDefinitionWritePolicy::RollbackOnFailure
            && file_valid
            && !preparation.file_missing
        {
            let root = preparation.root;
            let definition = preparation.definition;
            self.store_call(move |store| {
                store
                    .sync_project_team_definition(&root, &definition)
                    .map(|_| ())
            })
            .await?;
        }
        if policy == ProjectTeamDefinitionWritePolicy::RollbackOnFailure && file_valid {
            Err(RuntimeError::ProjectTeamDefinitionSyncFailed)
        } else {
            Ok(())
        }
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
                    .or_insert(Some(bound));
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
            Ok(_) => Ok(true),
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

fn matches_team_file(current: &ProjectTeamDefinition, file: &ProjectTeamDefinition) -> bool {
    if current == file {
        return true;
    }
    #[cfg(windows)]
    {
        // Store keeps the saved model when the team file omits it. The Windows export can keep
        // that field absent until replacement of existing team files is available.
        let mut portable = current.clone();
        for (seat, file_seat) in portable.seats.iter_mut().zip(&file.seats) {
            if seat.id == file_seat.id && file_seat.model.is_none() {
                seat.model = None;
            }
        }
        portable == *file
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn prepared_team_definition(
    snapshot: hull_store::ProjectTeamDefinitionSnapshot,
    bound_root: std::sync::Arc<BoundProjectRoot>,
    expected_hash: Option<ContentHash>,
    invalid_file: bool,
    file_missing: bool,
) -> ProjectTeamDefinitionPreparation {
    ProjectTeamDefinitionPreparation {
        root: snapshot.root,
        bound_root: Some(bound_root),
        definition: snapshot.definition,
        expected_hash,
        invalid_file,
        file_missing,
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
