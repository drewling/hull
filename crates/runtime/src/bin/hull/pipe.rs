//! One-shot CLI output, including local operations that never admit a model turn.

use hull_runtime::cli;
use std::{
    io::{IsTerminal, Read},
    path::Path,
};

pub(super) async fn run_pipe(
    data_dir: &Path,
    prompt: Option<&str>,
    output_format: cli::PipeOutputFormat,
    verbose: bool,
) -> Result<(), (String, bool)> {
    let json_output = false;
    let _lock =
        cli::PipeRunLock::acquire(data_dir).map_err(|error| (error.to_string(), json_output))?;
    let mut stdin = String::new();
    if prompt.is_none() && !std::io::stdin().is_terminal() {
        std::io::stdin()
            .read_to_string(&mut stdin)
            .map_err(|error| (format!("read pipe input: {error}"), json_output))?;
    }
    let prompt = cli::resolve_pipe_input(prompt, &stdin)
        .map_err(|error| (error.to_string(), json_output))?;
    let local_help = cli::is_help_request(&prompt) || cli::is_init_request(&prompt);
    let _headless_keychain_guard = if local_help {
        None
    } else {
        Some(cli::suppress_keychain_prompts().map_err(|error| (error.to_string(), json_output))?)
    };
    let artifact_root = data_dir.join("artifacts");
    let opened = if local_help {
        cli::open_help_runtime(data_dir).await
    } else {
        cli::open_runtime(data_dir).await
    };
    let (runtime, project) = opened.map_err(|error| (error.to_string(), json_output))?;
    if !local_help && verbose {
        eprintln!("Running one task on the Hull CLI seat...");
    }
    let result = cli::run_pipe_prompt(&runtime, project, data_dir, &artifact_root, &prompt)
        .await
        .map_err(|error| (error.to_string(), json_output));
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain).await;
    let result = result?;
    shutdown.map_err(|error| (error.to_string(), json_output))?;
    if output_format == cli::PipeOutputFormat::StreamJson {
        for event in result["events"].as_array().into_iter().flatten() {
            println!(
                "{}",
                cli::render_stream_event(event)
                    .map_err(|error| (error.to_string(), json_output))?
            );
        }
    } else {
        if verbose {
            for event in result["events"].as_array().into_iter().flatten() {
                if event["type"] == "tool_call" {
                    eprintln!(
                        "{}",
                        cli::render_stream_event(event)
                            .map_err(|error| (error.to_string(), json_output))?
                    );
                }
            }
        }
        println!("{}", result["answer"].as_str().unwrap_or_default());
    }
    Ok(())
}
