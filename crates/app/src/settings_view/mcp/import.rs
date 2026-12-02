use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_core::{ProjectId, ProjectListItem};
use hull_runtime::{HostMcpImportAction, HostMcpImportDecision, HostMcpImportPreview};

use super::McpSettingsView;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ImportRetry {
    Projects,
    Preview(ProjectId),
}

pub(super) struct ImportDraft {
    pub projects: Vec<ProjectListItem>,
    pub next_offset: Option<usize>,
    pub source_name: Option<String>,
    pub source_project: Option<ProjectId>,
    pub preview: Option<HostMcpImportPreview>,
    pub choices: Vec<ImportChoice>,
    pub confirm_replace: bool,
    pub preview_expired: bool,
    pub retry: Option<ImportRetry>,
}

pub(super) struct ImportChoice {
    pub action: HostMcpImportAction,
    pub resolve_expanded: bool,
    pub rename: Entity<InputState>,
}

impl McpSettingsView {
    pub(super) fn set_import_action(
        &mut self,
        index: usize,
        token: &str,
        action: HostMcpImportAction,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        if let Some(draft) = &mut self.import_draft
            && draft
                .preview
                .as_ref()
                .is_some_and(|preview| preview.token == token)
            && let Some(choice) = draft.choices.get_mut(index)
        {
            choice.action = action;
            draft.confirm_replace = false;
            if !draft.preview_expired {
                draft.retry = None;
                self.error = None;
            }
            cx.notify();
        }
    }
}

impl ImportDraft {
    pub fn new() -> Self {
        Self {
            projects: Vec::new(),
            next_offset: None,
            source_name: None,
            source_project: None,
            preview: None,
            choices: Vec::new(),
            confirm_replace: false,
            preview_expired: false,
            retry: None,
        }
    }

    pub fn set_preview(
        &mut self,
        preview: HostMcpImportPreview,
        window: &mut Window,
        cx: &mut Context<McpSettingsView>,
        context: tokio_util::sync::CancellationToken,
    ) {
        let token = preview.token.clone();
        self.choices = preview
            .entries
            .iter()
            .map(|_| {
                let rename =
                    cx.new(|cx| InputState::new(window, cx).placeholder("New server name"));
                let context = context.clone();
                let token = token.clone();
                cx.subscribe(&rename, move |view, _, event, cx| {
                    if context.is_cancelled() || !matches!(event, InputEvent::Change) {
                        return;
                    }
                    if let Some(draft) = &mut view.import_draft
                        && draft
                            .preview
                            .as_ref()
                            .is_some_and(|preview| preview.token == token)
                    {
                        draft.confirm_replace = false;
                        if !draft.preview_expired {
                            draft.retry = None;
                            view.error = None;
                        }
                        cx.notify();
                    }
                })
                .detach();
                ImportChoice {
                    action: HostMcpImportAction::Skip,
                    resolve_expanded: false,
                    rename,
                }
            })
            .collect();
        self.preview = Some(preview);
        self.confirm_replace = false;
        self.preview_expired = false;
        self.retry = None;
    }

    pub fn decisions(&self, cx: &gpui::App) -> Option<Vec<HostMcpImportDecision>> {
        let preview = self.preview.as_ref()?;
        if preview.entries.len() != self.choices.len() {
            return None;
        }
        preview
            .entries
            .iter()
            .zip(&self.choices)
            .map(|(entry, choice)| {
                let action = match &choice.action {
                    HostMcpImportAction::Rename(_) => {
                        let name = choice.rename.read(cx).value().trim().to_owned();
                        if name.is_empty() {
                            return None;
                        }
                        HostMcpImportAction::Rename(name)
                    }
                    action => action.clone(),
                };
                Some(HostMcpImportDecision {
                    source_name: entry.name.clone(),
                    action,
                })
            })
            .collect()
    }
}
