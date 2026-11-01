use super::*;
use hull_providers::ProviderEffort;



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






