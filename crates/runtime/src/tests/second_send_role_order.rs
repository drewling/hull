use super::*;
use crate::{HostProviderRouteSettings, SeatMessageDelivery};
use hull_core::DeliveryPolicy;

/// Rejects any prompt a real provider would reject: after the system messages the roles must
/// alternate user, assistant, user, ... and end on a user message.
struct StrictRoleOrderProvider(Arc<AtomicUsize>);

fn role_order_is_valid(messages: &[Message]) -> bool {
    let mut expected = Role::User;
    for message in messages.iter().filter(|m| m.role() != Role::System) {
        if message.role() != expected {
            return false;
        }
        expected = if expected == Role::User {
            Role::Assistant
        } else {
            Role::User
        };
    }
    expected == Role::Assistant
}

impl Provider for StrictRoleOrderProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let valid = role_order_is_valid(request.messages());
        let call = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move {
            if !valid {
                return Err(ProviderError::InvalidRequest);
            }
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(format!("answer {call}"))),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn user_text(text: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text { text: text.into() }],
    )
}

#[tokio::test]
async fn second_seat_send_in_a_store_keeps_prior_turns_in_role_order() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StrictRoleOrderProvider(calls.clone())),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"second send route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Automatic,
            )
        })
        .await
        .unwrap();

    for (index, text) in ["first question", "second question"]
        .into_iter()
        .enumerate()
    {
        let delivery = runtime
            .deliver_seat_message_with_seat_model_selection(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                delivery: HeldDeliveryId::new(),
                project,
                seat,
                expected_generation: None,
                expected_control_revision: 1,
                message: user_text(text),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    attempt: AttemptId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    route: RouteId::from("scripted-route"),
                    route_source: source.clone(),
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap();
        assert!(
            matches!(delivery, SeatMessageDelivery::Submitted { .. }),
            "send {index} was not submitted"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            index + 1,
            "send {index} must reach the provider with a valid role order"
        );
    }
}

#[tokio::test]
async fn second_host_chat_send_keeps_prior_turns_in_role_order() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StrictRoleOrderProvider(calls.clone())),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    for (index, text) in ["first question", "second question"]
        .into_iter()
        .enumerate()
    {
        let submission = runtime
            .send_host_conversation_message(CommandId::new(), text.into(), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            submission.turn.state,
            crate::HostConversationTurnState::Completed,
            "send {index} failed: {:?}",
            submission.turn.failure
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
