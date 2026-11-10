use super::results::{
    append_prompt_command_diagnostics, append_prompt_command_retry, append_prompt_commands,
};
use super::{CommandPalette, PaletteState};
use gpui::{Context, Window};

pub(crate) fn prompt_command_arguments(query: &str, name: &str) -> String {
    query
        .trim()
        .strip_prefix('/')
        .and_then(|query| query.strip_prefix(name))
        .filter(|suffix| suffix.is_empty() || suffix.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or_default()
        .to_owned()
}

impl CommandPalette {
    /// Adds the project's prompt commands to the open palette. Dropping the task cancels a
    /// discovery that a newer open, retry or close has replaced.
    pub(super) fn refresh_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.discovery = cx.spawn_in(window, async move |this, cx| {
            let registry = data.discover_commands().await;
            let _ = this.update_in(cx, |palette, window, cx| {
                let mut items = palette.base_items.clone();
                match registry {
                    Ok(registry) => {
                        palette.notice = registry.incomplete_discovery_warning();
                        append_prompt_commands(&mut items, registry.entries());
                        append_prompt_command_diagnostics(&mut items, registry.diagnostics());
                    }
                    Err(error) => {
                        palette.notice = None;
                        append_prompt_command_retry(&mut items, &error);
                    }
                }
                palette.edit(window, cx, |state: &mut PaletteState| {
                    state.replace_items(items)
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::prompt_command_arguments;
    use crate::palette::PaletteResultId;
    use crate::palette::results::append_prompt_commands;
    use crate::palette::state::{PaletteEffect, PaletteKey, PaletteState};
    use hull_runtime::commands::CommandRegistry;
    use hull_runtime::skills::SkillRegistry;
    use std::path::Path;

    #[test]
    fn prompt_command_keeps_arguments_typed_after_palette_selection() {
        assert_eq!(
            prompt_command_arguments("/review-diff src/main.rs --base main", "review-diff"),
            "src/main.rs --base main"
        );
        assert_eq!(
            prompt_command_arguments("/review-diffish", "review-diff"),
            ""
        );
    }

    #[test]
    fn shared_discovery_command_keeps_palette_to_new_work_invocation() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/tests/fixtures/skills");
        let project = fixture.join("project");
        let user = fixture.join("user");
        let skills = SkillRegistry::discover(Some(&project), Some(&user));
        let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);
        let command = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .expect("the shared discovery fixture defines review-diff");
        let mut results = Vec::new();
        append_prompt_commands(&mut results, std::slice::from_ref(command));
        let mut palette = PaletteState::new(results);
        palette.insert_text("/review-diff inspect src/main.rs");
        palette.open();

        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(PaletteEffect::Execute(PaletteResultId::PromptCommand(
                "review-diff".to_owned()
            )))
        );
        assert_eq!(
            prompt_command_arguments(palette.query(), "review-diff"),
            "inspect src/main.rs"
        );
        assert!(
            command
                .source
                .as_ref()
                .is_some_and(|source| source.ends_with("project/.agents/commands/review-diff.md"))
        );
    }
}
