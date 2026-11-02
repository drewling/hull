use super::*;

#[test]
fn bounded_process_registration_accepts_explicit_long_timeouts() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            Vec::new(),
            ProcessLimits {
                timeout: std::time::Duration::from_secs(31),
                max_input_bytes: 128,
                max_output_bytes: 256,
                max_fixed_args_bytes: 64 * 1024,
                max_fixed_args_count: 64,
            },
        )
        .is_ok(),
        "the per-registration timeout is itself the enforced bound"
    );
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            Vec::new(),
            ProcessLimits {
                timeout: std::time::Duration::MAX,
                max_input_bytes: 128,
                max_output_bytes: 256,
                max_fixed_args_bytes: 64 * 1024,
                max_fixed_args_count: 64,
            },
        )
        .is_err(),
        "timeouts outside the supported timer range are rejected"
    );
}

#[test]
fn bounded_process_registration_accepts_input_bound_above_64_kib() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            Vec::new(),
            ProcessLimits {
                timeout: std::time::Duration::from_secs(1),
                max_input_bytes: 64 * 1024 + 1,
                max_output_bytes: 256,
                max_fixed_args_bytes: 64 * 1024,
                max_fixed_args_count: 64,
            },
        )
        .is_ok(),
        "the host-selected stdin limit is still bounded per registration"
    );
}

#[test]
fn bounded_process_registration_enforces_host_selected_fixed_argument_limits() {
    let root = tempfile::tempdir().unwrap();
    let limits = ProcessLimits {
        timeout: std::time::Duration::from_secs(1),
        max_input_bytes: 128,
        max_output_bytes: 256,
        max_fixed_args_bytes: 5,
        max_fixed_args_count: 1,
    };

    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            vec!["12345".into()],
            limits,
        )
        .is_ok()
    );
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            vec!["123456".into()],
            limits,
        )
        .is_err(),
        "exceeding the configured byte budget is visible at registration"
    );
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            vec![String::new(), String::new()],
            limits,
        )
        .is_err(),
        "empty arguments still count toward the configured count limit"
    );
}
