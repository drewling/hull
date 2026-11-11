//! The Hull lead's tools. It has no project, so it never sees project file, shell or MCP tools:
//! it lists projects and messages their leads.

use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, schema, tool_error};
use crate::{ContentBlock, Runtime, RuntimeError};
use hull_core::{ProjectId, SeatId, ToolOutcome, ToolSchema};
use serde::Serialize;

pub(crate) const HULL_LEAD_PROMPT: &str = include_str!("../prompts/hull_lead.txt");

#[derive(Serialize)]
struct ProjectEntry {
    id: ProjectId,
    name: String,
    root: std::path::PathBuf,
    lead_seat: Option<String>,
    #[serde(skip)]
    lead: Option<SeatId>,
}

pub(crate) fn tool_schemas() -> Vec<ToolSchema> {
    vec![
        schema(
            "list_projects",
            serde_json::json!({
                "type": "object",
                "description": "List the user's projects with their ids, names, folders and lead seat names.",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        schema(
            "send_message",
            serde_json::json!({
                "type": "object",
                "description": "Send a message to a project's lead, for example to delegate work. An idle lead starts a turn with it; a busy lead gets it at its next turn. The lead replies by messaging you back.",
                "properties": {
                    "to": {"type": "string", "description": "`<project name> lead` or `<project id> lead`, as listed by list_projects."},
                    "text": {"type": "string", "description": "The message."}
                },
                "required": ["to", "text"],
                "additionalProperties": false
            }),
        ),
    ]
}

struct HostTool {
    schema: ToolSchema,
}

pub(super) fn registration(name: &str) -> Option<ToolRegistration> {
    tool_schemas()
        .into_iter()
        .find(|schema| schema.name == name)
        .map(|schema| ToolRegistration::new(std::sync::Arc::new(HostTool { schema })))
}

impl RuntimeTool for HostTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            Ok(match self.name() {
                "list_projects" => list_projects(runtime).await,
                "send_message" => {
                    super::messaging::send_message(runtime, invocation.context, &invocation.call)
                        .await
                }
                name => tool_error("unknown_tool", format!("`{name}` is not a Hull lead tool.")),
            })
        })
    }
}

async fn list_projects(runtime: &Runtime) -> ToolOutcome {
    match runtime.project_entries().await {
        Ok(entries) => match serde_json::to_string(&entries) {
            Ok(text) => ToolOutcome::Success {
                content: vec![ContentBlock::Text { text }],
            },
            Err(_) => tool_error("list_failed", "The project list could not be encoded."),
        },
        Err(_) => tool_error("list_failed", "The project list could not be read."),
    }
}

impl Runtime {
    async fn project_entries(&self) -> Result<Vec<ProjectEntry>, RuntimeError> {
        self.store_call(|store| {
            let mut entries = Vec::new();
            for project in store.list_projects(0, 500)?.projects {
                if project.archived_at.is_some() {
                    continue;
                }
                let lead = store.project_lead_designation(project.id)?.seat;
                let lead_seat = match lead {
                    Some(lead) => store.seat_label(lead)?.map(|(name, _)| name),
                    None => None,
                };
                entries.push(ProjectEntry {
                    id: project.id,
                    name: project.name,
                    root: project.root,
                    lead_seat,
                    lead,
                });
            }
            Ok(entries)
        })
        .await
    }

    /// The lead seat of the one active project that `to` (`<project name> lead` or
    /// `<project id> lead`) names.
    pub(crate) async fn project_lead_named(
        &self,
        to: &str,
    ) -> Result<Option<(ProjectId, SeatId)>, RuntimeError> {
        let to = to.trim();
        let Some(project_ref) = to
            .len()
            .checked_sub(" lead".len())
            .and_then(|end| to.get(..end).zip(to.get(end..)))
            .filter(|(_, suffix)| suffix.eq_ignore_ascii_case(" lead"))
            .map(|(project_ref, _)| project_ref.trim().to_owned())
        else {
            return Ok(None);
        };
        let mut leads = self.project_entries().await?.into_iter().filter(|entry| {
            entry.name.eq_ignore_ascii_case(&project_ref) || entry.id.to_string() == project_ref
        });
        Ok(match (leads.next(), leads.next()) {
            (Some(entry), None) => entry.lead.map(|lead| (entry.id, lead)),
            _ => None,
        })
    }
}
