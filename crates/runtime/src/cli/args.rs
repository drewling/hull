//! CLI grammar and usage, independent of Runtime execution.

use super::{CliCommand, CliError, CliRequest, PipeOutputFormat};
use crate::SeatTurnLimit;
use std::path::PathBuf;

/// Parses the small, stable command grammar without adding an argument-parsing dependency.
///
/// # Errors
/// Returns an error when arguments do not match the command grammar.
pub fn parse_args(args: &[String]) -> Result<CliRequest, CliError> {
    let mut args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let json_output = args.contains(&"--json");
    args.retain(|arg| *arg != "--json");
    let command = if args.first() == Some(&"-p") {
        if json_output {
            return Err(CliError(
                "pipe mode uses --output-format stream-json instead of --json".into(),
            ));
        }
        parse_pipe_args(&args[1..])?
    } else {
        match args.as_slice() {
            [] => {
                return Err(CliError(
                    "missing command. Run 'hull --help' for usage.".into(),
                ));
            }
            ["run"] => CliCommand::Run {
                idle_after_seconds: None,
            },
            ["run", "--idle-after-seconds"] => {
                return Err(CliError(
                    "missing value for '--idle-after-seconds'. Run 'hull --help' for usage."
                        .into(),
                ));
            }
            ["run", "--idle-after-seconds", seconds] => CliCommand::Run {
                idle_after_seconds: Some(parse_u64(seconds, "idle-after-seconds").map_err(
                    |_| {
                        CliError(format!(
                            "invalid value '{seconds}' for '--idle-after-seconds'; expected a non-negative integer. Run 'hull --help' for usage."
                        ))
                    },
                )?),
            },
            ["status"] => CliCommand::Status,
            ["seats"] => CliCommand::Seats,
            ["projects"] => CliCommand::Projects,
            ["work", "create", rest @ ..] => parse_work_create(rest)?,
            ["work", "list", rest @ ..] => parse_work_list(rest)?,
            ["work", "status", rest @ ..] => parse_work_status(rest)?,
            ["inbox"] => CliCommand::Inbox,
            ["voice", "install"] => CliCommand::VoiceInstall,
            ["inbox", "answer", decision, option] => CliCommand::InboxAnswer {
                decision: (*decision).to_owned(),
                option: (*option).to_owned(),
                response: None,
            },
            ["inbox", "answer", decision, option, response] => CliCommand::InboxAnswer {
                decision: (*decision).to_owned(),
                option: (*option).to_owned(),
                response: Some((*response).to_owned()),
            },
            ["seat"] => {
                return Err(CliError(
                    "missing seat ID and command. Run 'hull --help' for usage.".into(),
                ));
            }
            ["seat", seat] => {
                return Err(CliError(format!(
                    "missing command for seat '{seat}'. Run 'hull --help' for usage."
                )));
            }
            ["seat", seat, rest @ ..] => parse_seat_command(seat, rest)?,
            _ if is_short_command(&args) => return Err(short_command_usage_error(&args)),
            _ if args.first().is_some_and(|command| {
                matches!(
                    *command,
                    "projects" | "work" | "inbox" | "voice"
                )
            }) =>
            {
                return Err(CliError(usage().to_owned()));
            }
            [command, ..] => {
                return Err(CliError(format!(
                    "unknown command '{command}'. Run 'hull --help' for usage."
                )));
            }
        }
    };
    Ok(CliRequest {
        json: json_output,
        command,
    })
}

fn is_short_command(args: &[&str]) -> bool {
    args.first()
        .is_some_and(|command| matches!(*command, "run" | "status" | "seats"))
}

fn short_command_usage_error(args: &[&str]) -> CliError {
    let Some(command) = args.first().copied() else {
        return CliError(usage().into());
    };
    let unexpected = if command == "run" && args.get(1) == Some(&"--idle-after-seconds") {
        args.get(3).or(args.get(1))
    } else {
        args.get(1)
    }
    .copied()
    .unwrap_or("argument");
    CliError(format!(
        "unexpected argument '{unexpected}' for 'hull {command}'. Run 'hull --help' for usage."
    ))
}

