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
fn parser_accepts_explicit_voice_model_install_command() {
    assert_eq!(
        parse_args(&["voice".into(), "install".into()])
            .unwrap()
            .command,
        CliCommand::VoiceInstall
    );
}

#[test]
fn parser_rejects_unknown_commands_with_usage() {
    let error = parse_args(&["unknown".into()]).unwrap_err();
    assert_eq!(
        error.0,
        "unknown command 'unknown'. Run 'hull --help' for usage."
    );
    assert!(is_usage_error(&error.0));
    assert!(!error.0.contains("Usage: hull [--json]"));
}

#[test]
fn parser_reports_short_command_usage_errors_concisely() {
    let cases = [
        (
            vec!["run", "--bogus"],
            "unexpected argument '--bogus' for 'hull run'. Run 'hull --help' for usage.",
        ),
        (
            vec!["run", "--idle-after-seconds"],
            "missing value for '--idle-after-seconds'. Run 'hull --help' for usage.",
        ),
        (
            vec!["run", "--idle-after-seconds", "nope"],
            "invalid value 'nope' for '--idle-after-seconds'; expected a non-negative integer. Run 'hull --help' for usage.",
        ),
        (
            vec!["status", "--bogus"],
            "unexpected argument '--bogus' for 'hull status'. Run 'hull --help' for usage.",
        ),
        (
            vec!["seats", "--bogus"],
            "unexpected argument '--bogus' for 'hull seats'. Run 'hull --help' for usage.",
        ),
    ];

    for (args, expected) in cases {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let error = parse_args(&args).unwrap_err();
        assert_eq!(error.0, expected);
        assert!(is_usage_error(&error.0));
    }
}

#[test]
fn parser_explains_bare_seat_command_without_dumping_full_usage() {
    let error = parse_args(&["seat".into()]).unwrap_err();

    assert_eq!(
        error.0,
        "missing seat ID and command. Run 'hull --help' for usage."
    );
    assert!(is_usage_error(&error.0));
}

#[test]
fn parser_rejects_removed_seat_stop_command() {
    let error = parse_args(&["seat".into(), "seat-id".into(), "stop".into()]).unwrap_err();
    assert!(error.0.contains("Usage: hull"));
    assert!(!error.0.contains("seat ID stop"));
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
            verbose: false,
        }
    );
    assert_eq!(
        parse_args(&["-p".into(), "-v".into(), "summarize".into()])
            .unwrap()
            .command,
        CliCommand::Pipe {
            prompt: Some("summarize".into()),
            output_format: PipeOutputFormat::Text,
            verbose: true,
        }
    );
    assert!(parse_args(&["-p".into(), "-v".into(), "-v".into()]).is_err());
    assert!(parse_args(&["-p".into(), "--output-format".into(), "text".into(),]).is_err());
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
