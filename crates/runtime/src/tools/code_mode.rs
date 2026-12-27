use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashSet},
    future::Future,
    io::Write,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hull_core::{ContentBlock, ProviderCallId, ToolCall, ToolCallId, ToolOutcome, ToolSchema};
use rquickjs::{AsyncContext, AsyncRuntime, CatchResultExt, Function, Promise, function::Async};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::{
    ToolBackend, ToolRegistration,
    tool_dispatch::{Record, TOOL_RESULT_LIMIT, TOOL_TIMED_OUT},
};

use super::{
    NativeSearchContext, ToolExecutionContext, schema as tool_schema, tool_error, tool_success,
};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_SCRIPT_BYTES: usize = 64 * 1024;
const MAX_CALLS: usize = 32;
const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
/// A call's result above this goes to a file instead of into the script's memory.
const MAX_NESTED_BYTES: usize = 4 * 1024 * 1024;
const PREVIEW_BYTES: usize = 32 * 1024;
const MAX_NESTED_IMAGES: usize = 4;

/// The tools declared to the model. A script reaches every other tool.
const DECLARED: [&str; 10] = [
    "shell",
    "project.read_file",
    "project.apply_patch",
    "web_search",
    "skill",
    "todo",
    "code_mode",
    "send_message",
    "project.ask_user",
    "answer_decision",
];

/// Tools that wait on the user or a teammate, or end the turn, so a script cannot call them.
const DIRECT_ONLY: [&str; 4] = [
    "code_mode",
    "project.ask_user",
    "answer_decision",
    "send_message",
];

pub(crate) fn is_declared(name: &str) -> bool {
    DECLARED.contains(&name)
}

const DESCRIPTION: &str = "Run async JavaScript that calls Hull tools with `await tools[name](args)`, then return a value or call text(value). Call here any tool your instructions name that is not declared to you. api(group) returns a group's tools and arguments; toolSchema(name) returns one tool's full schema. Batch independent reads in one script with Promise.all. Calls return {status, detail}, plus .text (an array of strings) and .json on success; check status. image(result) shows you a returned image. Output over 64 KB is saved to a file to read with shell. At most 32 calls. Ask, answer decisions and send messages directly.";

/// The group a tool is listed under, and what the group holds.
fn group(name: &str) -> (&str, &'static str) {
    if let Some(server) = name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
    {
        return (&name[..5 + server.0.len()], "MCP server");
    }
    match name {
        "project.write_file"
        | "project.edit"
        | "project.grep"
        | "project.glob"
        | "project.list_dir"
        | "project.set_working_directory"
        | "project.list_retained_worktrees" => (
            "files",
            "write, edit, search and list files; working folder and worktrees",
        ),
        "project.list_active_work"
        | "project.read_work_outcome"
        | "project.cancel_work"
        | "withdraw_question" => (
            "work",
            "teammates' progress and results, cancel work, withdraw your question",
        ),
        name if name.contains("routine") => ("routines", "run work later or on repeat"),
        name if name.starts_with("project.") => {
            ("team", "seats, pods and missions; rename the project")
        }
        "web_fetch" => ("web", "read a web page"),
        _ => (
            "hull",
            "projects, chat history search, MCP servers, learned profile, skill install",
        ),
    }
}

/// The `code_mode` schema: one line for each group of tools a script can reach.
pub(crate) fn schema(code_only: &[ToolSchema]) -> ToolSchema {
    let mut description = DESCRIPTION.to_owned();
    let groups: BTreeMap<_, _> = code_only.iter().map(|tool| group(&tool.name)).collect();
    if !groups.is_empty() {
        description.push_str("\nGroups:");
        for (name, summary) in groups {
            description.push_str(&format!("\n- {name}: {summary}"));
        }
    }
    if code_only
        .iter()
        .any(|tool| tool.name.starts_with("mcp__computer-use__"))
    {
        description.push_str("\nUse computer tools for UI, APIs or files for data. Open pages and local files with launch_app and only urls, behind the user's work; never script or start another browser, and close what you opened. Act and look in one call: const r = await tools[\"mcp__computer-use__run_steps\"]({pid, window_id, steps:[{tool:\"click\",args:{x,y}}], observe:{include_screenshot:true}}); image(r); return r.text");
    }
    tool_schema(
        "code_mode",
        serde_json::json!({
            "type": "object",
            "description": description,
            "properties": {"code": {"type": "string"}},
            "required": ["code"],
            "additionalProperties": false
        }),
    )
}

