use super::*;
use hull_providers::ProviderEffort;

#[test]
fn parser_accepts_seat_turn_limit_modes_and_rejects_zero() {
    let parse = |limit: &str| {
        parse_args(&[
            "seat".into(),
            "seat-id".into(),
            "turn-limit".into(),
            limit.into(),
        ])
        .unwrap()
        .command
    };
    assert_eq!(
        parse("7"),
        CliCommand::SeatTurnLimit {
            seat: "seat-id".into(),
            limit: Some(SeatTurnLimit::Limited(7)),
        }
    );
    assert_eq!(
        parse("unlimited"),
        CliCommand::SeatTurnLimit {
            seat: "seat-id".into(),
            limit: Some(SeatTurnLimit::Unlimited),
        }
    );
    assert_eq!(
        parse("default"),
        CliCommand::SeatTurnLimit {
            seat: "seat-id".into(),
            limit: None,
        }
    );
    let zero = ["seat", "seat-id", "turn-limit", "0"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert!(parse_args(&zero).is_err());
}

#[test]
fn parser_accepts_json_in_any_position_and_parses_send_configuration() {
    let request = parse_args(&[
        "seat".into(),
        "seat-id".into(),
        "send".into(),
        "--route".into(),
        "provider-route".into(),
        "--source".into(),
        "routes.toml".into(),
        "--effort".into(),
        "low".into(),
        "--max-output-tokens".into(),
        "64".into(),
        "hello".into(),
        "--json".into(),
    ])
    .unwrap();
    assert!(request.json);
    assert_eq!(
        request.command,
        CliCommand::SeatSend {
            seat: "seat-id".into(),
            text: "hello".into(),
            route: Some("provider-route".into()),
            source: Some(PathBuf::from("routes.toml")),
            effort: Some(ProviderEffort::Low),
            max_output_tokens: Some(64),
        }
    );
}

#[test]
fn parser_leaves_send_route_selection_to_host_configuration() {
    let request = parse_args(&[
        "seat".into(),
        "seat-id".into(),
        "send".into(),
        "hello".into(),
    ])
    .unwrap();
    assert_eq!(
        request.command,
        CliCommand::SeatSend {
            seat: "seat-id".into(),
            text: "hello".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        }
    );
}

#[test]
fn parser_rejects_zero_output_cap_and_unknown_effort() {
    for args in [
        vec!["seat", "seat-id", "send", "--max-output-tokens", "0", "hi"],
        vec!["seat", "seat-id", "send", "--effort", "extreme", "hi"],
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert!(parse_args(&args).is_err());
    }
}

#[test]
fn parser_accepts_seat_undo_command() {
    assert_eq!(
        parse_args(&["seat".into(), "seat-id".into(), "undo".into()])
            .unwrap()
            .command,
        CliCommand::SeatUndo {
            seat: "seat-id".into()
        }
    );
}

#[test]
fn parser_accepts_task_input_and_same_task_retry_commands() {
    assert_eq!(
        parse_args(&[
            "task".into(),
            "input".into(),
            "task-id".into(),
            "--project".into(),
            "project-id".into(),
        ])
        .unwrap()
        .command,
        CliCommand::TaskInput {
            task: "task-id".into(),
            project: Some("project-id".into()),
        }
    );
    assert_eq!(
        parse_args(&[
            "seat".into(),
            "seat-id".into(),
            "retry".into(),
            "task-id".into(),
        ])
        .unwrap()
        .command,
        CliCommand::SeatRetry {
            seat: "seat-id".into(),
            task: "task-id".into(),
        }
    );
}

#[test]
fn parser_accepts_explicit_voice_model_install_command() {
    assert_eq!(
        parse_args(&["voice".into(), "install".into()])
            .unwrap()
            .command,
        CliCommand::VoiceInstall
    );
}

#[test]
fn parser_accepts_presence_transitions_and_briefing() {
    assert!(usage().contains("pass the returned next cursor unchanged"));
    assert_eq!(
        parse_args(&["presence".into(), "set".into(), "away".into()])
            .unwrap()
            .command,
        CliCommand::PresenceSet {
            mode: hull_core::PresenceMode::Away,
        }
    );
    assert_eq!(
        parse_args(&["presence".into(), "set".into(), "present".into()])
            .unwrap()
            .command,
        CliCommand::PresenceSet {
            mode: hull_core::PresenceMode::Present,
        }
    );
    assert_eq!(
        parse_args(&["briefing".into(), "--json".into()]).unwrap(),
        CliRequest {
            json: true,
            command: CliCommand::Briefing { cursor: None },
        }
    );
    assert_eq!(
        parse_args(&["briefing".into(), "--cursor".into(), "opaque-cursor".into(),])
            .unwrap()
            .command,
        CliCommand::Briefing {
            cursor: Some("opaque-cursor".into()),
        }
    );
    assert!(parse_args(&["presence".into(), "set".into(), "maybe".into()]).is_err());
}

#[test]
fn parser_accepts_transcript_continuation_cursor() {
    let cursor = hull_core::TranscriptCursor::new(
        hull_core::ProjectId::new(),
        hull_core::RunId::new(),
        Some(4),
        9,
        hull_core::EventCursor::new(17),
    );
    let encoded = serde_json::to_string(&cursor).unwrap();
    let request = parse_args(&[
        "seat".into(),
        "seat-id".into(),
        "transcript".into(),
        "--cursor".into(),
        encoded,
    ])
    .unwrap();

    assert_eq!(
        request.command,
        CliCommand::SeatTranscript {
            seat: "seat-id".into(),
            cursor: Some(cursor),
        }
    );
    assert!(
        parse_args(&[
            "seat".into(),
            "seat-id".into(),
            "transcript".into(),
            "--cursor".into(),
            "not-json".into(),
        ])
        .is_err()
    );
}

#[test]
fn parser_rejects_unknown_commands_with_usage() {
    let error = parse_args(&["unknown".into()]).unwrap_err();
    assert!(error.0.contains("Usage: hull"));
}

#[test]
fn pipe_parser_accepts_prompt_and_jsonl_and_rejects_conflicting_formats() {
    let parsed = parse_args(&[
        "-p".into(),
        "summarize".into(),
        "--output-format".into(),
        "stream-json".into(),
    ])
    .unwrap();
    assert_eq!(
        parsed.command,
        CliCommand::Pipe {
            prompt: Some("summarize".into()),
            output_format: PipeOutputFormat::StreamJson,
        }
    );
    assert!(parse_args(&["-p".into(), "--output-format".into(), "text".into(),]).is_err());
}

#[test]
fn parser_accepts_mission_create_list_and_slice_commands() {
    assert_eq!(
        parse_args(&["mission".into(), "create".into(), "Slice 05".into()])
            .unwrap()
            .command,
        CliCommand::MissionCreate {
            name: "Slice 05".into()
        }
    );
    assert_eq!(
        parse_args(&["mission".into(), "list".into()])
            .unwrap()
            .command,
        CliCommand::MissionList
    );
    assert_eq!(
        parse_args(&[
            "mission".into(),
            "slice".into(),
            "mission-id".into(),
            "Build CLI".into()
        ])
        .unwrap()
        .command,
        CliCommand::MissionSlice {
            mission: "mission-id".into(),
            name: "Build CLI".into()
        }
    );
}

#[test]
fn parser_accepts_work_commands_with_auto_or_explicit_assignment() {
    let auto = parse_args(&[
        "work".into(),
        "create".into(),
        "--project".into(),
        "project-id".into(),
        "A queued task".into(),
    ])
    .unwrap();
    assert_eq!(
        auto.command,
        CliCommand::WorkCreate {
            seat: None,
            project: Some("project-id".into()),
            prompt: "A queued task".into(),
        }
    );
    let explicit = parse_args(&[
        "work".into(),
        "create".into(),
        "--seat".into(),
        "seat-id".into(),
        "A queued task".into(),
    ])
    .unwrap();
    assert_eq!(
        explicit.command,
        CliCommand::WorkCreate {
            seat: Some("seat-id".into()),
            project: None,
            prompt: "A queued task".into(),
        }
    );
    assert!(parse_args(&["work".into(), "list".into()]).is_ok());
    assert!(parse_args(&["work".into(), "status".into(), "task-id".into()]).is_ok());
}

#[test]
fn parser_accepts_routine_create_list_pause_and_run_now_commands() {
    let cases = [
        (
            vec!["routine", "create", "routine.json"],
            CliCommand::RoutineCreate {
                definition: PathBuf::from("routine.json"),
            },
        ),
        (vec!["routine", "list"], CliCommand::RoutineList),
        (
            vec!["routine", "pause", "routine-id"],
            CliCommand::RoutinePause {
                routine: "routine-id".into(),
            },
        ),
        (
            vec!["routine", "run-now", "routine-id"],
            CliCommand::RoutineRunNow {
                routine: "routine-id".into(),
            },
        ),
    ];
    for (args, expected) in cases {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(parse_args(&args).unwrap().command, expected);
    }
}
