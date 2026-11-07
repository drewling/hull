use hull_core::{
    Actor, AggregateId, AttemptRouteSnapshot, CheckpointInvalidationReason, ContentBlock,
    ContentHash, CostAmount, CurrencyCode, DomainEvent, EffectId, EventCursor, EventEnvelope,
    EventId, Generation, McpCall, Message, MessageId, ProjectId, ProjectRelativePath,
    ProviderCallId, QueueItemCloseReason, QueueItemId, Role, RunContext, RunId, Scope, SeatId,
    SliceId, SourceRevision, TaskContext, TaskId, TerminalReason, Timestamp, TokenUsage, ToolCall,
    ToolCallId, ToolOutcome, ToolResult, TranscriptRecord, UsageRecord, UsageRoute, UsageStatus,
};
use serde_json::json;

#[test]
fn opaque_ids_are_distinct_and_json_round_trip() {
    let project = ProjectId::new();
    let task = TaskId::new();
    let encoded = serde_json::to_string(&project).unwrap();
    let decoded: ProjectId = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, project);
    assert_ne!(project.as_uuid(), task.as_uuid());
    assert_ne!(project.to_string(), task.to_string());
}

#[test]
fn transcript_records_serialize_the_message_directly() {
    let record = TranscriptRecord {
        run: RunId::new(),
        sequence: 3,
        message: Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "answer".into(),
            }],
        ),
        committed_at: None,
    };

    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(
        value["message"],
        serde_json::to_value(&record.message).unwrap()
    );
    assert!(value.get("artifact").is_none());
    assert_eq!(
        serde_json::from_value::<TranscriptRecord>(value).unwrap(),
        record
    );

    let event = DomainEvent::TranscriptCommitted {
        run: record.run,
        message: record.message.clone(),
        sequence: record.sequence,
    };
    let event_value = serde_json::to_value(&event).unwrap();
    assert_eq!(
        event_value["data"]["message"],
        serde_json::to_value(&record.message).unwrap()
    );
    assert!(event_value["data"].get("artifact").is_none());
    assert_eq!(
        serde_json::from_value::<DomainEvent>(event_value).unwrap(),
        event
    );
}

#[test]
fn scope_rejects_slice_without_mission() {
    let project = ProjectId::new();
    let slice = SliceId::new();

    assert!(Scope::new(project, None, Some(slice)).is_err());

    let invalid_wire_scope = json!({
        "project": ProjectId::new(),
        "mission": null,
        "slice": SliceId::new(),
    });
    assert!(serde_json::from_value::<Scope>(invalid_wire_scope).is_err());
}

#[test]
fn a_project_only_task_is_valid() {
    let scope = Scope::new(ProjectId::new(), None, None).unwrap();
    let task = TaskContext::new(TaskId::new(), scope);

    assert!(task.scope().mission().is_none());
    assert!(task.scope().slice().is_none());
}

#[test]
fn messages_and_tool_results_preserve_call_and_effect_correlation() {
    let call_id = ToolCallId::new();
    let effect_id = EffectId::new();
    let call = ToolCall::new(call_id, "write_file", json!({"path":"notes.txt"})).unwrap();
    let result = ToolResult::new(
        call_id,
        Some(effect_id),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "written".into(),
            }],
        },
    );
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::ToolCall(call),
            ContentBlock::ToolResult(result),
        ],
    );
    let encoded = serde_json::to_string(&message).unwrap();
    let decoded: Message = serde_json::from_str(&encoded).unwrap();

    let ContentBlock::ToolCall(call) = &decoded.content()[0] else {
        panic!("first block should be a tool call");
    };
    let ContentBlock::ToolResult(result) = &decoded.content()[1] else {
        panic!("second block should be a tool result");
    };
    assert_eq!(call.id(), result.call_id());
    assert_eq!(result.effect_id(), Some(effect_id));
}

#[test]
fn provider_call_id_survives_committed_message_round_trip_without_uuid_rewriting() {
    let call_id = ToolCallId::new();
    let provider_call_id = ProviderCallId::new("call_abc/opaque:text").unwrap();
    let call = ToolCall::new(call_id, "write_file", json!({"path":"notes.txt"}))
        .unwrap()
        .with_provider_call_id(provider_call_id.clone());
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );

    let encoded = serde_json::to_string(&message).unwrap();
    let decoded: Message = serde_json::from_str(&encoded).unwrap();
    let ContentBlock::ToolCall(call) = &decoded.content()[0] else {
        panic!("committed assistant message should retain its tool call");
    };

    assert_eq!(call.id(), call_id);
    assert_eq!(call.provider_call_id(), Some(&provider_call_id));
    assert_eq!(provider_call_id.as_str(), "call_abc/opaque:text");
}

#[test]
fn provider_call_id_rejects_empty_values_even_from_persisted_json() {
    assert!(ProviderCallId::new("").is_err());
    assert!(serde_json::from_str::<ProviderCallId>("\"\"").is_err());
}

