use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use hull_core::{ContentBlock, ProviderCallId, ToolCall, ToolCallId, ToolOutcome, ToolSchema};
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

/// Tools the model must call directly, never from code.
const DIRECT_ONLY: [&str; 5] = [
    "code_mode",
    "project.ask_user",
    "project.complete_work",
    "answer_decision",
    "send_message",
];

const DESCRIPTION: &str = "Run JavaScript (an async function body; await and return work) to call tools as tools[\"tool.name\"](arguments). Chain calls and filter results in code, then return or text(value) only what you need: intermediate results never enter the conversation. A call never throws when the tool fails; it returns {status, detail}: status \"success\" (detail.content has the result), \"error\" (detail.code, detail.message), \"denied\" or \"cancelled\". Check it, for example `const r = await tools[\"x\"](a); if (r.status !== \"success\") return r.detail; return r.detail.content.filter(b => b.type === \"text\").map(b => b.value.text);`. Images arrive separately. Only text blocks have value.text. Parse only a complete JSON text block, never a substring of a stringified response. A script may start at most 32 tool calls. Further calls return tool_limit and are listed as not started. For computer use, refresh window state after each change and use only tokens from the latest read of that window. tools[name] is undefined for a name not listed here. Calls use the same authorization and hooks as direct calls. Ask, complete, answer decisions and send messages must be called directly. A call that runs out of time ends the script with its outcome unknown. Browser timers such as setTimeout are unavailable.";

/// The `code_mode` schema. Tools in `code_only` are not offered directly, so each gets a
/// one-line signature here. Types repeated across tools are named once and a field nearly
/// every tool takes is listed once, because this text starts every request.
pub(crate) fn schema(
    code_only: &[ToolSchema],
    instructions: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
) -> ToolSchema {
    let mut description = DESCRIPTION.to_owned();
    if !code_only.is_empty() {
        description.push_str("\nMCP tools, callable only from here:");
        let mut counts = std::collections::BTreeMap::new();
        for field in code_only
            .iter()
            .filter_map(|tool| tool.schema["properties"].as_object())
            .flat_map(|fields| fields.values())
        {
            count_types(field, &mut counts);
        }
        counts.retain(|key, (_, count)| {
            let length = key.len();
            *count > 1 && (*count - 1) * length > *count * 3 + length + 6
        });
        let mut aliases = Aliases::new();
        for (index, key) in counts.keys().enumerate() {
            aliases.insert(key.clone(), format!("T{}", index + 1));
        }
        for (key, (schema, _)) in &counts {
            let mut others = aliases.clone();
            let name = others.remove(key).unwrap_or_default();
            description.push_str(&format!("\n{name} = {}", type_of(schema, &others)));
        }
        // A field most tools take, once, instead of on every signature.
        let mut fields = std::collections::BTreeMap::<(String, String), usize>::new();
        let tool_fields = code_only
            .iter()
            .map(|tool| optional_fields(&tool.schema, &aliases))
            .collect::<Vec<_>>();
        for field in tool_fields.iter().flatten() {
            *fields.entry(field.clone()).or_default() += 1;
        }
        let common = fields
            .into_iter()
            .filter(|(_, count)| code_only.len() >= 4 && count * 4 >= code_only.len() * 3)
            .map(|(field, _)| field)
            .collect::<Vec<_>>();
        for (name, kind) in &common {
            let without = code_only
                .iter()
                .zip(&tool_fields)
                .filter(|(tool, _)| {
                    tool.schema["properties"].get(name).is_none() || is_required(&tool.schema, name)
                })
                .map(|(tool, _)| tool.name.as_str())
                .collect::<Vec<_>>();
            let except = if without.is_empty() {
                String::new()
            } else {
                format!(" except {}", without.join(", "))
            };
            description.push_str(&format!(
                "\nEvery tool{except} also takes {name}?: {kind} unless its signature gives it."
            ));
        }
        for tool in code_only {
            let summary = tool.schema["description"].as_str().unwrap_or_default();
            // Server-supplied text: one line, so it cannot forge further signature lines.
            let summary = summary.lines().next().unwrap_or_default();
            let summary = summary.split(". ").next().unwrap_or_default();
            let summary: String = summary.chars().take(160).collect();
            description.push_str(&format!(
                "\n- tools[\"{}\"]({}) {summary}",
                tool.name,
                signature(&tool.schema, &aliases, &common)
            ));
        }
    }
    // Each server's own usage guidance, such as which arguments every call needs.
    for (text, servers) in instructions {
        let text: String = text.chars().take(4096).collect();
        let servers = servers
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        description.push_str(&format!("\n\nFrom MCP {servers}:\n{text}"));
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

type Aliases = std::collections::BTreeMap<String, String>;

/// Counts each enum or object type by how it renders, keeping one schema per rendering.
fn count_types(schema: &Value, counts: &mut std::collections::BTreeMap<String, (Value, usize)>) {
    let rendered = type_of(schema, &Aliases::new());
    if rendered.len() >= 18 && (schema["enum"].is_array() || schema["properties"].is_object()) {
        counts
            .entry(rendered)
            .or_insert_with(|| (schema.clone(), 0))
            .1 += 1;
    }
    for field in schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.values())
    {
        count_types(field, counts);
    }
    let options = ["anyOf", "oneOf"]
        .into_iter()
        .filter_map(|key| schema[key].as_array())
        .flatten();
    for child in schema.get("items").into_iter().chain(options) {
        count_types(child, counts);
    }
}

fn is_required(schema: &Value, name: &str) -> bool {
    schema["required"]
        .as_array()
        .is_some_and(|required| required.iter().any(|item| item == name))
}

/// The optional fields of a tool's arguments as (name, type).
fn optional_fields(schema: &Value, aliases: &Aliases) -> Vec<(String, String)> {
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !is_required(schema, name))
        .map(|(name, field)| (name.clone(), type_of(field, aliases)))
        .collect()
}

