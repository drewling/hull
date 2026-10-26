use hull_providers::claude_cli::{ClaudeCliEvent, ClaudeCliRequest, ClaudeCliRunner};
use std::{env, io::Write};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prompt = env::args()
        .nth(1)
        .ok_or("usage: cargo run -p hull-providers --example claude_cli_smoke -- 'Say hello'")?;
    let working_directory = env::current_dir()?;
    let mut run = ClaudeCliRunner::new()
        .start(
            ClaudeCliRequest {
                prompt,
                working_directory,
                model: "sonnet".to_owned(),
                effort: None,
                tools: Vec::new(),
            },
            CancellationToken::new(),
        )
        .await?;

    let mut streamed = String::new();
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        tokio::select! {
            signal = &mut interrupt => {
                signal?;
                run.cancel();
                break;
            }
            event = run.next_event() => {
                match event {
                    Some(ClaudeCliEvent::TextDelta(text)) => {
                        print!("{text}");
                        std::io::stdout().flush()?;
                        streamed.push_str(&text);
                    }
                    Some(ClaudeCliEvent::Result(result)) => {
                        if result.text != streamed {
                            println!("\n{}", result.text);
                        }
                    }
                    None => break,
                }
            }
        }
    }

    run.finish().await?;
    println!();
    Ok(())
}
