use super::*;

#[test]
fn bounded_process_registration_rejects_unbounded_limits() {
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
        .is_err()
    );
}