/// One tool as `api` returns it: its name, arguments and first sentence.
fn signature(tool: &ToolSchema) -> String {
    let required: Vec<_> = tool.schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut arguments: Vec<_> = tool.schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let optional = !required.contains(&name.as_str());
            let mark = if optional { "?" } else { "" };
            let kind = value["type"]
                .as_str()
                .map(|kind| format!(": {kind}"))
                .unwrap_or_default();
            (optional, format!("{name}{mark}{kind}"))
        })
        .collect();
    arguments.sort_by_key(|(optional, _)| *optional);
    let arguments: Vec<_> = arguments
        .into_iter()
        .map(|(_, argument)| argument)
        .collect();
    let summary = tool.schema["description"].as_str().unwrap_or_default();
    let summary = summary.lines().next().unwrap_or_default();
    let summary = summary.split(". ").next().unwrap_or_default();
    let summary: String = summary.chars().take(200).collect();
    format!("{}({}): {summary}", tool.name, arguments.join(", "))
}

/// What `api` returns for each group.
fn api_listing(schemas: &[ToolSchema]) -> BTreeMap<String, String> {
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for tool in schemas.iter().filter(|tool| !is_declared(&tool.name)) {
        groups
            .entry(group(&tool.name).0.to_owned())
            .or_default()
            .push(signature(tool));
    }
    groups
        .into_iter()
        .map(|(name, mut tools)| {
            tools.sort();
            (name, tools.join("\n"))
        })
        .collect()
}

/// What a script can reach, taken with the turn's declared tools. The live registry drops an idle
/// server's tools, so nothing here is read from it again.
pub(crate) struct ScriptTools {
    names: Vec<String>,
    schemas: Vec<ToolSchema>,
    /// Calls that run in the order made: computer calls, which act through one worker, and file
    /// changes, where a second edit needs the first one's result.
    ordered: HashSet<String>,
}

impl ScriptTools {
    pub(crate) fn new(tools: &BTreeMap<String, ToolRegistration>) -> Self {
        let mut ordered: HashSet<String> =
            ["project.write_file", "project.edit", "project.apply_patch"]
                .map(String::from)
                .into();
        let schemas = tools
            .iter()
            .map(|(name, tool)| {
                let mut schema = tool.schema().clone();
                if let ToolBackend::Mcp { session, .. } = &tool.backend {
                    if session.run_server().is_some() {
                        ordered.insert(name.clone());
                    }
                    if let Some(instructions) = session.instructions() {
                        schema.schema["x-hull-server-instructions"] = instructions.into();
                    }
                }
                schema
            })
            .collect();
        Self {
            names: tools.keys().cloned().collect(),
            schemas,
            ordered,
        }
    }
}

pub(crate) struct CodeModeContext {
    pub(crate) tools: Arc<ScriptTools>,
    pub(crate) feedback:
        tokio::sync::mpsc::UnboundedSender<Result<Vec<hull_core::Message>, crate::RuntimeError>>,
}

