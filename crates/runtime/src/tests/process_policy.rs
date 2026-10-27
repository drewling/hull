use super::*;

#[test]
fn project_shell_environment_keeps_login_values_and_drops_secrets() {
    let environment = project_shell_environment([
        (
            OsString::from("PATH"),
            OsString::from("/custom/bin:/usr/bin"),
        ),
        (OsString::from("HOME"), OsString::from("/home/test")),
        (OsString::from("USER"), OsString::from("test")),
        (OsString::from("SHELL"), OsString::from("/bin/sh")),
        (OsString::from("LANG"), OsString::from("en_US.UTF-8")),
        (OsString::from("TERM"), OsString::from("xterm")),
        (OsString::from("TMPDIR"), OsString::from("/tmp")),
        (
            OsString::from("AWS_SECRET_ACCESS_KEY"),
            OsString::from("must-not-pass"),
        ),
        (
            OsString::from("OPENAI_API_KEY"),
            OsString::from("must-not-pass"),
        ),
        (
            OsString::from("UNRELATED_SETTING"),
            OsString::from("must-not-pass"),
        ),
    ]);
    let environment: HashMap<_, _> = environment.into_iter().collect();

    assert_eq!(environment.len(), 7);
    assert_eq!(
        environment.get(std::ffi::OsStr::new("HOME")),
        Some(&OsString::from("/home/test"))
    );
    assert_eq!(
        environment.get(std::ffi::OsStr::new("USER")),
        Some(&OsString::from("test"))
    );
    let path = environment.get(std::ffi::OsStr::new("PATH")).unwrap();
    let path_entries = std::env::split_paths(path).collect::<Vec<_>>();
    assert_eq!(path_entries[0], PathBuf::from("/custom/bin"));
    for standard in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        assert!(path_entries.contains(&PathBuf::from(standard)));
    }
    assert!(!environment.contains_key(std::ffi::OsStr::new("AWS_SECRET_ACCESS_KEY")));
    assert!(!environment.contains_key(std::ffi::OsStr::new("OPENAI_API_KEY")));
    assert!(!environment.contains_key(std::ffi::OsStr::new("UNRELATED_SETTING")));
}

#[test]
fn project_shell_timeout_defaults_to_ten_minutes_and_accepts_a_longer_call_limit() {
    assert_eq!(
        project_shell_timeout_seconds(&serde_json::json!({"command": "true"})),
        Some(10 * 60)
    );
    assert_eq!(
        project_shell_timeout_seconds(
            &serde_json::json!({"command": "true", "timeout_seconds": 1800})
        ),
        Some(1800)
    );
    assert_eq!(
        project_shell_timeout_seconds(
            &serde_json::json!({"command": "true", "timeout_seconds": 0})
        ),
        None
    );
    assert_eq!(
        project_shell_timeout_seconds(
            &serde_json::json!({"command": "true", "timeout_seconds": -1})
        ),
        None
    );
}

#[cfg(unix)]
#[tokio::test]
async fn project_shell_resolves_path_and_allows_commands_over_forty_seconds() {
    let data_dir = tempfile::tempdir().unwrap();
    let project_root = data_dir.path().join("workspace");
    fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        data_dir.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            arguments: serde_json::json!({
                "command": "sleep 41 && command -v sh > shell-path-proof.txt && printf 'ran in project' > shell-proof.txt && pwd"
            }),
            fragment: r#"{"command":"sleep 41 && command -v sh > shell-path-proof.txt && printf 'ran in project' > shell-proof.txt && pwd"}"#.into(),
        }),
        vec![ToolRegistration::project_shell()],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "shell fixture".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "run a project command".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Run this command in the project",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("shell-proof.txt")).unwrap(),
        "ran in project"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("shell-path-proof.txt"))
            .unwrap()
            .trim_end(),
        "/bin/sh"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text == DEFAULT_SEAT_SYSTEM_PROMPT)
                })
        }));
}

#[test]
fn default_seat_system_prompt_contains_the_never_without_asking_list() {
    assert_eq!(
        DEFAULT_SEAT_SYSTEM_PROMPT,
        "Never do any of these without asking the user first: spend money, send anything client-facing, do irreversible harm outside the project, or send data to providers or sources the user did not configure."
    );
}
