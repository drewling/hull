use hull_core::{ContentBlock, ToolOutcome, ToolResult};

use crate::theme::ActiveHullTheme as _;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ShellStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
    Denied,
}

#[derive(serde::Deserialize)]
pub(super) struct ShellPage {
    pub(super) status: ShellStatus,
    exit_code: Option<i32>,
    cleanup_complete: Option<bool>,
    output: String,
    has_more: bool,
    gap: bool,
}

impl ShellPage {
    pub(super) fn from_result(
        call: &hull_core::ToolCall,
        result: Option<&ToolResult>,
    ) -> Option<Self> {
        if call.name() != "shell" {
            return None;
        }
        let text = match result?.outcome() {
            ToolOutcome::Success { content } => {
                let [ContentBlock::Text { text }] = content.as_slice() else {
                    return None;
                };
                text.as_str()
            }
            ToolOutcome::Error { message, .. } => {
                message.rsplit_once("\nRetained output page: ")?.1
            }
            _ => return None,
        };
        serde_json::from_str(text).ok()
    }

    pub(super) fn title(&self, call: &hull_core::ToolCall) -> String {
        let action = match call
            .arguments()
            .get("action")
            .and_then(serde_json::Value::as_str)
        {
            Some("start") => "Start background command",
            Some("read") => "Read command output",
            Some("cancel") => "Cancel command",
            _ => "Run command",
        };
        match self.status {
            ShellStatus::Failed => self.exit_code.map_or_else(
                || format!("{action} · Failed"),
                |code| format!("{action} · Exit code {code}"),
            ),
            ShellStatus::Completed => action.to_owned(),
            _ => format!("{action} · {}", self.status.label()),
        }
    }

    pub(super) fn details(&self) -> String {
        let mut details = Vec::new();
        if self.gap {
            details.push("Some command output is unavailable.");
        }
        if self.cleanup_complete == Some(false) {
            details.push("Process cleanup could not be confirmed.");
        }
        if self.output.is_empty() {
            details.push("No output on this page.");
        } else {
            details.push(self.output.trim_end());
        }
        if self.has_more {
            details.push("More output is available.");
        }
        super::clean_tool_output(&details.join("\n"))
    }
}

impl ShellStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Completed => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Denied => "Denied",
        }
    }

    pub(super) fn is_error(self) -> bool {
        matches!(self, Self::Failed | Self::Denied)
    }

    pub(super) fn color(self, cx: &gpui::App) -> gpui::Rgba {
        let theme = cx.hull_theme();
        match self {
            Self::Failed | Self::Denied => theme.status_error,
            Self::Queued | Self::Running => theme.status_waiting,
            Self::Completed | Self::Cancelled => theme.text_muted,
        }
    }

    pub(super) fn icon(self) -> gpui_kit::assets::IconName {
        use gpui_kit::assets::IconName;
        match self {
            Self::Queued | Self::Running => IconName::Timer,
            Self::Completed => IconName::Check,
            Self::Failed | Self::Denied => IconName::X,
            Self::Cancelled => IconName::CircleX,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ToolCall, ToolCallId};
    use serde_json::json;

    #[test]
    fn shell_page_preserves_process_failure_and_projects_output_without_json() {
        let id = ToolCallId::new();
        let call = ToolCall::new(id, "shell", json!({"action": "read"})).unwrap();
        let retained = json!({
            "task_id": "scratch-task",
            "status": "failed",
            "exit_code": 7,
            "cleanup_complete": false,
            "output": "[stdout] retained line\n",
            "next_offset": 23,
            "has_more": true,
            "gap": false,
        })
        .to_string();
        let result = ToolResult::new(
            id,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: retained.clone(),
                }],
            },
        );
        let report = ShellPage::from_result(&call, Some(&result)).unwrap();
        assert!(report.status.is_error());
        assert_eq!(report.title(&call), "Read command output · Exit code 7");
        assert_eq!(
            report.details(),
            "Process cleanup could not be confirmed.\n[stdout] retained line\nMore output is available."
        );

        let run = ToolCall::new(id, "shell", json!({"action": "run"})).unwrap();
        let error = ToolResult::new(
            id,
            ToolOutcome::Error {
                code: "process_failed".to_owned(),
                message: format!("Process failed.\nRetained output page: {retained}"),
            },
        );
        let report = ShellPage::from_result(&run, Some(&error)).unwrap();
        assert_eq!(report.title(&run), "Run command · Exit code 7");
    }
}