pub(super) async fn execute(
    mut context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> ToolOutcome {
    let Some(state) = context.code_mode.clone() else {
        return tool_error(
            "code_mode_unavailable",
            "Code mode is unavailable in this context.",
        );
    };
    let Some(provider_id) = call.provider_call_id().cloned() else {
        return tool_error(
            "invalid_tool_arguments",
            "Code mode requires a provider tool call.",
        );
    };
    let Some(code) = call
        .arguments()
        .get("code")
        .and_then(serde_json::Value::as_str)
    else {
        return tool_error(
            "invalid_tool_arguments",
            "Code mode requires JavaScript source.",
        );
    };
    let code = code.to_owned();
    context.code_mode_scope = Some(call.id());
    let tools = state.tools.clone();
    let child = cancellation.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let stopped = child.clone();
    let workers = context.runtime.inner.store_workers.clone();
    // Shared so a lost worker still reports the calls it made.
    let calls = Arc::new(Mutex::new(CallLog::default()));
    // The interpreter is not `Send`, so a blocking thread drives it and its promises.
    let worker = workers.spawn_blocking({
        let calls = calls.clone();
        let handle = tokio::runtime::Handle::current();
        move || {
            handle.block_on(run_worker(
                context,
                provider_id,
                (code, tools),
                (child, calls),
                native_search,
            ))
        }
    });
    let result = tokio::select! {
        () = cancellation.cancelled() => return ToolOutcome::Cancelled,
        result = worker => result,
    };
    match result {
        _ if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        Ok((Ok(output), mut images)) if !stopped.is_cancelled() => {
            if let Some(outcome) = refused_call_outcome(&calls, &output) {
                return outcome;
            }
            let omitted = images.len().saturating_sub(MAX_NESTED_IMAGES);
            images.truncate(MAX_NESTED_IMAGES);
            let omitted = if omitted == 0 {
                String::new()
            } else {
                let indexes = ((MAX_NESTED_IMAGES + 1)..=images.len() + omitted)
                    .map(|index| index.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "\nImage {indexes} omitted (Code Mode returns its first {MAX_NESTED_IMAGES} images)."
                )
            };
            let mut outcome = tool_success(format!("{output}{omitted}{}", call_summary(&calls)));
            if let ToolOutcome::Success { content } = &mut outcome {
                content.extend(images);
            }
            outcome
        }
        Ok((Err(error), _)) if !stopped.is_cancelled() => {
            let detail: String = error.message.trim_end().chars().take(512).collect();
            let output = if error.output.is_empty() {
                String::new()
            } else {
                format!("\nOutput before failure:\n{}", error.output)
            };
            tool_error(
                "code_mode_failed",
                format!(
                    "Code execution failed: {detail}{output}\nCheck tool effects before retrying.{}",
                    call_summary(&calls)
                ),
            )
        }
        _ => tool_error(
            "code_mode_failed",
            format!(
                "A call ended without a result or the worker failed, so the script was stopped. Its remaining steps did not run. A call marked unknown may or may not have finished. Check tool effects before retrying.{}",
                call_summary(&calls)
            ),
        ),
    }
}

#[derive(Default)]
struct CallLog {
    started: Vec<String>,
    refused: usize,
    /// Says which team files the calls wrote.
    team_files: Vec<String>,
}

/// The calls made so far, one per line, or nothing when the script made none.
fn call_summary(calls: &Mutex<CallLog>) -> String {
    let calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
    let unsuccessful = calls
        .started
        .iter()
        .filter(|call| !call.ends_with(": success"))
        .count()
        + calls.refused;
    let total = calls.started.len() + calls.refused;
    let mut summary = if total == 0 {
        String::new()
    } else if unsuccessful == 0 {
        format!("\nTool calls:\n{}", calls.started.join("\n"))
    } else {
        format!(
            "\nTool calls ({unsuccessful} of {total} did not succeed; the script finishing does not mean they did):\n{}{}",
            calls.started.join("\n"),
            if calls.refused == 0 {
                String::new()
            } else {
                format!(
                    "\n{} call{} not started (call limit)",
                    calls.refused,
                    if calls.refused == 1 { " was" } else { "s were" }
                )
            },
        )
    };
    for note in &calls.team_files {
        summary.push('\n');
        summary.push_str(note);
    }
    summary
}

fn refused_call_outcome(calls: &Mutex<CallLog>, output: &str) -> Option<ToolOutcome> {
    let refused = calls.lock().unwrap_or_else(PoisonError::into_inner).refused;
    (refused > 0).then(|| tool_error("tool_limit", format!("{output}{}", call_summary(calls))))
}

/// A nested call's result for the script, its status, its images and any team file note.
type NestedResult = Result<(String, &'static str, Vec<ContentBlock>, Option<String>), String>;

/// A call that was started, or the answer to one that was not.
type Started = Result<(usize, tokio::task::JoinHandle<NestedResult>), String>;

/// The script's tool calls. Only the script's thread touches it.
struct NestedCalls {
    context: ToolExecutionContext,
    provider_id: ProviderCallId,
    cancellation: CancellationToken,
    available: Vec<String>,
    /// See [`ScriptTools::ordered`].
    ordered: HashSet<String>,
    /// Closes when the latest ordered call has finished.
    ordered_tail: RefCell<Option<oneshot::Receiver<()>>>,
    native_search: Option<NativeSearchContext>,
    calls: Arc<Mutex<CallLog>>,
    deadline: Rc<Cell<Instant>>,
    /// Images the calls returned, and those the script passed to `image`.
    returned: RefCell<Vec<ContentBlock>>,
    shown: RefCell<Vec<ContentBlock>>,
}

impl NestedCalls {
    /// Starts a call now, in the order the script made it, and resolves with its result.
    fn call(
        self: Rc<Self>,
        name: String,
        arguments: String,
    ) -> impl Future<Output = Result<String, String>> {
        let started = self.start(&name, arguments);
        async move {
            match started? {
                Ok((index, task)) => {
                    let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
                    self.record(index, &name, result)
                }
                Err(refusal) => Ok(refusal),
            }
        }
    }

    fn start(&self, name: &str, arguments: String) -> Result<Started, String> {
        // A script that catches a stopped call's error must not start another.
        if self.cancellation.is_cancelled() {
            return Err("the script was stopped".into());
        }
        let refusal = |code, message: String| {
            serde_json::to_string(&tool_error(code, message))
                .map(Err)
                .map_err(|error| error.to_string())
        };
        // A script can reach the bridge without `tools`, which offers only these names.
        if !self.available.iter().any(|tool| tool == name) {
            return Err(format!("{name} cannot be called from a script"));
        }
        // Listed as unknown until it returns, so a stall still shows the call was started.
        let index = {
            let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
            if calls.started.len() >= MAX_CALLS {
                calls.refused += 1;
                return refusal(
                    "tool_limit",
                    format!("Code mode permits at most {MAX_CALLS} tool calls."),
                );
            }
            calls.started.push(format!("{name}: unknown"));
            calls.started.len() - 1
        };
        let native_search = self
            .native_search
            .as_ref()
            .filter(|_| name == "web_search")
            .and_then(|search| {
                NativeSearchContext::new(search.provider.clone(), search.route.clone())
            });
        let call = invoke(
            self.context.clone(),
            self.provider_id.clone(),
            (name.to_owned(), arguments),
            self.cancellation.clone(),
            native_search,
        );
        let turn = self.ordered.contains(name).then(|| {
            let (done, next) = oneshot::channel::<()>();
            (self.ordered_tail.replace(Some(next)), done)
        });
        let task = tokio::spawn(async move {
            let Some((previous, _done)) = turn else {
                return call.await;
            };
            if let Some(previous) = previous {
                // Closed, never sent: dropping `_done` is the signal.
                previous.await.ok();
            }
            call.await
        });
        Ok(Ok((index, task)))
    }

    /// Keeps what `image(result)` passed, if a call in this script returned it.
    fn show(&self, images: &str) {
        let Ok(asked) = serde_json::from_str::<Vec<ContentBlock>>(images) else {
            return;
        };
        let mut shown = self.shown.borrow_mut();
        let returned = self.returned.borrow();
        for image in asked {
            if returned.contains(&image) && !shown.contains(&image) {
                shown.push(image);
            }
        }
    }

    fn record(&self, index: usize, name: &str, result: NestedResult) -> Result<String, String> {
        // Only the script's own time counts; each call has its own limit.
        self.deadline.set(Instant::now() + TOOL_RESULT_LIMIT);
        let status = result.as_ref().map_or("unknown", |(_, status, ..)| *status);
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = calls.started.get_mut(index) {
            *entry = format!("{name}: {status}");
        }
        result.map(|(output, _, nested, team_file)| {
            if let Some(note) = team_file
                && !calls.team_files.contains(&note)
            {
                calls.team_files.push(note);
            }
            let mut returned = self.returned.borrow_mut();
            for image in nested {
                if !returned.contains(&image) {
                    returned.push(image);
                }
            }
            output
        })
    }
}

async fn run_worker(
    context: ToolExecutionContext,
    provider_id: ProviderCallId,
    (code, tools): (String, Arc<ScriptTools>),
    (cancellation, calls): (CancellationToken, Arc<Mutex<CallLog>>),
    native_search: Option<NativeSearchContext>,
) -> (Result<String, RunFailure>, Vec<ContentBlock>) {
    let mut names = tools.names.clone();
    let schemas = tools.schemas.clone();
    names.retain(|name| !DIRECT_ONLY.contains(&name.as_str()));
    let summary_calls = calls.clone();
    let deadline = Rc::new(Cell::new(Instant::now() + TOOL_RESULT_LIMIT));
    let nested = Rc::new(NestedCalls {
        context,
        provider_id,
        cancellation: cancellation.clone(),
        available: names.clone(),
        ordered: tools.ordered.clone(),
        ordered_tail: RefCell::default(),
        native_search,
        calls,
        deadline: deadline.clone(),
        returned: RefCell::default(),
        shown: RefCell::default(),
    });
    let calling = nested.clone();
    let showing = nested.clone();
    let result = run(
        &code,
        &names,
        schemas,
        (cancellation, deadline),
        move |name, arguments| calling.clone().call(name, arguments),
        move |images| showing.show(&images),
    )
    .await;
    // Both hold each image once, and only returned ones are shown.
    let images = nested.shown.take();
    let unsent = nested.returned.borrow().len() - images.len();
    let result = result.map(|mut output| {
        if unsent > 0 {
            output.push_str(&format!(
                "\n{unsent} returned image(s) not sent. Pass a call's result to image(result) to see it."
            ));
        }
        output
    });
    let reserved_bytes = call_summary(&summary_calls).len();
    let result = match result {
        Ok(output) => Ok(capped_output(output, reserved_bytes)),
        Err(RunFailure { message, output }) => {
            let reserved_bytes = reserved_bytes + message.len();
            Err(RunFailure {
                output: capped_output(output, reserved_bytes),
                message,
            })
        }
    };
    (result, images)
}

async fn invoke(
    mut context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, String),
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> NestedResult {
    let state = context.code_mode.take().ok_or("code mode unavailable")?;
    let arguments = serde_json::from_str(&input.1).map_err(|error| error.to_string())?;
    let call = ToolCall::new(ToolCallId::new(), input.0, arguments)
        .map_err(|error| error.to_string())?
        .with_provider_call_id(provider_id);
    let runtime = context.runtime.clone();
    // Boxed, as in `run_tool`: the watch would otherwise copy a large future onto the stack.
    let (ran, team_file) =
        crate::team_definition_file::watch_team_file_write(Box::pin(runtime.run_tool_call(
            context,
            call,
            cancellation.clone(),
            native_search,
            Record::Script,
        )))
        .await;
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) => {
            let detail = error.to_string();
            cancellation.cancel();
            drop(state.feedback.send(Err(error)));
            return Err(detail);
        }
    };
    // The parent may already have ended on cancellation.
    drop(state.feedback.send(Ok(ran.feedback)));
    let Some(outcome) = ran.message.content().iter().find_map(|block| match block {
        ContentBlock::ToolResult(result) => Some(result.outcome()),
        _ => None,
    }) else {
        return Err("the call returned no result".into());
    };
    if matches!(outcome, ToolOutcome::Cancelled) {
        // Stop the script only: a cancelled run already ends through the parent's token, and
        // a stopped script must reach the model as an error, not end the run.
        cancellation.cancel();
        return Err("tool was cancelled".into());
    }
    if matches!(outcome, ToolOutcome::Error { code, .. } if code == TOOL_TIMED_OUT) {
        // Stop here, so the script cannot retry a call that may have acted.
        cancellation.cancel();
        return Err("tool timed out".into());
    }
    let status = match outcome {
        ToolOutcome::Success { .. } => "success",
        ToolOutcome::Error { .. } => "error",
        ToolOutcome::Denied { .. } => "denied",
        ToolOutcome::Cancelled => "cancelled",
    };
    let images = images_from(outcome);
    let team_file = team_file.filter(|_| status == "success");
    serde_json::to_string(outcome)
        .map(|output| {
            (
                bounded_result(output, outcome, status),
                status,
                images,
                team_file,
            )
        })
        .map_err(|error| error.to_string())
}

