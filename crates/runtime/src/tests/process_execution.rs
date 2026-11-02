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
            },
        )
        .is_ok(),
        "the host-selected stdin limit is still bounded per registration"
    );
}
