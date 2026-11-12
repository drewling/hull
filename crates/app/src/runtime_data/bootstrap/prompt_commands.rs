use super::{ReadAdmission, RuntimeHostData, RuntimeProjectData};
use hull_core::ContentBlock;

pub(super) fn message_blocks(instruction: Option<String>, text: String) -> Vec<ContentBlock> {
    instruction
        .map(|instruction| vec![ContentBlock::Text { text: instruction }])
        .into_iter()
        .flatten()
        .chain(std::iter::once(ContentBlock::Text { text }))
        .collect()
}

pub(super) fn is_prompt_command(text: &str) -> bool {
    text.trim_start().starts_with('/')
}

pub(super) fn expand_registered_prompt_command(
    registry: &hull_runtime::commands::CommandRegistry,
    original_message: &str,
) -> Result<Option<hull_runtime::commands::ExpandedCommand>, String> {
    use hull_runtime::commands::{CommandError, CommandKind};

    let invocation = match registry.parse(original_message) {
        Ok(Some(invocation)) => invocation,
        Err(CommandError::InvalidArguments)
            if registry
                .matching_entry(original_message)
                .is_some_and(|entry| entry.kind != CommandKind::BuiltIn) =>
        {
            return Err(
                "Command arguments could not be read. Check the quoting and required arguments."
                    .to_owned(),
            );
        }
        Ok(None) | Err(_) => return Ok(None),
    };
    if invocation.entry.kind == CommandKind::BuiltIn {
        return Ok(None);
    }
    registry
        .expand(&invocation, registry.project_root())
        .map(Some)
        .map_err(|error| match error {
            CommandError::NotFound => {
                "That command is not available. Check its name and project command files."
                    .to_owned()
            }
            _ => "The command could not be loaded. Check its file and any referenced project files, then try again."
                .to_owned(),
        })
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
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err("Hull is busy. Try searching again.".to_owned()),
            ReadAdmission::Closed => {
                return Err("Hull stopped. Reopen the project and try again.".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        let user_root = self.user_root.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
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
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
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

    pub(crate) async fn expand_prompt_command(
        &self,
        original_message: &str,
    ) -> Result<hull_runtime::commands::ExpandedCommand, String> {
        use hull_runtime::commands::CommandKind;

        let registry = self.discover_commands().await?;
        let invocation = registry
            .parse(original_message)
            .map_err(|error| match error {
                hull_runtime::commands::CommandError::NotFound => {
                    "That command is not available. Check its name and project command files."
                        .to_owned()
                }
                _ => {
                    "Command arguments could not be read. Check the quoting and required arguments."
                        .to_owned()
                }
            })?
            .ok_or_else(|| "Start the message with a slash command.".to_owned())?;
        if invocation.entry.kind == CommandKind::BuiltIn {
            return Err(format!(
                "`/{}` is an app operation and cannot be used as a work prompt.",
                invocation.entry.name
            ));
        }
        registry
            .expand(&invocation, registry.project_root())
            .map_err(|_| {
                "The command could not be loaded. Check its file and any referenced project files, then try again."
                    .to_owned()
            })
    }
}