#[test]
fn tool_call_without_provider_id_remains_deserializable() {
    let call_id = ToolCallId::new();
    let wire = json!({
        "id": call_id,
        "name": "read_file",
        "arguments": {"path": "README.md"}
    });

    let call: ToolCall = serde_json::from_value(wire).unwrap();

    assert_eq!(call.id(), call_id);
    assert_eq!(call.provider_call_id(), None);
}

#[test]
fn tool_call_deserialization_rejects_a_whitespace_only_name() {
    let wire = json!({
        "id": ToolCallId::new(),
        "name": " \t\n ",
        "arguments": {}
    });

    assert!(serde_json::from_value::<ToolCall>(wire).is_err());
}

#[test]
fn source_paths_and_hashes_validate_on_construction_and_deserialization() {
    assert!(ProjectRelativePath::new("../outside.txt").is_err());
    assert!(ProjectRelativePath::new("/absolute.txt").is_err());
    assert!(ProjectRelativePath::new("src/lib.rs").is_ok());

    let invalid_path = serde_json::to_string("../outside.txt").unwrap();
    assert!(serde_json::from_str::<ProjectRelativePath>(&invalid_path).is_err());
    let invalid_hash = serde_json::to_string("not-a-sha256").unwrap();
    assert!(serde_json::from_str::<ContentHash>(&invalid_hash).is_err());
}

#[test]
fn content_hash_computes_canonical_sha256_for_schema_bytes() {
    let hash = ContentHash::sha256(b"abc");

    assert_eq!(
        hash.as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn counters_check_overflow_and_run_context_round_trips() {
    assert!(Generation::new(0).is_err());
    assert!(Generation::new(u64::MAX).unwrap().next().is_none());
    assert!(EventCursor::new(u64::MAX).next().is_none());

    let scope = Scope::new(ProjectId::new(), None, None).unwrap();
    let context = RunContext::new(
        RunId::new(),
        TaskId::new(),
        scope,
        SeatId::new(),
        vec![hull_core::SourceRevision::new(
            ProjectRelativePath::new("README.md").unwrap(),
            ContentHash::new("a".repeat(64)).unwrap(),
        )],
    );
    let encoded = serde_json::to_string(&context).unwrap();
    let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert!(value["owner"].is_string());
    let decoded: RunContext = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, context);
}

#[test]
fn event_envelope_round_trips_with_cursor_and_correlation() {
    let project = ProjectId::new();
    let envelope = EventEnvelope {
        id: EventId::new(),
        cursor: EventCursor::new(4),
        schema_version: 1,
        scope: Scope::new(project, None, None).unwrap().into(),
        aggregate: AggregateId::Project(project),
        aggregate_version: 1,
        correlation: hull_core::CommandId::new(),
        causation: None,
        actor: Actor::User,
        occurred_at: Timestamp::now(),
        event: DomainEvent::ProjectCreated {
            name: "Hull".into(),
            root: None,
        },
    };
    let encoded = serde_json::to_string(&envelope).unwrap();
    let decoded: EventEnvelope = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, envelope);
    assert_eq!(decoded.cursor.get(), 4);
}

#[test]
fn held_delivery_journal_tags_are_rejected() {
    let project = ProjectId::new();
    let events = [
        ("held_delivery_recorded", json!({"record":{}})),
        ("held_delivery_retired", json!({})),
        ("held_delivery_submitted", json!({})),
    ];

    let envelope = EventEnvelope {
        id: EventId::new(),
        cursor: EventCursor::new(5),
        schema_version: 1,
        scope: Scope::new(project, None, None).unwrap().into(),
        aggregate: AggregateId::Project(project),
        aggregate_version: 1,
        correlation: hull_core::CommandId::new(),
        causation: None,
        actor: Actor::User,
        occurred_at: Timestamp::now(),
        event: DomainEvent::ProjectCreated {
            name: "Hull".into(),
            root: None,
        },
    };

    for (expected_kind, event_data) in events {
        let mut encoded = serde_json::to_value(&envelope).unwrap();
        encoded["event"] = json!({"kind":expected_kind,"data":event_data});

        assert_eq!(encoded["event"]["kind"], expected_kind);
        assert!(serde_json::from_value::<EventEnvelope>(encoded).is_err());
    }

    let mut encoded = serde_json::to_value(&envelope).unwrap();
    encoded["aggregate"] =
        json!({"kind":"held_delivery","id":"00000000-0000-0000-0000-000000000001"});
    assert!(serde_json::from_value::<EventEnvelope>(encoded).is_err());
}

#[test]
fn checkpoint_invalidation_event_round_trips_without_artifact_details() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let event = EventEnvelope {
        id: EventId::new(),
        cursor: EventCursor::new(8),
        schema_version: 1,
        scope: hull_core::JournalScope::Project(Scope::new(project, None, None).unwrap()),
        aggregate: AggregateId::Seat(seat),
        aggregate_version: 3,
        correlation: hull_core::CommandId::new(),
        causation: None,
        actor: Actor::System,
        occurred_at: Timestamp::now(),
        event: DomainEvent::ContextCheckpointInvalidated {
            revision: 4,
            reason: CheckpointInvalidationReason::UnsafeArtifact,
        },
    };
    let encoded = serde_json::to_value(&event).unwrap();
    let decoded: EventEnvelope = serde_json::from_value(encoded.clone()).unwrap();

    assert_eq!(decoded, event);
    let value = encoded.to_string();
    assert!(!value.contains("path"));
    assert!(!value.contains("checkpoint_hash"));
    assert!(!value.contains("summary"));
}

