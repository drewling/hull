use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hull_core::{
    ContentBlock, ProviderCallId, RunId, ToolCall, ToolCallId, ToolOutcome, ToolSchema,
};
use rquickjs::{CatchResultExt, Context, Function, Promise, Runtime as JsRuntime};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::tool_dispatch::{TOOL_RESULT_LIMIT, TOOL_TIMED_OUT};

use super::{
    NativeSearchContext, ToolExecutionContext, schema as tool_schema, tool_error, tool_success,
};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_SCRIPT_BYTES: usize = 64 * 1024;
const MAX_CALLS: usize = 32;
const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const OUTPUT_CACHE_BYTES: usize = 32 * 1024 * 1024;
const OUTPUT_PAGE_BYTES: usize = 32 * 1024;
const OUTPUT_EXPIRY: Duration = Duration::from_secs(10 * 60);
const MAX_NESTED_IMAGES: usize = 4;
/// The bridge name behind `image(result)`, which no tool can have.
const SHOW_IMAGE: &str = "image()";

/// Tools the model must call directly, never from code.
const DIRECT_ONLY: [&str; 4] = [
    "code_mode",
    "project.ask_user",
    "answer_decision",
    "send_message",
];

pub(crate) const DESCRIPTION: &str = "Run async JavaScript. Use `return (await tools[\"tool.name\"](args)).text` or text(value). No console. toolSchema(name) returns a listed tool's schema, with .properties for arguments and .description for guidance. Calls return {status, detail}; inspect a non-success result. Large results include a text preview and output_id. Read the full serialized result with codeOutput(output_id, 0), then follow next_offset until null. A script may start at most 32 tool calls. Images a call returns are not sent to you unless you pass its result to image(result). tools[name] is undefined for a name not listed here; a missing MCP tool may belong to a server still connecting or failed, which mcp_servers list shows. Ask, complete, answer decisions and send messages must be called directly.";

#[derive(Default)]
pub(crate) struct OutputCache {
    entries: VecDeque<StoredOutput>,
}

struct StoredOutput {
    id: String,
    run: RunId,
    expires: Instant,
    read_to_end: bool,
    text: String,
}

