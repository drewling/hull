//! Exact private request recovery for explicit manual-compaction retries.

use crate::{CompactContextInput, DecisionReadContext, Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, SeatId,
};
use hull_providers::{ProviderEffort, RouteId};
pub use hull_store::CompactCallerRequestPage;
use hull_store::ManualCompactCallerRequest;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

const MAX_REQUEST_BYTES: usize = 64 * 1024;

#[cfg(all(test, unix))]
mod tests;

// Never derive Debug: guidance is private user input, not diagnostic metadata.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedRequest {
    version: u32,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    owner: OwnerFence,
    route: String,
    what_to_keep: Option<String>,
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
}

impl Runtime {
    /// Discovers saved IDs without reading private guidance or selecting one to execute.
    ///
    /// Pages are fresh keyset reads, not a filesystem or database snapshot across requests.
    /// A returned ID does not establish that its artifact exists or that retry is safe.
    ///
    /// # Errors
    /// Rejects unauthorized scope, invalid seats and persistence failures.
    pub async fn saved_compact_requests(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        seat: SeatId,
        after: Option<CommandId>,
    ) -> Result<CompactCallerRequestPage, RuntimeError> {
        authorize(context, project)?;
        let _runtime_operation = self.begin_public_operation()?;
        self.reconcile_project_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        let operation = self.begin_project_operation(project).await?;
        let reference = operation.reference();
        let result = self
            .store_call(move |store| {
                store.compact_caller_request_page(project, seat, after, &reference)
            })
            .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(page), Ok(())) => Ok(page),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }

    /// Persists an exact private request before the caller dispatches compaction.
    ///
    /// A retry must recover this identity, not mint another command. This does not authorize
    /// provider execution or bypass the normal owner, source and uncertain-effect fences.
    ///
    /// # Errors
    /// Rejects unauthorized scope, oversized requests, conflicting identity or persistence failure.
    pub async fn remember_compact_request(
        &self,
        context: &DecisionReadContext,
        input: &CompactContextInput,
    ) -> Result<(), RuntimeError> {
        authorize(context, input.project)?;
        let _runtime_operation = self.begin_public_operation()?;
        // Check before cloning or encoding user-controlled guidance.
        if input
            .what_to_keep
            .as_ref()
            .is_some_and(|text| text.len() > MAX_REQUEST_BYTES)
            || input.route.as_str().len() > MAX_REQUEST_BYTES
        {
            return Err(RuntimeError::CommandPayloadEncoding);
        }
        let saved = SavedRequest::from_input(input);
        let bytes = serde_json::to_vec(&saved).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(RuntimeError::CommandPayloadEncoding);
        }
        let hash = ContentHash::sha256(&bytes);
        let path = request_path(input.project, input.seat, input.command_id, &hash)?;
        let binding = ManualCompactCallerRequest {
            command_id: input.command_id,
            project: input.project,
            seat: input.seat,
            request_fingerprint: hash.clone(),
            artifact: ArtifactRef {
                path: path.clone(),
                content_hash: hash.clone(),
                media_type: Some("application/json".to_owned()),
            },
        };
        self.reconcile_project_startup(input.project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        let operation = self.begin_project_operation(input.project).await?;
        let reference = operation.reference();
        let root = self.inner.artifact_root.clone();
        let result = async {
            let existing = self
                .store_call({
                    let reference = reference.clone();
                    let project = binding.project;
                    let seat = binding.seat;
                    let command = binding.command_id;
                    move |store| {
                        store.manual_compact_caller_request(project, seat, command, &reference)
                    }
                })
                .await?;
            if let Some(existing) = existing {
                if existing != binding {
                    return Err(RuntimeError::Store(
                        hull_store::StoreError::CommandPayloadConflict,
                    ));
                }
                let cancellation = input.cancellation.clone();
                return self
                    .blocking_call(move || {
                        decode_request(&root, &existing, cancellation).map(|_| ())
                    })
                    .await;
            }
            let identity = self
                .blocking_call({
                    let root = root.clone();
                    let path = path.clone();
                    move || crate::write_private_artifact_beneath(&root, &path, &bytes)
                })
                .await?;
            self.store_call_with_runtime_error(move |store| {
                crate::verify_private_artifact_beneath(&root, &path, &hash, identity)?;
                store
                    .register_manual_compact_caller_request(&binding, &reference)
                    .map_err(RuntimeError::Store)
            })
            .await
        }
        .await;
        let completion = operation.complete_without_generation(self).await;
        result.and(completion)
    }

    /// Recovers one explicitly selected command within the host-authorized project scope.
    ///
    /// No provider is invoked. The returned input retains its original owner fence and payload.
    /// Missing, changed or unsafe artifacts fail closed rather than creating a new command.
    ///
    /// # Errors
    /// Returns an authorization, persistence or unavailable-request error.
    pub async fn recover_compact_request(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        seat: SeatId,
        command_id: CommandId,
        cancellation: CancellationToken,
    ) -> Result<CompactContextInput, RuntimeError> {
        authorize(context, project)?;
        let _runtime_operation = self.begin_public_operation()?;
        self.reconcile_project_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        let operation = self.begin_project_operation(project).await?;
        let reference = operation.reference();
        let result = async {
            let binding = self
                .store_call(move |store| {
                    store.manual_compact_caller_request(project, seat, command_id, &reference)
                })
                .await?
                .ok_or(RuntimeError::ContextCheckpointUnavailable)?;
            let root = self.inner.artifact_root.clone();
            self.blocking_call(move || decode_request(&root, &binding, cancellation))
                .await
        }
        .await;
        let completion = operation.complete_without_generation(self).await;
        match (result, completion) {
            (Ok(input), Ok(())) => Ok(input),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }
}

