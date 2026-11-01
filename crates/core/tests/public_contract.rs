#![allow(dead_code, unused_imports)]
use hull_core::{
    AttemptRouteSnapshot,
    ContentHash, CostAmount, CurrencyCode, EffectId, Generation, McpCall,
    ProjectId, ProjectRelativePath, ProviderCallId,
    RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, TerminalReason,
    Timestamp, TokenUsage, ToolCall, ToolCallId, UsageRecord, UsageRoute,
    UsageStatus,
};
use serde_json::json;











#[test]
fn provider_call_id_rejects_empty_values_even_from_persisted_json() {
    assert!(ProviderCallId::new("").is_err());
    assert!(serde_json::from_str::<ProviderCallId>("\"\"").is_err());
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
fn mcp_call_is_serializable_request_data_with_effect_and_schema_revisions() {
    let scope = Scope::new(ProjectId::new(), None, None).unwrap();
    let context = RunContext::new(
        RunId::new(),
        TaskId::new(),
        scope,
        hull_core::OwnerFence::new(SeatId::new(), Generation::FIRST),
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
