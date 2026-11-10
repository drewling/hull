use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::Command,
    time::Duration,
};

use tempfile::TempDir;

#[test]
fn pipe_cli_prints_user_prompt_veto_without_dispatching_a_provider_request() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    write_route_config(&data_dir, listener.local_addr().unwrap().port());
    fs::write(
        project_dir.join("hooks.json"),
        r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"cat >/dev/null; exit 2"}]}]}}"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "do not dispatch this prompt"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Prompt blocked by configured hook"));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn pipe_cli_prints_the_assistant_response_after_pre_tool_use_denies_a_write() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    write_route_config(&data_dir, port);
    fs::write(
        project_dir.join("hooks.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"project.write_file","hooks":[{"type":"command","command":"cat >/dev/null; exit 2"}]}]}}"#,
    )
    .unwrap();
    let server = std::thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        let _first_request = read_http_request(&mut first);
        write_sse_response(
            &mut first,
            &[
                r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-write","name":"hull_70726f6a6563742e77726974655f66696c65"}}"#,
                r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-write","name":"hull_70726f6a6563742e77726974655f66696c65","arguments":"{\"path\":\"blocked.txt\",\"content\":\"must not be written\",\"expected_hash\":null}"}}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );

        let (mut second, _) = listener.accept().unwrap();
        let second_request = read_http_request(&mut second);
        assert!(String::from_utf8_lossy(&second_request).contains("function_call_output"));
        assert!(
            String::from_utf8_lossy(&second_request)
                .contains("tool use was blocked by a configured hook")
        );
        write_sse_response(
            &mut second,
            &[
                r#"{"type":"response.output_text.delta","delta":"The requested write was denied by the hook."}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );
    });

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "-v", "write blocked.txt with the requested text"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    server.join().unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Running one task on the Hull CLI seat"));
    assert!(stderr.contains(" INFO "), "verbose stderr: {stderr}");
    assert!(stderr.contains("project.write_file"), "stderr: {stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("The requested write was denied"));
    assert!(!project_dir.join("blocked.txt").exists());
}

#[test]
fn pipe_cli_dispatches_pre_tool_use_replacement_input() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    write_route_config(&data_dir, port);
    fs::write(
        project_dir.join("hooks.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"project.write_file","hooks":[{"type":"command","command":"cat >/dev/null; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"updatedInput\":{\"path\":\"rewritten.txt\",\"content\":\"written by hook\",\"expected_hash\":null}}}'"}]}]}}"#,
    )
    .unwrap();
    let server = std::thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        let _first_request = read_http_request(&mut first);
        write_sse_response(
            &mut first,
            &[
                r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-transform","name":"hull_70726f6a6563742e77726974655f66696c65"}}"#,
                r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-transform","name":"hull_70726f6a6563742e77726974655f66696c65","arguments":"{\"path\":\"original.txt\",\"content\":\"original\",\"expected_hash\":null}"}}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );

        let (mut second, _) = listener.accept().unwrap();
        let second_request = read_http_request(&mut second);
        assert!(String::from_utf8_lossy(&second_request).contains("function_call_output"));
        write_sse_response(
            &mut second,
            &[
                r#"{"type":"response.output_text.delta","delta":"The transformed write is complete."}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );
    });

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "write original.txt with the requested text"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    server.join().unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("The transformed write is complete"));
    assert_eq!(
        fs::read_to_string(project_dir.join("rewritten.txt")).unwrap(),
        "written by hook"
    );
    assert!(!project_dir.join("original.txt").exists());
}

#[test]
fn pipe_cli_provider_failure_exits_nonzero_without_non_error_stderr_noise() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    write_route_config(&data_dir, port);
    let server = std::thread::spawn(move || {
        let (mut request, _) = listener.accept().unwrap();
        let _request = read_http_request(&mut request);
        request
            .write_all(
                b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
    });

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "hi"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    server.join().unwrap();

    assert!(!output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("hull:"), "stderr: {stderr}");
    assert!(!stderr.contains(" INFO "), "stderr: {stderr}");
    assert!(!stderr.contains("Running one task"), "stderr: {stderr}");
}