fn images_from(outcome: &ToolOutcome) -> Vec<ContentBlock> {
    match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .filter(|block| matches!(block, ContentBlock::Image { .. }))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// Saves output that is too large to pass on, readable by this user only.
fn save_output(text: &str) -> std::io::Result<std::path::PathBuf> {
    let mut file = tempfile::Builder::new()
        .prefix("hull-output-")
        .suffix(".txt")
        .tempfile()?;
    file.write_all(text.as_bytes())?;
    file.into_temp_path().keep().map_err(|error| error.error)
}

fn saved_note(text: &str) -> String {
    match save_output(text) {
        Ok(path) => format!(
            "The full output is in {}; search or read parts of it with shell.",
            path.display()
        ),
        Err(error) => format!("The full output could not be saved: {error}."),
    }
}

/// A call's result as the script gets it: a preview and a file path when it is too large to hold.
fn bounded_result(output: String, outcome: &ToolOutcome, status: &str) -> String {
    if output.len() <= MAX_NESTED_BYTES {
        return output;
    }
    let text = match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => output,
    };
    let preview = &text[..text.floor_char_boundary(PREVIEW_BYTES)];
    let mut shown = vec![serde_json::json!({"type":"text","value":{"text":preview}})];
    shown.extend(
        images_from(outcome)
            .iter()
            .filter_map(|image| serde_json::to_value(image).ok()),
    );
    serde_json::json!({
        "status": status, "note": saved_note(&text), "detail": {"content": shown}
    })
    .to_string()
}