fn parse_seat_command(seat: &str, args: &[&str]) -> Result<CliCommand, CliError> {
    Ok(match args {
        ["transcript"] => CliCommand::SeatTranscript {
            seat: seat.to_owned(),
            cursor: None,
        },
        ["transcript", "--cursor", cursor] => CliCommand::SeatTranscript {
            seat: seat.to_owned(),
            cursor: Some(
                serde_json::from_str(cursor)
                    .map_err(|_| CliError("invalid transcript continuation JSON".into()))?,
            ),
        },
        ["turn-limit", "unlimited"] => CliCommand::SeatTurnLimit {
            seat: seat.to_owned(),
            limit: Some(SeatTurnLimit::Unlimited),
        },
        ["turn-limit", "default"] => CliCommand::SeatTurnLimit {
            seat: seat.to_owned(),
            limit: None,
        },
        ["turn-limit", rounds] => {
            let rounds = rounds
                .parse::<usize>()
                .ok()
                .filter(|rounds| *rounds > 0)
                .ok_or_else(|| {
                    CliError(
                        "turn-limit must be a positive integer, `unlimited`, or `default`".into(),
                    )
                })?;
            CliCommand::SeatTurnLimit {
                seat: seat.to_owned(),
                limit: Some(SeatTurnLimit::Limited(rounds)),
            }
        }
        ["send", rest @ ..] => parse_seat_send(seat, rest)?,
        _ => return Err(CliError(usage().to_owned())),
    })
}

fn parse_work_create(args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut seat, mut project, mut prompt) = (None, None, None);
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        if option.starts_with("--") {
            let target = match option {
                "--seat" => &mut seat,
                "--project" => &mut project,
                _ => {
                    return Err(CliError(format!(
                        "unexpected argument '{option}' for 'hull work create'. Run 'hull --help' for usage."
                    )));
                }
            };
            if target.is_some() {
                return Err(CliError(format!(
                    "duplicate argument '{option}' for 'hull work create'. Run 'hull --help' for usage."
                )));
            }
            let value = args.get(index + 1).filter(|value| !value.starts_with("--"))
                .ok_or_else(|| {
                    CliError(format!(
                        "missing value for '{option}' in 'hull work create'. Run 'hull --help' for usage."
                    ))
                })?;
            *target = Some((*value).to_owned());
            index += 2;
        } else if prompt.replace(option.to_owned()).is_none() {
            index += 1;
        } else {
            return Err(CliError(format!(
                "unexpected argument '{option}' for 'hull work create'. Run 'hull --help' for usage."
            )));
        }
    }
    let prompt = prompt
        .filter(|prompt| !prompt.trim().is_empty())
        .ok_or_else(|| CliError("work prompt must not be empty".into()))?;
    Ok(CliCommand::WorkCreate {
        seat,
        project,
        prompt,
    })
}

fn parse_work_list(args: &[&str]) -> Result<CliCommand, CliError> {
    let project = match args {
        [] => None,
        ["--project", project] => Some((*project).to_owned()),
        _ => return Err(CliError(usage().to_owned())),
    };
    Ok(CliCommand::WorkList { project })
}

fn parse_work_status(args: &[&str]) -> Result<CliCommand, CliError> {
    let (task, project) = match args {
        [task] => ((*task).to_owned(), None),
        [task, "--project", project] => ((*task).to_owned(), Some((*project).to_owned())),
        _ => return Err(CliError(usage().to_owned())),
    };
    Ok(CliCommand::WorkStatus { task, project })
}