/// A tool's arguments as one object type, without the fields listed once for every tool.
fn signature(schema: &Value, aliases: &Aliases, common: &[(String, String)]) -> String {
    let Some(properties) = schema["properties"].as_object() else {
        return type_of(schema, aliases);
    };
    let fields = properties
        .iter()
        .filter(|(name, field)| {
            is_required(schema, name)
                || !common.contains(&((*name).clone(), type_of(field, aliases)))
        })
        .map(|(name, field)| {
            let optional = if is_required(schema, name) { "" } else { "?" };
            format!("{name}{optional}: {}", type_of(field, aliases))
        })
        .collect::<Vec<_>>();
    format!("{{{}}}", fields.join(", "))
}

/// A compact TypeScript-like type for a JSON Schema, enough to call the tool correctly. A type
/// named in `aliases` is written as its name.
fn type_of(schema: &Value, aliases: &Aliases) -> String {
    if !aliases.is_empty()
        && let Some(name) = aliases.get(&type_of(schema, &Aliases::new()))
    {
        return name.clone();
    }
    if let Some(values) = schema["enum"].as_array() {
        return values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("|");
    }
    let union = |options: &Vec<Value>| {
        options
            .iter()
            .map(|option| type_of(option, aliases))
            .collect::<Vec<_>>()
            .join("|")
    };
    if let Some(options) = schema["anyOf"].as_array().or(schema["oneOf"].as_array()) {
        return union(options);
    }
    if let Some(names) = schema["type"].as_array() {
        let options = names
            .iter()
            .map(|name| {
                let mut option = schema.clone();
                option["type"] = name.clone();
                option
            })
            .collect();
        return union(&options);
    }
    match schema["type"].as_str() {
        Some("array") => format!("{}[]", type_of(&schema["items"], aliases)),
        Some("integer") => "number".into(),
        Some(name @ ("string" | "number" | "boolean" | "null")) => name.into(),
        _ if schema["properties"].is_object() => signature(schema, aliases, &[]),
        _ if schema["type"] == "object" => "object".into(),
        _ => "any".into(),
    }
}

pub(crate) struct CodeModeContext {
    pub(crate) available_tools: Vec<String>,
    pub(crate) feedback:
        tokio::sync::mpsc::UnboundedSender<Result<Vec<hull_core::Message>, crate::RuntimeError>>,
}