/// The script's output, cut to what the model is sent, with the rest in a file.
fn capped_output(mut output: String, reserved_bytes: usize) -> String {
    let total = output.len();
    if total.saturating_add(reserved_bytes) <= MAX_OUTPUT_BYTES {
        return output;
    }
    let marker = format!(
        "\n[Output of {total} bytes truncated. {} The tool calls below already ran; do not rerun them.]",
        saved_note(&output)
    );
    let room = MAX_OUTPUT_BYTES.saturating_sub(reserved_bytes + marker.len());
    output.truncate(output.floor_char_boundary(room));
    output.push_str(&marker);
    output
}

/// What to call instead of a name the script's `tools` does not have, such as
/// `project__read_file` for `project.read_file`.
fn unlisted_tool(name: &str, listed: &[String]) -> String {
    let advice = listed_spelling(name, listed)
        .unwrap_or_else(|| "Object.keys(tools) lists the names you can call.".into());
    format!("The script read tools[{name:?}], which is not a tool here. {advice}")
}

/// How to call the tool `name` misspells, if it names one.
fn listed_spelling(name: &str, listed: &[String]) -> Option<String> {
    let spelling = |name: &str| {
        name.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let wanted = spelling(name);
    if let Some(tool) = DIRECT_ONLY.iter().find(|tool| spelling(tool) == wanted) {
        return Some(format!("Call {tool} directly, not from code."));
    }
    let tool = listed.iter().find(|tool| spelling(tool) == wanted)?;
    Some(format!("The listed name is tools[\"{tool}\"]."))
}

/// The hint for `tools.<namespace>.<tool>`, which fails on the missing namespace. Only when the
/// property read from it spells a real tool, so other undefined values are left alone.
fn nested_tool(namespace: &str, error: &str, listed: &[String]) -> Option<String> {
    let property = error
        .split_once("cannot read property '")?
        .1
        .strip_suffix("' of undefined")?;
    [format!("{namespace}.{property}"), property.to_owned()]
        .iter()
        .find_map(|name| {
            let advice = listed_spelling(name, listed)?;
            Some(format!(
                "tools has no {namespace:?} namespace: each tool is one name. {advice}"
            ))
        })
}

struct RunFailure {
    message: String,
    output: String,
}

impl From<String> for RunFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            output: String::new(),
        }
    }
}

