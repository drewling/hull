use crate::{
    CreateWorkInput, MAX_PROJECT_FILE_BYTES, OwnerFence, RunId, Runtime, RuntimeError,
    WorkExecutionInputV1,
};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, QueueItemId,
    Role, Scope, TaskId, WakeId,
};
use hull_store::{
    CommitReceipt, CreateHostDelegatedProjectLeadWorkInput, CreateProjectLeadWorkInput,
    MAX_HOST_CONVERSATION_TEXT_BYTES,
};

impl Runtime {
    /// Records one host user request for the project's current designated lead.
    ///
    /// The Store verifies the exact pending host turn and target designation atomically with the
    /// work, pinned user input, receipt, events, and wake intent.
    pub(super) async fn create_host_delegated_project_work(
        &self,
        command_id: hull_core::CommandId,
        source_user_text: String,
        project: hull_core::ProjectId,
        project_name: String,
        owner: hull_core::SeatId,
        title: String,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if source_user_text.is_empty()
            || source_user_text.len() > MAX_HOST_CONVERSATION_TEXT_BYTES
            || title.trim().is_empty()
            || title.chars().count() > 180
        {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }

        let task = TaskId::from_uuid(uuid::Uuid::new_v5(
            &command_id.as_uuid(),
            b"host-delegated-project-work",
        ));
        let first_obligation = QueueItemId::from_uuid(uuid::Uuid::new_v5(
            &command_id.as_uuid(),
            b"host-delegated-project-work-obligation",
        ));
        let wake = WakeId::from_uuid(uuid::Uuid::new_v5(
            &command_id.as_uuid(),
            b"host-delegated-project-work-wake",
        ));
        let message_id = MessageId::from_uuid(uuid::Uuid::new_v5(
            &command_id.as_uuid(),
            b"host-delegated-project-work-input",
        ));
        let message = Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: format!("Asked by Hull for Tayo:\n{source_user_text}"),
            }],
        );
        let work = CreateWorkInput {
            command_id,
            task,
            scope: Scope::new(project, None, None)
                .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?,
            title,
            outcome: source_user_text.clone(),
            done_condition: "Complete the request and record the result in project work.".into(),
            first_obligation,
            owner,
            source_revision: None,
        };
        let messages = vec![message];
        let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
            version: 1,
            messages,
        })
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        if bytes.len() > MAX_PROJECT_FILE_BYTES {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let content_hash = ContentHash::sha256(&bytes);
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
        let input = CreateHostDelegatedProjectLeadWorkInput {
            work,
            source_user_text,
            project_name,
            execution_input: artifact.clone(),
            wake,
        };
        if let Some(receipt) = self
            .store_call({
                let input = input.clone();
                move |store| store.host_project_lead_work_receipt(&input)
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

        self.store_call(move |store| store.create_host_project_lead_work(&input))
            .await
    }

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
