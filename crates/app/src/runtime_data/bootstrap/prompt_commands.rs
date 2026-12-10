use super::{ReadExecutionError, RuntimeHostData, RuntimeProjectData};
use hull_core::{ContentBlock, Message, MessageId, Role};

pub(super) fn message_blocks(instruction: Option<String>, text: String) -> Vec<ContentBlock> {
    instruction
        .map(|instruction| vec![ContentBlock::Text { text: instruction }])
        .into_iter()
        .flatten()
        .chain(std::iter::once(ContentBlock::Text { text }))
        .collect()
}

pub(super) fn user_message(
    instruction: Option<String>,
    text: String,
    display_text: Option<String>,
    attachments: Vec<ContentBlock>,
) -> Message {
    let mut blocks = message_blocks(instruction, text);
    blocks.retain(|block| !matches!(block, ContentBlock::Text { text } if text.trim().is_empty()));
    blocks.extend(attachments);
    let message = Message::new(MessageId::new(), Role::User, blocks);
    match display_text {
        Some(display_text) => message.with_display_text(display_text),
        None => message,
    }
}

impl RuntimeHostData {
    pub(crate) async fn discover_host_commands(
        &self,
    ) -> Result<hull_runtime::commands::CommandRegistry, String> {
        self.discover_commands_for_project(None).await
    }

    async fn discover_commands_for_project(
        &self,
        project: Option<hull_core::ProjectId>,
    ) -> Result<hull_runtime::commands::CommandRegistry, String> {
        let runtime = self.runtime.clone();
        let user_root = self.user_root.clone();
        self.tracker
            .try_read(&self.executor, async move {
                match project {
                    Some(project) => {
                        runtime
                            .command_registry(project, user_root.as_deref())
                            .await
                    }
                    None => runtime.host_command_registry(user_root.as_deref()).await,
                }
                .map_err(|_| "Commands could not be loaded. Reopen Hull and try again.".to_owned())
            })
            .await
            .map_err(|error| match error {
                ReadExecutionError::Busy => "Hull is busy. Try searching again.".to_owned(),
                ReadExecutionError::Closed | ReadExecutionError::TaskFailed(_) => {
                    "Hull stopped. Reopen the project and try again.".to_owned()
                }
            })?
    }
}

impl RuntimeProjectData {
    pub(crate) async fn discover_commands(
        &self,
    ) -> Result<hull_runtime::commands::CommandRegistry, String> {
        self.host
            .discover_commands_for_project(Some(self.project))
            .await
    }

    /// The project's files as root-relative paths, for `@` mentions in the composer, and the root
    /// when the seat works in another folder.
    pub(crate) async fn project_files(
        &self,
        seat: hull_core::SeatId,
    ) -> Result<(Option<std::path::PathBuf>, Vec<String>), String> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move { runtime.project_files(project, seat).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }
}