/// Waits out a `setTimeout`, until Stop or the script's time limit.
async fn sleep(
    milliseconds: f64,
    cancellation: CancellationToken,
    deadline: Rc<Cell<Instant>>,
) -> bool {
    let asked = Duration::try_from_secs_f64(milliseconds / 1000.0).unwrap_or_default();
    let until = Instant::now()
        .checked_add(asked)
        .map_or(deadline.get(), |until| until.min(deadline.get()));
    tokio::select! {
        () = cancellation.cancelled() => false,
        () = tokio::time::sleep_until(until.into()) => Instant::now() < deadline.get(),
    }
}

/// Runs the script until it and every call it started have finished.
async fn run<F>(
    code: &str,
    tools: &[String],
    schemas: Vec<ToolSchema>,
    (cancellation, deadline): (CancellationToken, Rc<Cell<Instant>>),
    invoke: impl Fn(String, String) -> F + 'static,
    show: impl Fn(String) + 'static,
) -> Result<String, RunFailure>
where
    F: Future<Output = Result<String, String>> + 'static,
{
    if code.len() > MAX_SCRIPT_BYTES {
        return Err("Code is too long.".to_owned().into());
    }
    let runtime = AsyncRuntime::new().map_err(|error| error.to_string())?;
    runtime.set_memory_limit(MEMORY_LIMIT).await;
    runtime.set_max_stack_size(1024 * 1024).await;
    let (stop, limit) = (cancellation.clone(), deadline.clone());
    runtime
        .set_interrupt_handler(Some(Box::new(move || {
            stop.is_cancelled() || Instant::now() >= limit.get()
        })))
        .await;
    let context = AsyncContext::full(&runtime)
        .await
        .map_err(|error| error.to_string())?;
    let api = serde_json::to_string(&api_listing(&schemas)).map_err(|error| error.to_string())?;
    let names = serde_json::to_string(tools).map_err(|error| error.to_string())?;
    let prelude = format!(
        r#"globalThis.ALL_TOOLS = {names};
const output = [];
globalThis.text = value => output.push(typeof value === 'string' ? value : JSON.stringify(value));
const groups = {api};
globalThis.api = group => groups[group] ?? `Groups: ${{Object.keys(groups).join(', ')}}`;
globalThis.toolSchema = name => {{ const schema = __tool_schema(String(name)); return schema === undefined ? undefined : JSON.parse(schema); }};
globalThis.image = result => {{
  const images = result?.detail?.content?.filter(block => block.type === 'image') ?? [];
  if (images.length) __show(JSON.stringify(images));
  else output.push('image(result): that result has no image.');
}};
globalThis.setTimeout = (callback, milliseconds = 0) => {{ __sleep(milliseconds).then(callback); }};
const known = new Set(ALL_TOOLS);
let __unlisted;
const toolResult = value => {{
  const result = JSON.parse(value);
  if (result.status === 'success') result.text = result.detail.content
    .filter(block => block.type === 'text')
    .map(block => block.value.text);
  if (result.text?.length === 1) Object.defineProperty(result, 'json', {{ enumerable: true, configurable: true, get() {{
    let json;
    // Not JSON leaves .json undefined. Running out of memory, which QuickJS throws as null, does not.
    try {{ json = JSON.parse(result.text[0]); }} catch (error) {{ if (!(error instanceof SyntaxError)) throw new Error('out of memory reading .json; ask the tool for less'); }}
    Object.defineProperty(result, 'json', {{ value: json, enumerable: true }});
    return json;
  }} }});
  return result;
}};
globalThis.tools = new Proxy(Object.create(null), {{
  get: (_, name) => {{
    __unlisted = undefined;
    if (known.has(name)) return async args => toolResult(await __tool(name, JSON.stringify(args ?? {{}})));
    if (typeof name === 'string') __unlisted = name;
  }},
  has: (_, name) => known.has(name),
  ownKeys: () => ALL_TOOLS,
  getOwnPropertyDescriptor: (_, name) => known.has(name) ? {{ configurable: true, enumerable: true, value: undefined }} : undefined
}});"#
    );
    let script = format!("(async () => {{ {code}\n }})()");
    let limit = deadline.clone();
    let started = context
        .with(move |ctx| {
            let start = || {
                let bridge = Function::new(
                    ctx.clone(),
                    Async(move |name: String, arguments: String| {
                        let call = invoke(name, arguments);
                        async move { call.await.map_err(|_| rquickjs::Error::Unknown) }
                    }),
                )?;
                let sleeper = Function::new(
                    ctx.clone(),
                    Async(move |milliseconds: f64| {
                        let slept = sleep(milliseconds, cancellation.clone(), limit.clone());
                        async move { slept.await.then_some(()).ok_or(rquickjs::Error::Unknown) }
                    }),
                )?;
                let reader = Function::new(ctx.clone(), move |name: String| {
                    schemas
                        .iter()
                        .find(|schema| schema.name == name)
                        .map(|schema| schema.schema.to_string())
                })?;
                let globals = ctx.globals();
                globals.set("__tool", bridge)?;
                globals.set("__sleep", sleeper)?;
                globals.set("__tool_schema", reader)?;
                globals.set("__show", Function::new(ctx.clone(), show)?)?;
                ctx.eval::<(), _>(prelude)?;
                globals.set("__result", ctx.eval::<Promise<'_>, _>(script)?)
            };
            start().catch(&ctx).map_err(|error| error.to_string())
        })
        .await;
    // A call the script never awaited still finishes. A job that throws, as an interrupted one
    // does, leaves the rest to run.
    while runtime.idle().await.is_err() {}
    context
        .with(|ctx| {
            let result = started.and_then(|()| {
                let promise: Promise<'_> = ctx
                    .globals()
                    .get("__result")
                    .map_err(|error| error.to_string())?;
                match promise.result::<rquickjs::Value<'_>>() {
                    None if Instant::now() >= deadline.get() => {
                        Err("the script ran out of time".to_owned())
                    }
                    None => Err("the script awaits a promise that never settles".to_owned()),
                    Some(result) => result
                        .and_then(|value| ctx.globals().set("__result", value))
                        .and_then(|()| {
                            ctx.eval::<(), _>("if (__result !== undefined) text(__result)")
                        })
                        .catch(&ctx)
                        .map_err(|error| error.to_string()),
                }
            });
            let output = ctx
                .eval::<String, _>("output.join('\\n')")
                .map_err(|error| error.to_string())?;
            match result {
                Ok(()) => Ok(output),
                Err(mut message) => {
                    // Reading an unlisted name stays undefined, so a later failed call mentions it.
                    if let Some(line) = message.lines().next()
                        && let Ok(name) = ctx.eval::<String, _>("__unlisted")
                        // A property name comes from the script, so it cannot make an error large.
                        && name.len() <= 128
                        && let Some(hint) = if line.ends_with("not a function") {
                            Some(unlisted_tool(&name, tools))
                        } else {
                            nested_tool(&name, line, tools)
                        }
                    {
                        message.push('\n');
                        message.push_str(&hint);
                    }
                    Err(RunFailure { message, output })
                }
            }
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn script<F>(
        code: &str,
        tools: &[&str],
        schemas: Vec<ToolSchema>,
        invoke: impl Fn(String, String) -> F + 'static,
    ) -> Result<String, String>
    where
        F: Future<Output = Result<String, String>> + 'static,
    {
        let tools: Vec<_> = tools.iter().map(|&tool| tool.to_owned()).collect();
        run(
            code,
            &tools,
            schemas,
            (
                CancellationToken::new(),
                Rc::new(Cell::new(Instant::now() + TOOL_RESULT_LIMIT)),
            ),
            invoke,
            |_| {},
        )
        .await
        .map_err(|failure| failure.message)
    }

    async fn refuse(_: String, _: String) -> Result<String, String> {
        Err("no call may start".into())
    }

    #[tokio::test]
    async fn code_mode_runs_real_promises_and_looks_up_tools() {
        let tool = tool_schema(
            "project.list_seats",
            serde_json::json!({
                "type": "object",
                "description": "List seats. More detail.",
                "properties": {"when": {"type": "string", "format": "date-time"}, "all": {"type": "boolean"}},
                "required": ["when"]
            }),
        );
        let output = script(
            "await new Promise(done => setTimeout(done, 5)); const [a, b] = await Promise.all([1, 2].map(n => tools['project.list_seats']({n}))); return [a.json.n, b.text, api('team'), api('nope'), toolSchema('project.list_seats').properties.when.format, toolSchema('other') === undefined];",
            &["project.list_seats"],
            vec![tool],
            |_, arguments| async move {
                Ok(serde_json::json!({"status":"success","detail":{"content":[{"type":"text","value":{"text":arguments}}]}}).to_string())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            serde_json::json!([
                1,
                ["{\"n\":2}"],
                "project.list_seats(when: string, all?: boolean): List seats",
                "Groups: team",
                "date-time",
                true
            ])
        );
        let stuck = script("await new Promise(() => {})", &[], Vec::new(), refuse).await;
        assert!(stuck.is_err_and(|message| message.contains("never settles")));
    }

    #[tokio::test]
    async fn code_mode_explains_a_failed_call_to_an_unlisted_name() {
        let fail = async |code: &str| {
            script(code, &["project.read_file"], Vec::new(), refuse)
                .await
                .unwrap_or_else(|message| message)
        };
        for (code, advice) in [
            (
                "await tools.project__read_file({path: 'a'})",
                "The listed name is tools[\"project.read_file\"].",
            ),
            ("await tools.send_message({})", "Call send_message directly"),
            ("await tools.fetch({})", "Object.keys(tools)"),
        ] {
            let message = fail(code).await;
            assert!(
                message.contains(advice) && message.contains("not a function"),
                "{message}"
            );
        }
        let nested = fail("await tools.project.read_file({path: 'a'})").await;
        assert!(
            nested.contains("no \"project\" namespace")
                && nested.contains("tools[\"project.read_file\"]"),
            "{nested}"
        );
        assert_eq!(
            fail("return [tools.nope === undefined, 'nope' in tools]").await,
            "[true,false]"
        );
        for code in [
            "const value = 1; value()",
            "if (tools.nope) {} null.field",
            "if (tools.nope) {} ({}).missing.field",
            "const probe = tools.nope; const read = tools['project.read_file']; [].trim()",
        ] {
            let message = fail(code).await;
            assert!(!message.contains("is not a tool"), "{message}");
        }
        let long_name = "a".repeat(129);
        assert!(
            !fail(&format!("await tools.{long_name}({{}})"))
                .await
                .contains("is not a tool")
        );
    }

    #[test]
    fn code_mode_describes_one_line_for_each_group() {
        let tool = |name: &str| {
            tool_schema(
                name,
                serde_json::json!({"type": "object", "description": "secret detail"}),
            )
        };
        let tools = [
            tool("mcp__slack__post"),
            tool("mcp__slack__read"),
            tool("project.create_seat"),
            tool("web_fetch"),
        ];
        let schema = schema(&tools);
        let description = schema.schema["description"].as_str().unwrap_or_default();
        assert!(
            description.ends_with(
                "Groups:\n- mcp__slack: MCP server\n- team: seats, pods and missions; rename the project\n- web: read a web page"
            ),
            "{description}"
        );
    }

    #[tokio::test]
    async fn json_the_script_has_no_memory_for_is_an_error_not_undefined() {
        let parse = async |text: String| {
            script(
                "return (await tools.big()).json?.length ?? 'no json';",
                &["big"],
                Vec::new(),
                move |_, _| {
                    let text = text.clone();
                    async move {
                        serde_json::to_string(&tool_success(text))
                            .map_err(|error| error.to_string())
                    }
                },
            )
            .await
        };
        assert_eq!(parse("plain".into()).await.as_deref(), Ok("no json"));
        let objects = format!("[{}{{}}]", "{\"a\":1},".repeat(400_000));
        let result = parse(objects).await;
        assert!(
            result
                .as_ref()
                .is_err_and(|error| error.contains("out of memory")),
            "{result:?}"
        );
    }

    #[test]
    fn a_result_too_large_for_the_script_is_saved_whole() {
        let text = "x".repeat(MAX_NESTED_BYTES);
        let outcome = tool_success(text.clone());
        let output = serde_json::to_string(&outcome).unwrap();
        let result: Value =
            serde_json::from_str(&bounded_result(output, &outcome, "success")).unwrap();
        let preview = result["detail"]["content"][0]["value"]["text"]
            .as_str()
            .unwrap();
        assert_eq!(preview.len(), PREVIEW_BYTES);
        let note = result["note"].as_str().unwrap();
        let path = note
            .split("is in ")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        assert!(std::fs::read_to_string(path).unwrap() == text);
        std::fs::remove_file(path).unwrap();
    }
}
