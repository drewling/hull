use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use hull_core::ProjectId;
use hull_runtime::{ProjectMcpStartupOutcome, ProjectMcpStartupServer, ProjectMcpTransportKind};

use crate::{
    components::{empty_state_note, loading_state, settings_section},
    runtime_data::{McpStartupSnapshotState, RuntimeHostData},
    theme::{
        ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE,
        SETTINGS_ROW_META_LINE_HEIGHT, SETTINGS_ROW_TEXT_GAP, spacing,
    },
};

const SNAPSHOT_ROW_MIN_HEIGHT: f32 = 58.0;

pub(super) struct McpSettingsView {
    data: Option<RuntimeHostData>,
    project: Option<ProjectId>,
    runtime_starting: bool,
    state: McpViewState,
    refresh_task: Option<Task<()>>,
}

enum McpViewState {
    NoProject,
    Loading,
    NoObservation,
    Unavailable,
    Snapshot {
        snapshot: hull_runtime::ProjectMcpStartupSnapshot,
        project_open_issue_recorded: bool,
    },
}

impl McpSettingsView {
    pub(super) fn new(
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        runtime_starting: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data: None,
            project: None,
            runtime_starting: false,
            state: McpViewState::NoProject,
            refresh_task: None,
        };
        view.set_context(data, project, runtime_starting, cx);
        view
    }

    pub(super) fn set_context(
        &mut self,
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        runtime_starting: bool,
        cx: &mut Context<Self>,
    ) {
        self.data = data;
        self.project = project;
        self.runtime_starting = runtime_starting;
        self.refresh(cx);
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_task.take();
        let Some(project) = self.project else {
            self.state = McpViewState::NoProject;
            return;
        };
        let Some(data) = self.data.clone() else {
            self.state = if self.runtime_starting {
                McpViewState::Loading
            } else {
                McpViewState::Unavailable
            };
            return;
        };
        self.state = McpViewState::Loading;
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = data.mcp_startup_snapshot_state(project).await;
            this.update(cx, |view, cx| {
                view.refresh_task = None;
                view.state = match result {
                    McpStartupSnapshotState::NoObservation => McpViewState::NoObservation,
                    McpStartupSnapshotState::Unavailable => McpViewState::Unavailable,
                    McpStartupSnapshotState::Snapshot {
                        snapshot,
                        project_open_issue_recorded,
                    } => McpViewState::Snapshot {
                        snapshot,
                        project_open_issue_recorded,
                    },
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.state {
            McpViewState::NoProject => {
                empty_state_note("Open a project to see its MCP servers.", cx).into_any_element()
            }
            McpViewState::Loading => loading_state("Reading MCP servers for this project…", cx)
                .id("mcp-servers-loading")
                .role(gpui::Role::Status)
                .aria_label("Reading MCP servers for this project…")
                .into_any_element(),
            McpViewState::NoObservation => {
                empty_state_note("No successful observation yet for this project.", cx)
                    .into_any_element()
            }
            McpViewState::Unavailable => {
                empty_state_note("MCP servers couldn't be read for this project.", cx)
                    .id("mcp-servers-unavailable")
                    .role(gpui::Role::Status)
                    .aria_label("MCP servers couldn't be read for this project.")
                    .into_any_element()
            }
            McpViewState::Snapshot {
                snapshot,
                project_open_issue_recorded,
            } => {
                let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));
                if *project_open_issue_recorded {
                    content = content.child(empty_state_note(
                        "A project-open issue is recorded; its recency is unknown.",
                        cx,
                    ));
                }
                if snapshot.servers.is_empty() {
                    content = content.child(empty_state_note(
                        "No MCP servers were configured at the last project open. Add servers in .mcp.json in your project folder, then quit and reopen Hull to refresh this list.",
                        cx,
                    ));
                } else {
                    content = content.child(self.render_servers(snapshot, cx));
                }
                content.into_any_element()
            }
        }
    }

    fn render_servers(
        &self,
        snapshot: &hull_runtime::ProjectMcpStartupSnapshot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(
                snapshot
                    .servers
                    .iter()
                    .map(|server| self.render_server(server, cx)),
            )
            .into_any_element()
    }

    fn render_server(
        &self,
        server: &ProjectMcpStartupServer,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let name = safe_server_name(server.name.as_deref());
        let transport = match server.transport.as_ref() {
            Some(ProjectMcpTransportKind::Stdio) => "stdio",
            Some(ProjectMcpTransportKind::StreamableHttp) => "Streamable HTTP",
            None => "Unknown transport",
        };
        let outcome = match &server.outcome {
            ProjectMcpStartupOutcome::Registered => "Registered",
            ProjectMcpStartupOutcome::Skipped => "Skipped",
            ProjectMcpStartupOutcome::Unknown => "Unknown",
        };
        div()
            .w_full()
            .min_w_0()
            .min_h(px(SNAPSHOT_ROW_MIN_HEIGHT))
            .flex()
            .items_start()
            .gap(px(spacing::MD))
            .py(px(spacing::XS))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(SETTINGS_ROW_TEXT_GAP))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(BODY_SIZE))
                            .line_height(px(BODY_LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(transport),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .self_center()
                    .text_size(px(META_SIZE))
                    .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(outcome),
            )
            .into_any_element()
    }
}

impl Render for McpSettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle = match &self.state {
            McpViewState::Snapshot {
                project_open_issue_recorded: true,
                ..
            } => "Last successful registration",
            _ => "As of the last project open",
        };
        settings_section("MCP servers", subtitle, None, self.render_content(cx), cx)
    }
}

fn safe_server_name(name: Option<&str>) -> String {
    // Configured names are untrusted display text; suppress control and bidi formatting characters.
    let cleaned = name
        .unwrap_or_default()
        .chars()
        .filter(|character| {
            !character.is_control()
                && !matches!(
                    character,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Unnamed server".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::safe_server_name;

    #[test]
    fn server_names_drop_control_and_bidi_characters() {
        assert_eq!(safe_server_name(Some("MCP\u{202e}\nserver")), "MCPserver");
    }

    #[test]
    fn missing_or_blank_server_names_use_neutral_copy() {
        assert_eq!(safe_server_name(None), "Unnamed server");
        assert_eq!(safe_server_name(Some(" \u{200e} ")), "Unnamed server");
    }
}