fn authorize(context: &DecisionReadContext, project: ProjectId) -> Result<(), RuntimeError> {
    if context.authorized_projects.contains(&project) {
        Ok(())
    } else {
        Err(RuntimeError::InvalidDecisionReadContext)
    }
}

fn request_path(
    project: ProjectId,
    seat: SeatId,
    command: CommandId,
    hash: &ContentHash,
) -> Result<ProjectRelativePath, RuntimeError> {
    ProjectRelativePath::new(format!(
        "seats/{project}/{seat}/compact-requests/{command}-{hash}.json"
    ))
    .map_err(|_| RuntimeError::ArtifactWrite)
}

fn decode_request(
    root: &std::path::Path,
    binding: &ManualCompactCallerRequest,
    cancellation: CancellationToken,
) -> Result<CompactContextInput, RuntimeError> {
    let unavailable = || RuntimeError::ContextCheckpointUnavailable;
    let expected_path = request_path(
        binding.project,
        binding.seat,
        binding.command_id,
        &binding.request_fingerprint,
    )?;
    if binding.artifact.path != expected_path
        || binding.artifact.content_hash != binding.request_fingerprint
    {
        return Err(unavailable());
    }
    let bytes = crate::transcript_artifacts::read_bounded_private_artifact_beneath(
        root,
        &expected_path,
        MAX_REQUEST_BYTES as u64,
    )
    .map_err(|_| unavailable())?
    .ok_or_else(unavailable)?;
    if ContentHash::sha256(&bytes) != binding.request_fingerprint {
        return Err(unavailable());
    }
    let saved: SavedRequest = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    if saved.version != 1
        || saved.project != binding.project
        || saved.seat != binding.seat
        || saved.command_id != binding.command_id
    {
        return Err(unavailable());
    }
    Ok(CompactContextInput {
        command_id: saved.command_id,
        project: saved.project,
        seat: saved.seat,
        owner: saved.owner,
        route: RouteId::from(saved.route.as_str()),
        what_to_keep: saved.what_to_keep,
        effort: saved.effort,
        max_output_tokens: saved.max_output_tokens,
        cancellation,
    })
}

impl SavedRequest {
    fn from_input(input: &CompactContextInput) -> Self {
        Self {
            version: 1,
            command_id: input.command_id,
            project: input.project,
            seat: input.seat,
            owner: input.owner,
            route: input.route.as_str().to_owned(),
            what_to_keep: input.what_to_keep.clone(),
            effort: input.effort,
            max_output_tokens: input.max_output_tokens,
        }
    }
}
