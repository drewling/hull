use crate::{
    CreateWorkInput, MAX_PROJECT_FILE_BYTES, RunId, Runtime, RuntimeError, WorkExecutionInputV1,
};
use hull_core::CreateProjectLeadWorkInput;
use hull_core::{ArtifactRef, ContentHash, Message, ProjectRelativePath, SeatId, WakeId};

impl Runtime {
    /// Creates a delegation with its authored execution input pinned before admission.
    ///
    /// Store rechecks the source run owner and target project in the same transaction that
    /// creates the task and input pin.
    ///
    /// # Errors
    /// Returns an error for an invalid project/task/message payload, a wrong-owner or stale run, an
    /// invalid target seat/scope, artifact failure, or Store persistence failure.
    pub(crate) async fn create_work_for_run_owner(
        &self,
        work: CreateWorkInput,
        messages: Vec<Message>,
        run: RunId,
        owner: SeatId,
        wake: WakeId,
    ) -> Result<(), RuntimeError> {
        // This is called only from an admitted tool turn, including during Drain.
        let project = work.scope.project();
        if messages.is_empty()
            || messages.len() > 128
            || messages.iter().any(|message| message.content().is_empty())
        {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let task = work.task;
        let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
            version: 1,
            messages,
        })
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let content_hash = ContentHash::sha256(&bytes);
        if bytes.len() > MAX_PROJECT_FILE_BYTES {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let path = ProjectRelativePath::new(format!(
            "{project}/work-execution-inputs/{task}/{}.json",
            content_hash.as_str()
        ))
        .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
        let artifact = ArtifactRef {
            path: path.clone(),
            content_hash,
            media_type: Some("application/json".to_owned()),
            integrity_commitment: None,
        };
        let store_input = CreateProjectLeadWorkInput {
            work,
            execution_input: artifact.clone(),
            run,
            owner,
            wake,
        };
        let artifact_root = self.inner.artifact_root.clone();
        let artifact_path = artifact_root.join(path.as_str());
        self.blocking_call(move || super::write_artifact(&artifact_path, &bytes))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        let artifact_to_verify = artifact.clone();
        self.blocking_call(move || {
            super::workflows::read_work_execution_input(
                &artifact_root,
                project,
                &artifact_to_verify,
            )
        })
        .await?;

        self.store_change(Some(project), None, move |store| {
            store.create_work_for_run_owner(&store_input)
        })
        .await
        .map(|_| ())
    }
}
