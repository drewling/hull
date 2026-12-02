use super::*;
use hull_runtime::{HostProviderConfigError, auth::AuthProvider};
use std::{
    io,
    sync::{Arc, Mutex},
};
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl<'a> MakeWriter<'a> for CapturedLog {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("log capture lock poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[gpui::test]
async fn displayed_retry_does_not_follow_equal_failure_or_reactivated_seat(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{Entity, IntoElement, ParentElement as _, Render, Styled as _, div, prelude::*};
    use hull_runtime::Runtime;

    cx.executor().allow_parking();
    struct Harness {
        view: Entity<super::super::SeatView>,
        opened: bool,
    }
    impl Render for Harness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_action(
                    cx.listener(|this, _: &super::super::OpenProviderSettings, _, cx| {
                        this.opened = true;
                        cx.notify();
                    }),
                )
                .child(self.view.clone())
        }
    }

    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "scratch",
        root.path().to_owned(),
    )
    .host_data();
    let target = super::super::SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = cx.add_window_view(|window, cx| Harness {
        view: super::super::SeatView::new(data.clone(), target, None, window, cx).unwrap(),
        opened: false,
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None)) && view.transcript.read(cx).is_empty_hull_chat()
        })
        .await;
    let feedback = Feedback {
        message: "Connect a provider.".into(),
        action_label: "Connect".into(),
        actions: vec![Action::OpenProviders],
        blocks_send: true,
    };
    let (second, presentation) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.model_picker = None;
            view.provider_recovery = Some(feedback.clone());
            view.provider_toast = Some((feedback.clone(), false));
            let first = view.provider_recovery_id.clone();
            let presentation = view.provider_toast_failure_id.clone();
            presentation.replace(first.clone());
            view.provider_recovery_id = std::rc::Rc::new(());
            view.sync_provider_recovery_toast(window, cx);
            let second = view.provider_recovery_id.clone();
            assert!(std::rc::Rc::ptr_eq(&presentation.borrow(), &second));
            view.retry_displayed_provider_recovery((target, &data, &first), &feedback, window, cx);
            (second, presentation)
        })
    });
    window.update(|_, cx| {
        assert!(
            !harness.read(cx).opened,
            "old failure Retry must not open settings"
        )
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let stale = view.provider_recovery_id.clone();
            assert!(view.expired_provider_recovery(window, cx).is_some());
            view.provider_recovery_id = std::rc::Rc::new(());
            let composer = view.composer.clone();
            view.on_composer_event(
                &composer,
                &crate::composer_pill::ComposerEvent::RecoveryAction(0, stale),
                window,
                cx,
            );
            view.provider_recovery_id = second.clone();
        });
        assert!(
            !harness.read(cx).opened,
            "stale inline recovery must not open settings"
        );
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let composer = view.read(cx).composer.clone();
        let focus = composer.read(cx).focus.recovery_actions[0].clone();
        focus.focus(window, cx);
        view.update(cx, |view, cx| {
            view.provider_recovery_id = std::rc::Rc::new(());
            cx.notify();
        });
    });
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert!(
            !harness.read(cx).opened,
            "stale keyboard recovery must not open settings"
        );
        view.update(cx, |view, _| view.provider_recovery_id = second.clone());
        presentation.replace(second.clone());
    });
    let position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Connect") && item.visible())
            .expect("inline provider recovery")
            .bounds()
            .center()
    });
    window.simulate_mouse_down(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.provider_recovery_id = std::rc::Rc::new(());
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_mouse_up(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window.update(|_, cx| {
        assert!(
            !harness.read(cx).opened,
            "release from an old failure must not activate the new one"
        );
        view.update(cx, |view, _| view.provider_recovery_id = second.clone());
        presentation.replace(second.clone());
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_active(false, cx);
            view.set_active(true, cx);
            view.sync_provider_recovery_toast(window, cx);
            assert!(std::rc::Rc::ptr_eq(&presentation.borrow(), &second));
            view.retry_displayed_provider_recovery((target, &data, &second), &feedback, window, cx);
        });
    });
    window.update(|_, cx| {
        assert!(
            !harness.read(cx).opened,
            "retired toast Retry must not open settings"
        )
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let current = view.provider_recovery_id.clone();
            view.retry_displayed_provider_recovery(
                (target, &data, &current),
                &feedback,
                window,
                cx,
            );
        });
    });
    window.update(|_, cx| {
        assert!(
            harness.read(cx).opened,
            "current Retry still opens settings"
        )
    });
}

#[test]
fn recovery_failure_log_correlates_safe_class_without_source_text() {
    let writer = CapturedLog::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_writer(writer.clone())
        .finish();
    let request_id = CommandId::new();
    let error = ProviderConnectionError::Configuration(HostProviderConfigError::Read(
        io::Error::other("provider-secret-sentinel"),
    ));

    tracing::subscriber::with_default(subscriber, || {
        report_operation_failure(request_id, "refresh", &error);
    });

    let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains(&request_id.to_string()));
    assert!(output.contains("action=\"refresh\""));
    assert!(output.contains("failure_class=\"configuration\""));
    assert!(!output.contains("provider-secret-sentinel"));
}

