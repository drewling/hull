use crate::{
    CreateWorkInput, MAX_PROJECT_FILE_BYTES, OwnerFence, RunId, Runtime, RuntimeError,
    WorkExecutionInputV1,
};
use hull_core::{ArtifactRef, ContentHash, Message, ProjectRelativePath, WakeId};
use hull_store::{CommitReceipt, CreateProjectLeadWorkInput};

impl Runtime {
    /// Creates a lead-owned delegation with its authored execution input pinned before admission.
    ///
    /// Store rechecks the active owner fence and project designation in the same transaction that
    /// creates the task, initial obligation, and input pin.
    ///
    /// # Errors
    /// Returns an error for an invalid project/task/message payload, a non-lead or stale run, an
    /// invalid target seat/scope, artifact failure, or Store persistence failure.
    pub async fn create_project_lead_work(
        &self,
        work: CreateWorkInput,
        messages: Vec<Message>,
        run: RunId,
        fence: OwnerFence,
        wake: WakeId,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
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
        };
        let store_input = CreateProjectLeadWorkInput {
            work,
            execution_input: artifact.clone(),
            run,
            fence,
            wake,
        };
        if let Some(receipt) = self
            .store_call({
                let store_input = store_input.clone();
                move |store| store.project_lead_work_receipt(&store_input)
            })
            .await?
        {
            return Ok(receipt);
        }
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

        self.store_call(move |store| store.create_project_lead_work(&store_input))
            .await
    }
}