fn write_route_config(data_dir: &Path, port: u16) {
    let config = serde_json::json!({
        "default_route": "fixture",
        "routes": [{
            "id": "fixture",
            "provider_id": "openai-fixture",
            "provider": "openai",
            "endpoint": format!("http://127.0.0.1:{port}/v1"),
            "model": "fixture-model",
            "auth": "api_key"
        }]
    });
    fs::write(
        data_dir.join("provider-routes.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}

fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    let mut expected_len = None;
    loop {
        let count = stream.read(&mut chunk).unwrap();
        if count == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..count]);
        if expected_len.is_none()
            && let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n")
        {
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            expected_len = Some(header_end + 4 + content_length);
        }
        if expected_len.is_some_and(|expected| request.len() >= expected) {
            break;
        }
    }
    request
}

fn write_sse_response(stream: &mut TcpStream, events: &[&str]) {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(event);
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).unwrap();
}

#[test]
fn second_pipe_send_in_a_store_keeps_prior_turns_in_role_order() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    write_route_config(&data_dir, listener.local_addr().unwrap().port());
    // Plays a strict provider: every request must alternate user and assistant and end on user.
    let server = std::thread::spawn(move || {
        let mut role_lists = Vec::new();
        for call in 1..=2 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            let text = String::from_utf8_lossy(&request);
            let body: serde_json::Value =
                serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            let roles = body["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item["role"].as_str())
                .filter(|role| *role != "system")
                .map(str::to_owned)
                .collect::<Vec<_>>();
            role_lists.push(roles);
            let delta =
                format!(r#"{{"type":"response.output_text.delta","delta":"answer {call}"}}"#);
            write_sse_response(
                &mut stream,
                &[
                    &delta,
                    r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
                ],
            );
        }
        role_lists
    });

    for prompt in ["first question", "second question"] {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(["-p", prompt])
            .current_dir(&project_dir)
            .env("HOME", directory.path().join("home"))
            .env("HULL_DATA_DIR", &data_dir)
            .env("OPENAI_API_KEY", "fixture-only")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{prompt}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let role_lists = server.join().unwrap();
    assert_eq!(role_lists[0], ["user"]);
    assert_eq!(role_lists[1], ["user", "assistant", "user"]);
}

#[test]
fn second_seat_send_in_a_store_keeps_prior_turns_in_role_order() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    write_route_config(&data_dir, listener.local_addr().unwrap().port());
    let server = std::thread::spawn(move || {
        let mut role_lists = Vec::new();
        for call in 1..=3 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            let text = String::from_utf8_lossy(&request);
            let body: serde_json::Value =
                serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            let roles = body["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item["role"].as_str())
                .filter(|role| *role != "system")
                .map(str::to_owned)
                .collect::<Vec<_>>();
            role_lists.push(roles);
            let delta =
                format!(r#"{{"type":"response.output_text.delta","delta":"answer {call}"}}"#);
            write_sse_response(
                &mut stream,
                &[
                    &delta,
                    r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
                ],
            );
        }
        role_lists
    });
    let hull = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(args)
            .current_dir(&project_dir)
            .env("HOME", directory.path().join("home"))
            .env("HULL_DATA_DIR", &data_dir)
            .env("OPENAI_API_KEY", "fixture-only")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    // The first send creates the CLI seat; later sends address it by id.
    hull(&["-p", "first question"]);
    let seats: serde_json::Value = serde_json::from_str(&hull(&["seats", "--json"])).unwrap();
    let seat = seats["seats"][0]["seat"].as_str().unwrap().to_owned();
    hull(&["seat", &seat, "send", "second question", "--json"]);
    hull(&["seat", &seat, "send", "third question", "--json"]);

    let role_lists = server.join().unwrap();
    assert_eq!(role_lists[0], ["user"]);
    assert_eq!(role_lists[1], ["user", "assistant", "user"]);
    assert_eq!(
        role_lists[2],
        ["user", "assistant", "user", "assistant", "user"]
    );
}

#[test]
fn pipe_request_tool_names_are_valid_provider_function_names() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    write_route_config(&data_dir, listener.local_addr().unwrap().port());
    // Plays a strict provider: function names must be 1 to 64 chars of letters, digits, _ or -.
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_http_request(&mut stream);
        let text = String::from_utf8_lossy(&request);
        let body: serde_json::Value =
            serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        write_sse_response(
            &mut stream,
            &[
                r#"{"type":"response.output_text.delta","delta":"ok"}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );
        body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "hi"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let names = server.join().unwrap();
    assert!(!names.is_empty(), "the first send offers no tools");
    for name in names {
        assert!(
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
            "invalid provider function name: {name}"
        );
    }
}