pub(super) async fn execute(
    context: ToolExecutionContext,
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
    let names = state.available_tools.clone();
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
                (code, names),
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
        Ok((Ok(output), image)) if !stopped.is_cancelled() => {
            if let Some(outcome) = refused_call_outcome(&calls, &output) {
                return outcome;
            }
            let mut outcome = tool_success(format!("{output}{}", call_summary(&calls)));
            if let (ToolOutcome::Success { content }, Some(image)) = (&mut outcome, image) {
                content.push(image);
            }
            outcome
        }
        Ok((Err(error), _)) if !stopped.is_cancelled() => {
            let detail: String = error.message.chars().take(512).collect();
            let output = if error.output.is_empty() {
                String::new()
            } else {
                format!("\nOutput before failure:\n{}", error.output)
            };
            tool_error(
                "code_mode_failed",
                format!(
                    "Code execution failed: {detail}.{output}\nCheck tool effects before retrying.{}",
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
    (refused > 0).then(|| {
        tool_error(
            "tool_limit",
            format!(
                "Code mode started {MAX_CALLS} tool calls and refused {refused} more. The script did not complete successfully.{}{}",
                if output.is_empty() { String::new() } else { format!("\nScript output before the refusal:\n{output}") },
                call_summary(calls),
            ),
        )
    })
}

fn run_worker(
    context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, Vec<String>),
    (cancellation, calls): (CancellationToken, Arc<Mutex<CallLog>>),
    native_search: Option<NativeSearchContext>,
) -> (Result<String, RunFailure>, Option<ContentBlock>) {
    let (code, mut names) = input;
    names.retain(|name| !DIRECT_ONLY.contains(&name.as_str()));
    let available = names.clone();
    let handle = tokio::runtime::Handle::current();
    let count = AtomicUsize::new(0);
    let deadline = Rc::new(Cell::new(Instant::now() + TOOL_RESULT_LIMIT));
    let script_deadline = deadline.clone();
    // ponytail: only the latest nested image reaches the model; keep all if scripts need several.
    let image = Rc::new(RefCell::new(None));
    let latest_image = image.clone();
    let result = run(
        &code,
        &names,
        (cancellation.clone(), deadline),
        move |name, arguments| {
            // A script that catches a stopped call's error must not start another.
            if cancellation.is_cancelled() {
                return Err("the script was stopped".into());
            }
            if count.fetch_add(1, Ordering::Relaxed) >= MAX_CALLS {
                record_refused_call(&calls);
                return serde_json::to_string(&tool_error(
                    "tool_limit",
                    "Code mode permits at most 32 tool calls.",
                ))
                .map_err(|error| error.to_string());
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
                if nested.is_some() {
                    *latest_image.borrow_mut() = nested;
                }
                output
            })
        },
    );
    let image = image.take();
    (result, image)
}

fn record_refused_call(calls: &Mutex<CallLog>) {
    calls.lock().unwrap_or_else(PoisonError::into_inner).refused += 1;
}

async fn invoke(
    mut context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, String),
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(String, &'static str, Option<ContentBlock>), String> {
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
    let image = match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .rfind(|block| matches!(block, ContentBlock::Image { .. }))
            .cloned(),
        _ => None,
    };
    serde_json::to_string(outcome)
        .map(|output| (output, status, image))
        .map_err(|error| error.to_string())
}

/// Calls have already run by now, so oversized output is cut, never rejected.
fn truncate_output(mut output: String) -> String {
    if output.len() > MAX_OUTPUT_BYTES {
        let total = output.len();
        let mut end = MAX_OUTPUT_BYTES;
        while !output.is_char_boundary(end) {
            end -= 1;
        }
        output.truncate(end);
        output.push_str(&format!(
            "\n[Output truncated to the first {MAX_OUTPUT_BYTES} of {total} bytes. The tool calls below already ran; do not rerun them. Return less, or only the part you need, from a new script that does not repeat them.]"
        ));
    }
    output
}

struct RunFailure {
    message: String,
    output: String,
}