fn option(route: &str, provider_name: &'static str) -> ProviderConnectionOption {
    ProviderConnectionOption {
        route_id: RouteId::from(route),
        provider: AuthProvider::OpenAi,
        provider_name,
        selected: false,
    }
}

#[test]
fn no_route_with_profiles_offers_one_connect_action_to_settings() {
    let options = vec![
        option("openai_siwc", "OpenAI"),
        option("anthropic_subscription_oauth", "Anthropic"),
    ];
    let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &options, false)
        .expect("missing route has recovery guidance");

    assert_eq!(feedback.message, "Connect a provider to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::ConnectNoRoute]);
    assert!(feedback.blocks_send);
}

#[test]
fn no_route_without_profiles_still_offers_connect_to_settings() {
    let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &[], false)
        .expect("missing route has recovery guidance");

    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::ConnectNoRoute]);
    assert!(feedback.blocks_send);
}

#[test]
fn missing_credentials_with_profile_offers_connect_to_settings() {
    let options = vec![
        option("openai_siwc", "OpenAI"),
        option("anthropic_subscription_oauth", "Anthropic"),
    ];
    let feedback = from_status(
        &ProviderRecoveryStatus::CredentialsMissing {
            route_id: RouteId::from("anthropic_subscription_oauth"),
            provider: AuthProvider::Anthropic,
            provider_name: "Anthropic",
        },
        &options,
        false,
    )
    .expect("missing credentials have recovery guidance");

    assert_eq!(feedback.message, "Connect Anthropic to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenProviders]);
    assert!(feedback.blocks_send);
}

#[test]
fn missing_credentials_for_removed_profile_offers_settings_refresh() {
    let feedback = from_status(
        &ProviderRecoveryStatus::CredentialsMissing {
            route_id: RouteId::from("anthropic_subscription_oauth"),
            provider: AuthProvider::Anthropic,
            provider_name: "Anthropic",
        },
        &[],
        false,
    )
    .expect("stale route needs a refresh path");

    assert_eq!(feedback.message, "Anthropic profile is unavailable.");
    assert_eq!(feedback.action_label, "Refresh settings");
    assert_eq!(feedback.actions, vec![Action::Refresh]);
    assert!(feedback.blocks_send);
}

#[test]
fn configured_credentials_do_not_claim_live_provider_availability() {
    assert!(
        from_status(
            &ProviderRecoveryStatus::Configured {
                route_id: RouteId::from("openai_siwc"),
                provider_name: "OpenAI",
                has_credential_metadata: true,
            },
            &[],
            false,
        )
        .is_none()
    );
}

#[test]
fn configured_route_without_hull_credential_metadata_is_not_assumed_blocked() {
    assert!(
        from_status(
            &ProviderRecoveryStatus::Configured {
                route_id: RouteId::from("custom_api_key_route"),
                provider_name: "Custom provider",
                has_credential_metadata: false,
            },
            &[],
            false,
        )
        .is_none()
    );
}

#[test]
fn unavailable_route_with_profiles_offers_connect_to_settings() {
    let options = vec![option("anthropic_subscription_oauth", "Anthropic")];
    let feedback = from_status(
        &ProviderRecoveryStatus::Unavailable {
            reason: "The selected model is unavailable. Refresh provider settings and try again.",
        },
        &options,
        false,
    )
    .expect("unavailable route has recovery guidance");

    assert_eq!(feedback.message, "Selected model unavailable.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenProviders]);
    assert!(feedback.blocks_send);
}

#[test]
fn unavailable_model_without_profiles_keeps_refresh_action() {
    let feedback = from_status(
        &ProviderRecoveryStatus::Unavailable {
            reason: "The selected model is unavailable. Refresh provider settings and try again.",
        },
        &[],
        false,
    )
    .expect("unavailable model needs recovery");
    assert_eq!(feedback.message, "Selected model unavailable.");
    assert_eq!(feedback.action_label, "Refresh settings");
    assert_eq!(feedback.actions, vec![Action::Refresh]);
    assert!(feedback.blocks_send);
}

#[test]
fn unavailable_route_with_options_error_offers_refresh() {
    let feedback = from_status(
        &ProviderRecoveryStatus::Unavailable {
            reason: "The selected model is unavailable.",
        },
        &[],
        true,
    )
    .expect("unavailable route has recovery guidance");

    assert_eq!(feedback.message, "Couldn’t read provider settings.");
    assert_eq!(feedback.action_label, "Refresh settings");
    assert_eq!(feedback.actions, vec![Action::Refresh]);
    assert!(feedback.blocks_send);
}

#[test]
fn failed_provider_check_offers_recheck_and_blocks_send() {
    for status in [
        ProviderRecoveryStatus::NoRoute,
        ProviderRecoveryStatus::Unavailable {
            reason: PROVIDER_CHECK_FAILED_MESSAGE,
        },
    ] {
        let feedback =
            from_status(&status, &[], true).expect("failed provider checks need recovery guidance");

        assert_eq!(feedback.message, "Couldn’t check providers.");
        assert_eq!(feedback.action_label, "Try again");
        assert_eq!(feedback.actions, vec![Action::Recheck]);
        assert!(feedback.blocks_send);
    }
}
