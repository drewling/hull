//! One-shot CLI output, including local operations that never admit a model turn.

use hull_cli as cli;
use std::{
    io::{self, IsTerminal, Read},
    path::Path,
};

const MAX_PIPE_STDIN_BYTES: usize = 1024 * 1024;

fn read_pipe_stdin(input: impl Read) -> io::Result<String> {
    let mut bytes = Vec::with_capacity(MAX_PIPE_STDIN_BYTES + 1);
    input
        .take((MAX_PIPE_STDIN_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PIPE_STDIN_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "stdin exceeds the 1 MiB limit",
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(super) async fn run_pipe(
    data_dir: &Path,
    prompt: Option<&str>,
    output_format: cli::PipeOutputFormat,
    verbose: bool,
) -> Result<(), (String, bool)> {
    let json_output = false;
    let _lock =
        cli::PipeRunLock::acquire(data_dir).map_err(|error| (error.to_string(), json_output))?;
    let local_prompt =
        prompt.is_some_and(|prompt| cli::is_help_request(prompt) || cli::is_init_request(prompt));
    let mut stdin = String::new();
    if !local_prompt && !std::io::stdin().is_terminal() {
        stdin = read_pipe_stdin(std::io::stdin())
            .map_err(|error| (format!("read pipe input: {error}"), json_output))?;
    }
    let prompt = cli::resolve_pipe_input(prompt, &stdin)
        .map_err(|error| (error.to_string(), json_output))?;
    let local_help = cli::is_help_request(&prompt) || cli::is_init_request(&prompt);
    if !local_help && verbose {
        eprintln!("Running one task on the Hull CLI seat...");
    }
    let result = run_prompt(data_dir, &prompt).await?;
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

/// Runs the prompt in the Hull app when it owns the workspace, otherwise in this process.
async fn run_prompt(data_dir: &Path, prompt: &str) -> Result<serde_json::Value, (String, bool)> {
    let fail = |error: cli::CliError| (error.to_string(), false);
    if let Some(result) = cli::execute_pipe_in_app(data_dir, prompt)
        .await
        .map_err(fail)?
    {
        return Ok(result);
    }
    let command = cli::CliCommand::Pipe {
        prompt: Some(prompt.to_owned()),
        output_format: cli::PipeOutputFormat::Text,
        verbose: false,
    };
    let (runtime, project) = cli::open_command_runtime(data_dir, &command)
        .await
        .map_err(fail)?;
    let project = cli::require_project(project).map_err(fail)?;
    let artifact_root = data_dir.join("artifacts");
    let result = cli::run_pipe_prompt(
        &runtime,
        project,
        data_dir,
        &artifact_root,
        prompt,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .map_err(fail);
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain).await;
    let result = result?;
    shutdown.map_err(|error| (error.to_string(), false))?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{MAX_PIPE_STDIN_BYTES, read_pipe_stdin};

    #[test]
    fn pipe_stdin_accepts_inputs_up_to_one_mebibyte() {
        let mut input = "x".repeat(MAX_PIPE_STDIN_BYTES);
        assert_eq!(read_pipe_stdin(input.as_bytes()).unwrap(), input);
        input.push('x');
        let error = read_pipe_stdin(input.as_bytes()).expect_err("oversized stdin is rejected");
        assert_eq!(error.to_string(), "stdin exceeds the 1 MiB limit");
    }
}
