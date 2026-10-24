use std::{env, path::PathBuf, process::ExitCode};

use hull_runtime::cli::{self, CliCommand};
use serde_json::json;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, json_output)) => {
            let rendered = if json_output {
                json!({ "error": message }).to_string()
            } else {
                format!("hull: {message}")
            };
            eprintln!("{rendered}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), (String, bool)> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let request = cli::parse_args(&args)
        .map_err(|error| (error.to_string(), args.iter().any(|arg| arg == "--json")))?;
    let json_output = request.json;
    let data_dir = env::var_os("HULL_DATA_DIR")
        .map(PathBuf::from)
        .map_or_else(cli::default_data_dir, Ok)
        .map_err(|error| (error.to_string(), json_output))?;
    let artifact_root = data_dir.join("artifacts");
    let (runtime, project) = cli::open_runtime(&data_dir)
        .await
        .map_err(|error| (error.to_string(), json_output))?;

    if let CliCommand::Run { idle_after_seconds } = request.command {
        cli::run_foreground(&runtime, project, &data_dir, idle_after_seconds)
            .await
            .map_err(|error| (error.to_string(), json_output))?;
        let value = json!({ "project": project, "running": false, "stopped": true });
        println!(
            "{}",
            cli::render_output(&value, json_output)
                .map_err(|error| (error.to_string(), json_output))?
        );
        return Ok(());
    }

    let value = cli::execute(&runtime, project, &artifact_root, &request.command)
        .await
        .map_err(|error| (error.to_string(), json_output));
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain).await;
    let value = value?;
    shutdown.map_err(|error| (error.to_string(), json_output))?;
    println!(
        "{}",
        cli::render_output(&value, json_output)
            .map_err(|error| (error.to_string(), json_output))?
    );
    Ok(())
}
