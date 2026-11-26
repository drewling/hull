use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use hull_core::{ProviderCallId, ToolCall, ToolCallId, ToolOutcome};
use rquickjs::{CatchResultExt, Context, Function, Promise, Runtime as JsRuntime};
use tokio_util::sync::CancellationToken;

use super::{NativeSearchContext, ToolExecutionContext, tool_error, tool_success};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_SCRIPT_BYTES: usize = 64 * 1024;
const MAX_CALLS: usize = 32;
const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(60);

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
    let names: Vec<_> = state
        .available_tools
        .iter()
        .filter(|name| {
            !matches!(
                name.as_str(),
                "code_mode" | "project.ask_user" | "project.complete_work" | "answer_decision"
            )
        })
        .cloned()
        .collect();
    let available = names.clone();
    let child = cancellation.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let worker_cancel = child.clone();
    let handle = tokio::runtime::Handle::current();
    let workers = context.runtime.inner.store_workers.clone();
    let worker = workers.spawn_blocking(move || {
        let count = AtomicUsize::new(0);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let call_log = calls.clone();
        let result = run(
            &code,
            &names,
            worker_cancel.clone(),
            move |name, arguments| {
                if count.fetch_add(1, Ordering::Relaxed) >= MAX_CALLS {
                    return serde_json::to_string(&tool_error(
                        "tool_limit",
                        "Code mode permits at most 32 tool calls.",
                    ))
                    .map_err(|error| error.to_string());
                }
                if !available.contains(&name)
                    || matches!(
                        name.as_str(),
                        "code_mode"
                            | "project.ask_user"
                            | "project.complete_work"
                            | "answer_decision"
                    )
                {
                    return serde_json::to_string(&tool_error(
                        "tool_unavailable",
                        "This tool must be called directly, not from code mode.",
                    ))
                    .map_err(|error| error.to_string());
                }
                let future: std::pin::Pin<
                    Box<dyn std::future::Future<Output = Result<String, String>>>,
                > = Box::pin(invoke(
                    context.clone(),
                    provider_id.clone(),
                    (name.clone(), arguments),
                    worker_cancel.clone(),
                    if name == "web_search" {
                        native_search.as_ref().map(NativeSearchContext::fresh)
                    } else {
                        None
                    },
                ));
                let result = handle.block_on(future);
                let status = result
                    .as_ref()
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                    .and_then(|value| {
                        value
                            .get("status")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    });
                call_log.borrow_mut().push(format!(
                    "{name}: {}",
                    status.as_deref().unwrap_or("unknown")
                ));
                result
            },
        );
        (result, calls.borrow().join("\n"))
    });
    let result = tokio::select! {
        () = cancellation.cancelled() => return ToolOutcome::Cancelled,
        result = tokio::time::timeout(TIMEOUT, worker) => result,
    };
    match result {
        Ok(Ok((Ok(output), calls))) if !cancellation.is_cancelled() => {
            tool_success(format!("{output}\nTool calls:\n{calls}"))
        }
        _ if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        Ok(Ok((Err(error), calls))) => {
            let detail: String = error.chars().take(512).collect();
            tool_error(
                "code_mode_failed",
                format!(
                    "Code execution failed: {detail}. Check tool effects before retrying.\nTool calls:\n{calls}"
                ),
            )
        }
        _ => tool_error(
            "code_mode_failed",
            "Code execution timed out or its worker failed. Check tool effects before retrying.",
        ),
    }
}

async fn invoke(
    mut context: ToolExecutionContext,
    provider_id: ProviderCallId,
    input: (String, String),
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<String, String> {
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
        cancellation.cancel();
        drop(state.feedback.send(Err(crate::RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))));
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
            Ok(messages) => {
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
    serde_json::to_string(outcome).map_err(|error| error.to_string())
}

fn run(
    code: &str,
    tools: &[String],
    cancellation: CancellationToken,
    invoke: impl Fn(String, String) -> Result<String, String> + 'static,
) -> Result<String, String> {
    if code.len() > MAX_SCRIPT_BYTES {
        return Err("Code is too long.".into());
    }
    let runtime = JsRuntime::new().map_err(|error| error.to_string())?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(1024 * 1024);
    let deadline = Instant::now() + TIMEOUT;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        cancellation.is_cancelled() || Instant::now() >= deadline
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
        let names = serde_json::to_string(tools).map_err(|error| error.to_string())?;
        let prelude = format!(
            r#"globalThis.ALL_TOOLS = {names};
const output = [];
globalThis.text = value => output.push(typeof value === 'string' ? value : JSON.stringify(value));
globalThis.tools = new Proxy(Object.create(null), {{
  get: (_, name) => args => JSON.parse(__tool(String(name), JSON.stringify(args ?? {{}})))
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
            .map_err(|error| error.to_string())?;
        let output = ctx
            .eval::<String, _>("output.join('\\n')")
            .map_err(|error| error.to_string())?;
        if output.len() > MAX_OUTPUT_BYTES {
            return Err("Code output exceeded 64 KiB.".into());
        }
        Ok(output)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_can_filter_tool_results_without_host_access() {
        let output = run(
            "const result = await tools['list_projects']({}); text(result.value); text(typeof process);",
            &["list_projects".into()],
            CancellationToken::new(),
            |name, args| {
                assert_eq!(name, "list_projects");
                assert_eq!(args, "{}");
                Ok(r#"{"value":"selected"}"#.into())
            },
        )
        .unwrap();
        assert_eq!(output, "selected\nundefined");
    }

    #[test]
    fn cancelled_script_does_not_run_forever() {
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert!(run("while (true) {}", &[], cancellation, |_, _| Ok("{}".into())).is_err());
    }
}