fn parse_pipe_args(args: &[&str]) -> Result<CliCommand, CliError> {
    let mut prompt = None;
    let mut output_format = PipeOutputFormat::Text;
    let mut verbose = false;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
            "-v" if !verbose => {
                verbose = true;
                index += 1;
            }
            "-v" => return Err(CliError(usage().to_owned())),
            "--output-format" if index + 1 < args.len() => {
                if output_format != PipeOutputFormat::Text || args[index + 1] != "stream-json" {
                    return Err(CliError("output format must be stream-json".into()));
                }
                output_format = PipeOutputFormat::StreamJson;
                index += 2;
            }
            value if value.starts_with('-') => return Err(CliError(usage().to_owned())),
            value if prompt.is_none() => {
                prompt = Some(value.to_owned());
                index += 1;
            }
            _ => return Err(CliError(usage().to_owned())),
        }
    }
    Ok(CliCommand::Pipe {
        prompt,
        output_format,
        verbose,
    })
}

fn parse_seat_send(seat: &str, args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut route, mut source, mut effort, mut max_output_tokens) = (None, None, None, None);
    let mut text = None;
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        if !option.starts_with("--") {
            if text.replace(option).is_some() {
                return Err(CliError(usage().to_owned()));
            }
            index += 1;
            continue;
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| CliError(usage().to_owned()))?;
        match option {
            "--route" if route.is_none() => route = Some((*value).to_owned()),
            "--source" if source.is_none() => source = Some(PathBuf::from(value)),
            "--effort" if effort.is_none() => {
                effort =
                    Some(value.parse().map_err(|()| {
                        CliError("effort must be one of low, medium, or high".into())
                    })?);
            }
            "--max-output-tokens" if max_output_tokens.is_none() => {
                let parsed = value
                    .parse::<u32>()
                    .map_err(|_| CliError("max-output-tokens must be a positive integer".into()))?;
                if parsed == 0 {
                    return Err(CliError(
                        "max-output-tokens must be a positive integer".into(),
                    ));
                }
                max_output_tokens = Some(parsed);
            }
            _ => return Err(CliError(usage().to_owned())),
        }
        index += 2;
    }
    let text = text.ok_or_else(|| CliError(usage().to_owned()))?;
    Ok(CliCommand::SeatSend {
        seat: seat.to_owned(),
        text: text.to_owned(),
        route,
        source,
        effort,
        max_output_tokens,
    })
}

fn parse_u64(value: &str, label: &str) -> Result<u64, CliError> {
    value
        .parse()
        .map_err(|_| CliError(format!("{label} must be a non-negative integer")))
}

#[must_use]
pub fn usage() -> &'static str {
    "Usage: hull [--json] -p [-v] [PROMPT] [--output-format stream-json] | run [--idle-after-seconds N] | status | seats | seat ID transcript [--cursor CURSOR_JSON] (active run or latest run only, not full seat history, one page per call, pass next_cursor back unchanged) | seat ID send [--route ID] [--source FILE] [--effort LEVEL] [--max-output-tokens N] TEXT | seat ID turn-limit N|unlimited|default | projects | work create [--seat ID] [--project ID] PROMPT | work list [--project ID] | work status TASK_ID [--project ID] | inbox [answer DECISION OPTION [RESPONSE]] | auth login PROVIDER [--route ID] | auth logout PROVIDER [--route ID] | auth status [--check] | voice install\nUsage errors exit 2; invalid data and runtime errors exit 1."
}

/// Reports whether a CLI diagnostic describes command usage rather than invalid data or runtime
/// failure.
#[must_use]
pub fn is_usage_error(message: &str) -> bool {
    message == usage()
        || message.starts_with("unknown command '")
        || message.starts_with("missing command.")
        || message.starts_with("missing seat ID")
        || message.starts_with("missing command for seat '")
        || message.starts_with("unexpected argument '")
        || message.starts_with("duplicate argument '")
        || message.starts_with("missing value for '")
        || message.starts_with("invalid value '") && message.contains("for '--idle-after-seconds'")
        || message.starts_with("turn-limit must be a positive integer")
        || message.starts_with("Usage: hull auth ")
        || message.starts_with("missing provider for `hull auth ")
}

#[cfg(test)]
mod tests;