fn run(
    code: &str,
    tools: &[String],
    (cancellation, deadline): (CancellationToken, Rc<Cell<Instant>>),
    invoke: impl Fn(String, String) -> Result<String, String> + 'static,
) -> Result<String, RunFailure> {
    if code.len() > MAX_SCRIPT_BYTES {
        return Err(RunFailure {
            message: "Code is too long.".into(),
            output: String::new(),
        });
    }
    let runtime = JsRuntime::new().map_err(run_failure)?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(1024 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        cancellation.is_cancelled() || Instant::now() >= deadline.get()
    })));
    let context = Context::full(&runtime).map_err(run_failure)?;
    context.with(|ctx| {
        let result = (|| {
            let bridge = Function::new(ctx.clone(), move |name: String, args: String| {
            invoke(name, args).map_err(|_| rquickjs::Error::Unknown)
        })
            .map_err(|error| error.to_string())?;
            ctx.globals()
                .set("__tool", bridge)
                .map_err(|error| error.to_string())?;
            let names = serde_json::to_string(tools).map_err(|error| error.to_string())?;
            let prelude = format!(
            r#"globalThis.ALL_TOOLS = {names};
const output = [];
globalThis.text = value => output.push(typeof value === 'string' ? value : JSON.stringify(value));
const known = new Set(ALL_TOOLS);
globalThis.tools = new Proxy(Object.create(null), {{
  get: (_, name) => known.has(name) ? args => JSON.parse(__tool(name, JSON.stringify(args ?? {{}}))) : undefined,
  has: (_, name) => known.has(name),
  ownKeys: () => ALL_TOOLS,
  getOwnPropertyDescriptor: (_, name) => known.has(name) ? {{ configurable: true, enumerable: true, value: undefined }} : undefined
}});"#
            );
            ctx.eval::<(), _>(prelude)
                .map_err(|error| error.to_string())?;
            let script = format!("(async () => {{ {code}\n }})()");
            let promise = ctx
                .eval::<Promise<'_>, _>(script)
                .catch(&ctx)
                .map_err(|error| error.to_string())?;
            let value = promise
                .finish::<rquickjs::Value<'_>>()
                .catch(&ctx)
                .map_err(|error| error.to_string())?;
            ctx.globals()
                .set("__result", value)
                .map_err(|error| error.to_string())?;
            ctx.eval::<(), _>("if (__result !== undefined) text(__result)")
                .catch(&ctx)
                .map_err(|error| error.to_string())
        })();
        let output = ctx
            .eval::<String, _>("typeof output === 'undefined' ? '' : output.join('\\n')")
            .unwrap_or_default();
        match result {
            Ok(()) => Ok(truncate_output(output)),
            Err(message) => Err(RunFailure {
                message,
                output: truncate_output(output),
            }),
        }
    })
}

fn run_failure(error: rquickjs::Error) -> RunFailure {
    RunFailure {
        message: error.to_string(),
        output: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, sync::Mutex, time::Instant};

    use tokio_util::sync::CancellationToken;

    use super::{CallLog, MAX_CALLS, call_summary, record_refused_call, run};

    #[test]
    fn reports_calls_refused_after_the_limit() {
        let calls = Mutex::new(CallLog {
            started: (0..MAX_CALLS)
                .map(|index| format!("call-{index}: success"))
                .collect(),
            refused: 0,
        });
        for _ in 0..3 {
            record_refused_call(&calls);
        }

        let summary = call_summary(&calls);
        assert!(summary.contains("3 of 35 did not succeed"));
        assert!(summary.contains("3 calls were not started (call limit)"));
    }

    #[test]
    fn retains_emitted_text_when_the_script_throws() {
        let failure = run(
            "text('kept'); throw new Error('failed');",
            &[],
            (
                CancellationToken::new(),
                Rc::new(Cell::new(
                    Instant::now() + std::time::Duration::from_secs(1),
                )),
            ),
            |_, _| unreachable!(),
        )
        .unwrap_err();

        assert_eq!(failure.output, "kept");
        assert!(failure.message.contains("failed"));
    }
}
