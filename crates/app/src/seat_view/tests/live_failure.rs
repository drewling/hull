#[test]
fn failure_notices_preserve_recovery_guidance_and_safe_provider_details() {
    use super::super::presentation::turn_failure_message;
    use hull_runtime::{ProviderError, RuntimeError};

    assert_eq!(
        turn_failure_message(&Ok(Err(RuntimeError::AttachmentUnavailable))).as_deref(),
        Some("File unavailable. Attach it again.")
    );
    assert_eq!(
        turn_failure_message(&Ok(Err(RuntimeError::PromptInstructionSourceTooLarge(
            "/a/very/long/project/path/AGENTS.md".into(),
        ))))
        .as_deref(),
        Some("AGENTS.md is over 1 MiB. Shorten it.")
    );
    let notice = turn_failure_message(&Ok(Err(RuntimeError::ProjectRootChanged)));
    assert_eq!(
        notice.as_deref(),
        Some("Project folder changed or is unavailable. Reopen it before trying again.")
    );
    let notice = turn_failure_message(&Ok(Err(RuntimeError::SystemInstructionsExceedLimit {
        files: "/project/AGENTS.md".into(),
    })));
    assert!(notice.is_some_and(|notice| notice.contains("Shorten /project/AGENTS.md")));

    for error in [
        ProviderError::RateLimited { retry_after: None },
        ProviderError::InvalidRequest,
        ProviderError::ContextWindowExceeded,
        ProviderError::UnsupportedCapability,
    ] {
        let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(error))))
            .expect("provider error notice");
        assert!(!notice.contains("Check the transcript before sending again."));
    }

    for error in [
        RuntimeError::ProviderConfigurationUnavailable,
        RuntimeError::SeatModelRouteUnavailable,
        RuntimeError::UnknownRoute,
        RuntimeError::InvalidRouteSet,
    ] {
        let expected_error = error.to_string();
        let notice = turn_failure_message(&Ok(Err(error))).expect("pre-dispatch error notice");
        assert!(notice.contains(&expected_error));
        assert!(notice.contains("Settings"));
        assert!(!notice.contains("Check the transcript before sending again."));
    }

    let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(
        ProviderError::StreamEnded {
            after_activity: true,
        },
    ))))
    .expect("provider error notice");
    assert_eq!(
        notice,
        "Provider error: The provider connection ended before the response was complete. Check the transcript, then send a message here to continue."
    );

    let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(ProviderError::Transient))))
        .expect("provider error notice");
    assert!(notice.contains("could not complete the request"));
    assert!(!notice.contains("stream ended"));

    let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(
        ProviderError::HttpResponse {
            status: 503,
            message: Some("provider maintenance".to_owned()),
            source: Box::new(ProviderError::Transient),
        },
    ))))
    .expect("provider error notice");
    assert_eq!(
        notice,
        "Provider error: The provider returned HTTP 503: provider maintenance. Check the transcript before sending again."
    );

    let notice = turn_failure_message(&Ok(Err(RuntimeError::ProviderRoutePreflight(
        ProviderError::Authentication,
    ))))
    .expect("preflight error notice");
    assert!(notice.starts_with("Provider error: "));
    assert_eq!(notice.to_ascii_lowercase().matches("settings").count(), 1);
    assert!(!notice.contains("Check the transcript before sending again."));
}

#[test]
fn only_failures_that_continuing_can_pass_are_left_to_the_chat() {
    use super::super::presentation::continues_in_chat;
    use hull_runtime::{ProviderError, RuntimeError};

    for (error, expected) in [
        (ProviderError::Transient, true),
        (ProviderError::Protocol, true),
        (ProviderError::Authentication, false),
        (ProviderError::ContextWindowExceeded, false),
    ] {
        assert_eq!(
            continues_in_chat(&Ok(Err(RuntimeError::Provider(error)))),
            expected
        );
    }
}
