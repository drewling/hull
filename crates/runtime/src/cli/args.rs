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
            ["run"] => CliCommand::Run {
                idle_after_seconds: None,
            },
            ["run", "--idle-after-seconds", seconds] => CliCommand::Run {
                idle_after_seconds: Some(parse_u64(seconds, "idle-after-seconds")?),
            },
            ["status"] => CliCommand::Status,
            ["seats"] => CliCommand::Seats,
            ["projects"] => CliCommand::Projects,
            ["mission", "create", name] => CliCommand::MissionCreate {
                name: (*name).to_owned(),
            },
            ["mission", "list"] => CliCommand::MissionList,
            ["mission", "slice", mission, name] => CliCommand::MissionSlice {
                mission: (*mission).to_owned(),
                name: (*name).to_owned(),
            },
            ["work", "create", rest @ ..] => parse_work_create(rest)?,
            ["work", "list", rest @ ..] => parse_work_list(rest)?,
            ["work", "status", rest @ ..] => parse_work_status(rest)?,
            ["task", "input", rest @ ..] => parse_task_input(rest)?,
            ["routine", "create", definition] => CliCommand::RoutineCreate {
                definition: PathBuf::from(definition),
            },
            ["routine", "list"] => CliCommand::RoutineList,
            ["routine", "pause", routine] => CliCommand::RoutinePause {
                routine: (*routine).to_owned(),
            },
            ["routine", "run-now", routine] => CliCommand::RoutineRunNow {
                routine: (*routine).to_owned(),
            },
            ["inbox"] => CliCommand::Inbox,
            ["presence", "set", "away"] => CliCommand::PresenceSet {
                mode: hull_core::PresenceMode::Away,
            },
            ["presence", "set", "present"] => CliCommand::PresenceSet {
                mode: hull_core::PresenceMode::Present,
            },
            ["briefing"] => CliCommand::Briefing { cursor: None },
            ["briefing", "--cursor", cursor] => CliCommand::Briefing {
                cursor: Some((*cursor).to_owned()),
            },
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
            ["seat", seat, rest @ ..] => parse_seat_command(seat, rest)?,
            _ => return Err(CliError(usage().to_owned())),
        }
    };
    Ok(CliRequest {
        json: json_output,
        command,
    })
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
        ["context", rest @ ..] => parse_seat_context(seat, rest)?,
        ["usage", rest @ ..] => super::seat_usage::parse(seat, rest)?,
        ["stop"] => CliCommand::SeatStop {
            seat: seat.to_owned(),
        },
        ["undo"] => CliCommand::SeatUndo {
            seat: seat.to_owned(),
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
        ["retry", task] => CliCommand::SeatRetry {
            seat: seat.to_owned(),
            task: (*task).to_owned(),
        },
        _ => return Err(CliError(usage().to_owned())),
    })
}

fn parse_seat_context(seat: &str, args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut system_prompt, mut append_system_prompt) = (None, None);
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        let value = args
            .get(index + 1)
            .ok_or_else(|| CliError(usage().to_owned()))?;
        let target = match option {
            "--system-prompt" => &mut system_prompt,
            "--append-system-prompt" => &mut append_system_prompt,
            _ => return Err(CliError(usage().to_owned())),
        };
        if target.replace((*value).to_owned()).is_some() {
            return Err(CliError(usage().to_owned()));
        }
        index += 2;
    }
    Ok(CliCommand::SeatContext {
        seat: seat.to_owned(),
        system_prompt,
        append_system_prompt,
    })
}

fn parse_work_create(args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut seat, mut project, mut prompt) = (None, None, None);
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        if option.starts_with("--") {
            let value = args
                .get(index + 1)
                .ok_or_else(|| CliError(usage().to_owned()))?;
            let target = match option {
                "--seat" => &mut seat,
                "--project" => &mut project,
                _ => return Err(CliError(usage().to_owned())),
            };
            if target.replace((*value).to_owned()).is_some() {
                return Err(CliError(usage().to_owned()));
            }
            index += 2;
        } else if prompt.replace(option.to_owned()).is_none() {
            index += 1;
        } else {
            return Err(CliError(usage().to_owned()));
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

fn parse_task_input(args: &[&str]) -> Result<CliCommand, CliError> {
    let (task, project) = match args {
        [task] => ((*task).to_owned(), None),
        [task, "--project", project] => ((*task).to_owned(), Some((*project).to_owned())),
        _ => return Err(CliError(usage().to_owned())),
    };
    Ok(CliCommand::TaskInput { task, project })
}

fn parse_pipe_args(args: &[&str]) -> Result<CliCommand, CliError> {
    let mut prompt = None;
    let mut output_format = PipeOutputFormat::Text;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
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
    "Usage: hull [--json] -p [PROMPT] [--output-format stream-json] | run [--idle-after-seconds N] | status | seats | seat ID transcript [--cursor CURSOR_JSON] (one page per call, pass next_cursor back unchanged) | seat ID usage [--limit N] [--after CURSOR_JSON] | seat ID context [--system-prompt TEXT] [--append-system-prompt TEXT] | seat ID send [--route ID] [--source FILE] [--effort LEVEL] [--max-output-tokens N] TEXT | seat ID retry TASK_ID | seat ID stop | seat ID undo | seat ID turn-limit N|unlimited|default | task input TASK_ID [--project ID] | projects | mission create NAME | mission list | mission slice MISSION_ID NAME | work create [--seat ID] [--project ID] PROMPT | work list [--project ID] | work status TASK_ID [--project ID] | routine create DEFINITION.json | routine list | routine pause ROUTINE_ID | routine run-now ROUTINE_ID | inbox [answer DECISION OPTION [RESPONSE]] | presence set away|present | briefing [--cursor CURSOR_JSON] (pass the returned next cursor unchanged) | voice install"
}

#[cfg(test)]
mod tests;