/// The `code_mode` schema. MCP tools are discovered here; their full contract is loaded only
/// when the model asks for one by name.
pub(crate) fn schema(code_only: &[ToolSchema]) -> ToolSchema {
    let mut description = DESCRIPTION.to_owned();
    if !code_only.is_empty() {
        description.push_str("\nMCP tools, callable only from here:");
        for tool in code_only {
            let summary = tool.schema["description"].as_str().unwrap_or_default();
            // Server-supplied text: one line, so it cannot forge further signature lines.
            let summary = summary.lines().next().unwrap_or_default();
            let summary = summary.split(". ").next().unwrap_or_default();
            let summary: String = summary.chars().take(160).collect();
            description.push_str(&format!("\n- {}: {summary}", tool.name));
        }
        if code_only
            .iter()
            .any(|tool| tool.name.starts_with("mcp__computer-use__"))
        {
            description.push_str("\nUse computer tools for UI only. Prefer direct APIs or files for data. Group known actions in run_steps with observe:{} for fresh state. For demos pace clicks in one named session, check effects and cursor visibility, then end_session.");
        }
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

pub(crate) fn schema_for_lookup(tool: &crate::ToolRegistration) -> ToolSchema {
    let mut schema = tool.schema().clone();
    if let crate::ToolBackend::Mcp { session, .. } = &tool.backend
        && let Some(instructions) = session.instructions()
    {
        schema.schema["x-hull-server-instructions"] = instructions.into();
    }
    schema
}

pub(crate) struct CodeModeContext {
    pub(crate) available_tools: Vec<String>,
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
    let names = state.available_tools.clone();
    let schemas = match context.runtime.scope_tools(context.run.project()) {
        Ok(tools) => tools
            .into_values()
            .map(|tool| schema_for_lookup(&tool))
            .filter(|schema| names.contains(&schema.name))
            .collect(),
        Err(error) => {
            return tool_error(
                "code_mode_unavailable",
                format!("Code mode could not load this turn's tool guidance: {error}"),
            );
        }
    };
    let child = cancellation.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let stopped = child.clone();
    let workers = context.runtime.inner.store_workers.clone();
    // Shared so a lost worker still reports the calls it made.
    let calls = Arc::new(Mutex::new(CallLog::default()));
    let worker = workers.spawn_blocking({
        let calls = calls.clone();
        move || {
            run_worker(
                context,
                provider_id,
                (code, names, schemas),
                (child, calls),
                native_search,
            )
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
    if total == 0 {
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
    }
}

fn refused_call_outcome(calls: &Mutex<CallLog>, output: &str) -> Option<ToolOutcome> {
    let refused = calls.lock().unwrap_or_else(PoisonError::into_inner).refused;
    (refused > 0).then(|| tool_error("tool_limit", format!("{output}{}", call_summary(calls))))
}

fn run_worker(
    context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, Vec<String>, Vec<ToolSchema>),
    (cancellation, calls): (CancellationToken, Arc<Mutex<CallLog>>),
    native_search: Option<NativeSearchContext>,
) -> (Result<String, RunFailure>, Vec<ContentBlock>) {
    let (code, mut names, schemas) = input;
    names.retain(|name| !DIRECT_ONLY.contains(&name.as_str()));
    let available = names.clone();
    let handle = tokio::runtime::Handle::current();
    let output_runtime = context.runtime.clone();
    let output_run = context.run.run;
    let output_reader = output_runtime.clone();
    let summary_calls = calls.clone();
    let deadline = Rc::new(Cell::new(Instant::now() + TOOL_RESULT_LIMIT));
    let script_deadline = deadline.clone();
    let images = Rc::new(RefCell::new(Vec::new()));
    let shown_images = images.clone();
    let nested_images = RefCell::new(Vec::new());
    let unsent = Rc::new(Cell::new(0));
    let unsent_images = unsent.clone();
    let result = run(
        &code,
        &names,
        schemas,
        (cancellation.clone(), deadline),
        move |id, offset, max_bytes| {
            read_cached_output(&output_reader, output_run, id, offset, max_bytes)
        },
        move |name, arguments| {
            // A script that catches a stopped call's error must not start another.
            if cancellation.is_cancelled() {
                return Err("the script was stopped".into());
            }
            if name == SHOW_IMAGE {
                let asked: Vec<ContentBlock> =
                    serde_json::from_str(&arguments).map_err(|error| error.to_string())?;
                let mut shown = shown_images.borrow_mut();
                let available = nested_images.borrow();
                for image in asked {
                    // Only what a call in this script returned, once.
                    if available.contains(&image) && !shown.contains(&image) {
                        shown.push(image);
                        unsent_images.set(unsent_images.get() - 1);
                    }
                }
                return Ok(String::new());
            }
            if !available.contains(&name) {
                return serde_json::to_string(&if DIRECT_ONLY.contains(&name.as_str()) {
                    tool_error(
                        "tool_unavailable",
                        "This tool must be called directly, not from code mode.",
                    )
                } else {
                    tool_error(
                        "unknown_tool",
                        format!(
                            "No tool named {name}. Call one of the names code_mode lists, such as those in Object.keys(tools)."
                        ),
                    )
                })
                .map_err(|error| error.to_string());
            }
            // Listed as unknown until it returns, so a stall still shows the call was started.
            let index = {
                let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
                if calls.started.len() >= MAX_CALLS {
                    calls.refused += 1;
                    return serde_json::to_string(&tool_error(
                        "tool_limit",
                        format!("Code mode permits at most {MAX_CALLS} tool calls."),
                    ))
                    .map_err(|error| error.to_string());
                }
                calls.started.push(format!("{name}: unknown"));
                calls.started.len() - 1
            };
            let result = handle.block_on(invoke(
                context.clone(),
                provider_id.clone(),
                (name.clone(), arguments),
                cancellation.clone(),
                if name == "web_search" {
                    native_search.as_ref().and_then(|search| {
                        NativeSearchContext::new(search.provider.clone(), search.route.clone())
                    })
                } else {
                    None
                },
            ));
            // Only the script's own time counts; each call has its own limit.
            script_deadline.set(Instant::now() + TOOL_RESULT_LIMIT);
            let status = result.as_ref().map_or("unknown", |(_, status, _)| *status);
            if let Some(entry) = calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .started
                .get_mut(index)
            {
                *entry = format!("{name}: {status}");
            }
            result.map(|(output, _, nested)| {
                let mut nested_images = nested_images.borrow_mut();
                for image in nested {
                    if !nested_images.contains(&image) {
                        unsent_images.set(unsent_images.get() + 1);
                        nested_images.push(image);
                    }
                }
                output
            })
        },
    );
    let result = result.map(|mut output| {
        if unsent.get() > 0 {
            output.push_str(&format!(
                "\n{} returned image(s) not sent. Pass a call's result to image(result) to see it.",
                unsent.get()
            ));
        }
        output
    });
    let reserved_bytes = call_summary(&summary_calls).len();
    let result = match result {
        Ok(output) => Ok(retain_output(
            &output_runtime,
            output_run,
            output,
            reserved_bytes,
        )),
        Err(RunFailure { message, output }) => {
            let reserved_bytes = reserved_bytes + message.len();
            Err(RunFailure {
                output: retain_output(&output_runtime, output_run, output, reserved_bytes),
                message,
            })
        }
    };
    (result, images.take())
}

async fn invoke(
    mut context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, String),
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(String, &'static str, Vec<ContentBlock>), String> {
    let state = context.code_mode.take().ok_or("code mode unavailable")?;
    let arguments = serde_json::from_str(&input.1).map_err(|error| error.to_string())?;
    let call = ToolCall::new(ToolCallId::new(), input.0, arguments)
        .map_err(|error| error.to_string())?
        .with_provider_call_id(provider_id);
    let runtime = context.runtime.clone();
    let (call, result) = match runtime
        .dispatch_tool(context.clone(), call, cancellation.clone(), native_search)
        .await
    {
        Ok(result) => result,
        Err(error) => {
            let detail = error.to_string();
            cancellation.cancel();
            drop(state.feedback.send(Err(error)));
            return Err(detail);
        }
    };
    let outcome = result.outcome();
    if matches!(outcome, ToolOutcome::Cancelled) {
        // Stop the script only: a cancelled run already ends through the parent's token, and
        // a stopped script must reach the model as an error, not end the run.
        cancellation.cancel();
        return Err("tool was cancelled".into());
    }
    if !matches!(outcome, ToolOutcome::Error { code, .. } if code == "invalid_project_root") {
        let feedback = runtime
            .run_post_tool_use_hooks(
                &context.run,
                context.attempt,
                &call,
                outcome,
                cancellation.clone(),
            )
            .await;
        match feedback {
            Ok((messages, _)) => {
                // The parent may already have ended on cancellation.
                drop(state.feedback.send(Ok(messages)));
            }
            Err(error) => {
                let detail = error.to_string();
                cancellation.cancel();
                drop(state.feedback.send(Err(error)));
                return Err(detail);
            }
        }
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
    serde_json::to_string(outcome)
        .map(|output| {
            (
                retain_nested_output(&runtime, context.run.run, output, outcome, status),
                status,
                images,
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

impl OutputCache {
    pub(crate) fn finish_run(&mut self, run: RunId) {
        self.entries.retain(|entry| entry.run != run);
    }

    // Never evict an unread result after its tool has already run.
    fn make_room(&mut self, bytes: usize) -> bool {
        let mut total = self
            .entries
            .iter()
            .map(|entry| entry.text.len())
            .sum::<usize>()
            + bytes;
        self.entries.retain(|entry| {
            if total > OUTPUT_CACHE_BYTES && entry.read_to_end {
                total -= entry.text.len();
                return false;
            }
            true
        });
        total <= OUTPUT_CACHE_BYTES
    }
}

fn cache_output(runtime: &crate::Runtime, run: RunId, text: String) -> Option<String> {
    let id = uuid::Uuid::now_v7().to_string();
    let mut cache = runtime
        .inner
        .code_outputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    cache.entries.retain(|entry| entry.expires > now);
    if !cache.make_room(text.len()) {
        return None;
    }
    cache.entries.push_back(StoredOutput {
        id: id.clone(),
        run,
        expires: now + OUTPUT_EXPIRY,
        read_to_end: false,
        text,
    });
    Some(id)
}

// Keep the complete envelope outside QuickJS. Only a bounded text preview crosses the heap boundary.
fn retain_nested_output(
    runtime: &crate::Runtime,
    run: RunId,
    output: String,
    outcome: &ToolOutcome,
    status: &str,
) -> String {
    let total = output.len();
    if total <= MAX_OUTPUT_BYTES {
        return output;
    }
    if total > OUTPUT_CACHE_BYTES {
        return serde_json::json!({"status":"error", "detail":{"code":"output_too_large", "message":format!("The tool returned {total} bytes, above the 32 MiB cache limit. Check its effects before retrying.")}}).to_string();
    }
    let preview = match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text { text } => {
                    Some(&text[..text.floor_char_boundary(OUTPUT_PAGE_BYTES)])
                }
                _ => None,
            })
            .unwrap_or_default(),
        _ => &output[..output.floor_char_boundary(OUTPUT_PAGE_BYTES)],
    };
    let mut shown = vec![serde_json::json!({"type":"text","value":{"text":preview}})];
    shown.extend(
        images_from(outcome)
            .iter()
            .filter_map(|image| serde_json::to_value(image).ok()),
    );
    let Some(id) = cache_output(runtime, run, output) else {
        return serde_json::json!({"status":"error","detail":{"code":"output_cache_full","message":"The tool ran but the 32 MiB output cache is full. Read earlier pages and check the tool’s effects before retrying."}}).to_string();
    };
    serde_json::json!({
        "status":status, "output_id":id, "output_bytes":total,
        "detail":{"content":shown}
    })
    .to_string()
}

fn retain_output(
    runtime: &crate::Runtime,
    run: RunId,
    output: String,
    reserved_bytes: usize,
) -> String {
    if output.len().saturating_add(reserved_bytes) <= MAX_OUTPUT_BYTES {
        return output;
    }
    let end = output.floor_char_boundary(OUTPUT_CACHE_BYTES);
    let Some(id) = cache_output(runtime, run, output[..end].to_owned()) else {
        let notice = "\n[Output truncated. The 32 MiB cache is full. Tool calls already ran. Read earlier pages before requesting more.]";
        let mut output = output;
        output.truncate(
            output.floor_char_boundary(
                MAX_OUTPUT_BYTES.saturating_sub(reserved_bytes + notice.len()),
            ),
        );
        output.push_str(notice);
        return output;
    };
    truncate_retained_output(output, &id, reserved_bytes, end)
}

fn truncate_retained_output(
    mut output: String,
    id: &str,
    reserved_bytes: usize,
    retained_limit: usize,
) -> String {
    let total = output.len();
    let visible_limit = MAX_OUTPUT_BYTES.saturating_sub(reserved_bytes);
    let marker = |end| {
        format!(
            "\n[Output truncated to the first {end} of {total} bytes. The tool calls below already ran; do not rerun them. Use codeOutput(\"{id}\", {end}, {OUTPUT_PAGE_BYTES}) before it expires to read up to the first {retained_limit} bytes.]"
        )
    };
    let mut end = visible_limit;
    loop {
        let mut next = visible_limit.saturating_sub(marker(end).len());
        while next > 0 && !output.is_char_boundary(next) {
            next -= 1;
        }
        if next == end {
            break;
        }
        end = next;
    }
    output.truncate(end);
    output.push_str(&marker(end));
    output
}

fn read_cached_output(
    runtime: &crate::Runtime,
    run: RunId,
    id: String,
    offset: usize,
    max_bytes: usize,
) -> String {
    let mut cache = runtime
        .inner
        .code_outputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    read_cached_output_from(&mut cache, run, id, offset, max_bytes, Instant::now()).to_string()
}

fn read_cached_output_from(
    cache: &mut OutputCache,
    run: RunId,
    id: String,
    offset: usize,
    max_bytes: usize,
    now: Instant,
) -> Value {
    cache.entries.retain(|entry| entry.expires > now);
    let Some(entry) = cache
        .entries
        .iter_mut()
        .find(|entry| entry.id == id && entry.run == run)
    else {
        return serde_json::json!({"status":"error", "detail":{"code":"output_expired", "message":"That Code Mode output expired or belongs to another run."}});
    };
    if offset == entry.text.len() {
        entry.read_to_end = true;
        return serde_json::json!({"status":"success", "detail":{"content":[]}, "next_offset": null});
    }
    let (start, end) = match output_page_bounds(&entry.text, offset, max_bytes) {
        Ok(bounds) => bounds,
        Err(message) => {
            return serde_json::json!({"status":"error", "detail":{"code":"invalid_output_page", "message":message}});
        }
    };
    entry.read_to_end |= end == entry.text.len();
    serde_json::json!({
        "status": "success",
        "detail": {"content": [{"type":"text", "value":{"text": &entry.text[start..end]}}]},
        "next_offset": (end < entry.text.len()).then_some(end)
    })
}

fn output_page_bounds(
    text: &str,
    offset: usize,
    max_bytes: usize,
) -> Result<(usize, usize), &'static str> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return Err("offset must point to a UTF-8 character boundary in this result.");
    }
    let max_bytes = max_bytes.clamp(1, OUTPUT_PAGE_BYTES);
    let mut end = (offset + max_bytes).min(text.len());
    while end > offset && !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == offset && offset < text.len() {
        return Err("maxBytes is too small for the next UTF-8 character.");
    }
    Ok((offset, end))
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

fn run(
    code: &str,
    tools: &[String],
    schemas: Vec<ToolSchema>,
    (cancellation, deadline): (CancellationToken, Rc<Cell<Instant>>),
    read_output: impl Fn(String, usize, usize) -> String + 'static,
    invoke: impl Fn(String, String) -> Result<String, String> + 'static,
) -> Result<String, RunFailure> {
    if code.len() > MAX_SCRIPT_BYTES {
        return Err("Code is too long.".to_owned().into());
    }
    let runtime = JsRuntime::new().map_err(|error| error.to_string())?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(1024 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        cancellation.is_cancelled() || Instant::now() >= deadline.get()
    })));
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    context.with(|ctx| {
        let bridge = Function::new(ctx.clone(), move |name: String, args: String| {
            invoke(name, args).map_err(|_| rquickjs::Error::Unknown)
        })
        .map_err(|error| error.to_string())?;
        ctx.globals()
            .set("__tool", bridge)
            .map_err(|error| error.to_string())?;
        let output_reader = Function::new(ctx.clone(), read_output).map_err(|error| error.to_string())?;
        ctx.globals().set("__code_output", output_reader).map_err(|error| error.to_string())?;
        let schema_reader = Function::new(ctx.clone(), move |name: String| {
            schemas.iter().find(|schema| schema.name == name).map(|schema| schema.schema.to_string())
        })
        .map_err(|error| error.to_string())?;
        ctx.globals().set("__tool_schema", schema_reader).map_err(|error| error.to_string())?;
        let names = serde_json::to_string(tools).map_err(|error| error.to_string())?;
        let prelude = format!(
            r#"globalThis.ALL_TOOLS = {names};
const output = [];
globalThis.text = value => output.push(typeof value === 'string' ? value : JSON.stringify(value));
globalThis.toolSchema = name => {{ const schema = __tool_schema(String(name)); return schema === undefined ? undefined : JSON.parse(schema); }};
globalThis.image = result => {{
  const images = result?.detail?.content?.filter(block => block.type === 'image') ?? [];
  if (images.length) __tool('{SHOW_IMAGE}', JSON.stringify(images));
  else output.push('image(result): that result has no image.');
}};
globalThis.codeOutput = (id, offset = 0, maxBytes = {OUTPUT_PAGE_BYTES}) => toolResult(__code_output(id, offset, maxBytes));
const known = new Set(ALL_TOOLS);
const toolResult = value => {{
  const result = JSON.parse(value);
  if (result.status === 'success') result.text = result.detail.content
    .filter(block => block.type === 'text')
    .map(block => block.value.text);
  if (result.output_id) return {{output_id:result.output_id, output_bytes:result.output_bytes, ...result}};
  if (result.text?.length === 1) {{ try {{ result.json = JSON.parse(result.text[0]); }} catch {{}} }}
  return result;
}};
globalThis.tools = new Proxy(Object.create(null), {{
  get: (_, name) => known.has(name) ? args => toolResult(__tool(name, JSON.stringify(args ?? {{}}))) : undefined,
  has: (_, name) => known.has(name),
  ownKeys: () => ALL_TOOLS,
  getOwnPropertyDescriptor: (_, name) => known.has(name) ? {{ configurable: true, enumerable: true, value: undefined }} : undefined
}});"#
        );
        ctx.eval::<(), _>(prelude)
            .map_err(|error| error.to_string())?;
        let script = format!("(async () => {{ {code}\n }})()");
        let result = ctx
            .eval::<Promise<'_>, _>(script)
            .and_then(|promise| promise.finish::<rquickjs::Value<'_>>())
            .and_then(|value| ctx.globals().set("__result", value))
            .and_then(|()| ctx.eval::<(), _>("if (__result !== undefined) text(__result)"))
            .catch(&ctx)
            .map_err(|error| error.to_string());
        let output = ctx
            .eval::<String, _>("output.join('\\n')")
            .map_err(|error| error.to_string())?;
        match result {
            Ok(()) => Ok(output),
            Err(message) => Err(RunFailure { message, output }),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ArtifactRef, ContentHash, ProjectRelativePath};

    #[test]
    fn code_mode_exposes_text_and_one_tool_schema() {
        let tool = tool_schema(
            "example",
            serde_json::json!({
                "type": "object",
                "properties": {"when": {"type": "string", "format": "date-time"}},
                "required": ["when"]
            }),
        );
        let output = run(
            "const result = await tools.example({when: 'soon'}); const page = codeOutput('retained', 3, 4); return {text: result.text, parsed: result.json.label, page: page.text, format: toolSchema('example').properties.when.format, outside: toolSchema('other') === undefined};",
            &["example".into()],
            vec![tool],
            (CancellationToken::new(), Rc::new(Cell::new(Instant::now() + TOOL_RESULT_LIMIT))),
            |id, offset, max| {
                assert_eq!((id.as_str(), offset, max), ("retained", 3, 4));
                r#"{"status":"success","detail":{"content":[{"type":"text","value":{"text":"tail"}}]}}"#.into()
            },
            |_, _| Ok(r#"{"status":"success","detail":{"content":[{"type":"text","value":{"text":"{\"label\":\"readable\"}"}},{"type":"file","value":{"artifact":{"path":"x","content_hash":"x"},"name":"raw"}}]}}"#.into()),
        )
        .unwrap_or_else(|failure| panic!("{}", failure.message));
        assert!(
            output.contains("readable") && output.contains("tail") && output.contains("date-time")
        );
        assert!(output.contains("\"outside\":true"));
    }

    #[test]
    fn code_mode_discovers_tools_without_repeating_their_arguments() {
        let tool = tool_schema(
            "mcp__fixture__nested",
            serde_json::json!({
                "type": "object",
                "description": "Creates a nested fixture.",
                "properties": {"required": {"type": "object", "properties": {"name": {"type": "string"}}}},
                "required": ["required"]
            }),
        );
        let schema = schema(&[tool]);
        let description = schema.schema["description"].as_str().unwrap_or_default();
        assert!(description.contains("mcp__fixture__nested: Creates a nested fixture"));
        assert!(!description.contains("required:"));
        assert!(!description.contains("run_steps"));
    }

    #[test]
    fn code_mode_shows_computer_guidance_only_when_its_tools_exist() {
        let tool = tool_schema(
            "mcp__computer-use__read_window",
            serde_json::json!({"type": "object", "description": "Reads a window."}),
        );
        let schema = schema(&[tool]);
        let description = schema.schema["description"].as_str().unwrap_or_default();
        assert!(description.contains("run_steps"));
    }

    #[test]
    fn nested_images_keep_call_order() {
        let image = |name: &str| ContentBlock::Image {
            artifact: ArtifactRef {
                path: ProjectRelativePath::new(format!("images/{name}")).unwrap(),
                content_hash: ContentHash::sha256(name.as_bytes()),
                media_type: Some("image/png".into()),
            },
        };
        let images = images_from(&ToolOutcome::Success {
            content: vec![
                image("first"),
                ContentBlock::Text {
                    text: "note".into(),
                },
                image("second"),
            ],
        });
        assert_eq!(images, vec![image("first"), image("second")]);
    }

    #[test]
    fn retained_output_pages_are_scoped_and_expire() {
        let run = RunId::new();
        let now = Instant::now();
        let mut cache = OutputCache {
            entries: [StoredOutput {
                id: "retained".into(),
                run,
                expires: now + OUTPUT_EXPIRY,
                read_to_end: false,
                text: "before😀after".into(),
            }]
            .into(),
        };
        assert!(!cache.make_room(OUTPUT_CACHE_BYTES));
        let page = read_cached_output_from(&mut cache, run, "retained".into(), 6, 32, now);
        assert!(cache.entries[0].read_to_end);
        assert_eq!(page["detail"]["content"][0]["value"]["text"], "😀after");
        assert_eq!(page["next_offset"], serde_json::Value::Null);
        let invalid = read_cached_output_from(&mut cache, run, "retained".into(), 7, 1, now);
        assert_eq!(invalid["detail"]["code"], "invalid_output_page");
        let wrong_run =
            read_cached_output_from(&mut cache, RunId::new(), "retained".into(), 0, 8, now);
        assert_eq!(wrong_run["detail"]["code"], "output_expired");
        let expired = read_cached_output_from(
            &mut cache,
            run,
            "retained".into(),
            0,
            8,
            now + OUTPUT_EXPIRY,
        );
        assert_eq!(expired["detail"]["code"], "output_expired");
    }

    #[test]
    fn retained_marker_resumes_from_the_actual_utf8_boundary() {
        let output = format!("{}😀{}", "x".repeat(MAX_OUTPUT_BYTES), "tail");
        let visible = truncate_retained_output(output, "retained", 32, OUTPUT_CACHE_BYTES);
        let marker = visible.rsplit_once("codeOutput(\"retained\", ").unwrap().1;
        let offset = marker.split(',').next().unwrap().parse::<usize>().unwrap();
        assert!(visible.is_char_boundary(offset));
        assert!(visible.len() <= MAX_OUTPUT_BYTES - 32);
    }
}