#[test]
fn attempt_route_snapshot_pins_the_configuration_source_without_endpoint_or_secret() {
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new(".hull/routes.json").unwrap(),
        ContentHash::new("c".repeat(64)).unwrap(),
    );
    let snapshot = AttemptRouteSnapshot {
        provider: "provider-x".into(),
        route: "primary".into(),
        model: "model-y".into(),
        source_revision,
        credential_ref: Some("credential-ref".into()),
    };

    let encoded = serde_json::to_string(&snapshot).unwrap();
    let decoded: AttemptRouteSnapshot = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, snapshot);
    assert!(!encoded.contains("endpoint"));
    assert!(!encoded.contains("secret"));
}

#[test]
fn queue_lifecycle_events_round_trip_task_owner_and_lineage() {
    let task = TaskId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    let from_owner = SeatId::new();
    let to_owner = SeatId::new();

    let events = [
        DomainEvent::QueueItemCreated {
            task,
            item: source,
            owner: from_owner,
            predecessor: None,
        },
        DomainEvent::QueueItemClosed {
            task,
            item: source,
            reason: QueueItemCloseReason::HandedOff,
            successor: Some(successor),
        },
        DomainEvent::QueueItemHandedOff {
            task,
            source,
            successor,
            from_owner,
            to_owner,
            context: None,
        },
        DomainEvent::QueueItemCreated {
            task,
            item: successor,
            owner: to_owner,
            predecessor: Some(source),
        },
    ];

    for event in events {
        let encoded = serde_json::to_string(&event).unwrap();
        let decoded: DomainEvent = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, event);
    }
}

#[test]
fn mcp_call_is_serializable_request_data_with_effect_and_schema_revisions() {
    let scope = Scope::new(ProjectId::new(), None, None).unwrap();
    let context = RunContext::new(
        RunId::new(),
        TaskId::new(),
        scope,
        SeatId::new(),
        vec![],
    );
    let call_id = ToolCallId::new();
    let mcp_call = McpCall::new(
        context,
        EffectId::new(),
        ToolCall::new(call_id, "read_file", json!({"path":"README.md"})).unwrap(),
        ContentHash::new("a".repeat(64)).unwrap(),
        ContentHash::new("b".repeat(64)).unwrap(),
        Timestamp::now(),
    );
    let encoded = serde_json::to_string(&mcp_call).unwrap();
    let decoded: McpCall = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, mcp_call);
    assert_eq!(decoded.call.id(), call_id);
}

#[test]
fn usage_record_keeps_unknowns_explicit_and_costs_exact() {
    let project = ProjectId::new();
    let usage = UsageRecord {
        report_key: "provider-response-1".into(),
        run: RunId::new(),
        attempt: hull_core::AttemptId::new(),
        scope: Scope::new(project, None, None).unwrap(),
        seat: SeatId::new(),
        route: UsageRoute {
            provider: "provider-x".into(),
            model: "model-y".into(),
            price_catalog_revision: None,
        },
        tokens: Some(TokenUsage {
            input: 10,
            output: 3,
            cache_read: Some(2),
            cache_write: Some(0),
            cache_write_details: None,
        }),
        cost: Some(CostAmount {
            micros: 125_001,
            currency: CurrencyCode::new("USD").unwrap(),
        }),
        status: UsageStatus::ProviderReported,
        terminal_reason: TerminalReason::Completed,
    };
    let encoded = serde_json::to_string(&usage).unwrap();
    let decoded: UsageRecord = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, usage);
    assert_eq!(decoded.cost.unwrap().micros, 125_001);

    let legacy_tokens: TokenUsage = serde_json::from_value(serde_json::json!({
        "input": 10,
        "output": 3,
        "cache_read": 2,
        "cache_write": 0
    }))
    .unwrap();
    assert_eq!(legacy_tokens.cache_read, Some(2));
    assert_eq!(legacy_tokens.cache_write, Some(0));
    assert_eq!(legacy_tokens.cache_write_details, None);
    assert!(
        serde_json::to_value(legacy_tokens)
            .unwrap()
            .get("cache_write_details")
            .is_none()
    );

    let mut old_record = serde_json::to_value(&usage).unwrap();
    let old_tokens = old_record["tokens"].as_object_mut().unwrap();
    old_tokens.remove("cache_read");
    old_tokens.remove("cache_write");
    let decoded_old_record: UsageRecord = serde_json::from_value(old_record).unwrap();
    let old_tokens = decoded_old_record.tokens.unwrap();
    assert_eq!(old_tokens.cache_read, None);
    assert_eq!(old_tokens.cache_write, None);
}
