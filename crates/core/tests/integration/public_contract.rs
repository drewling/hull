use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath,
    ProviderCallId, Role, RunId, ToolCall, ToolCallId, ToolOutcome, ToolResult, TranscriptRecord,
};
use serde_json::json;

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
}

#[test]
fn messages_and_tool_results_preserve_call_correlation() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "write_file", json!({"path":"notes.txt"})).unwrap();
    let result = ToolResult::new(
        call_id,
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
fn uncommitted_artifact_refs_decode_and_keep_their_original_json_shape() {
    let artifact: ArtifactRef = serde_json::from_value(json!({
        "path": "outputs/uncommitted.json",
        "content_hash": ContentHash::sha256(b"uncommitted artifact"),
        "media_type": "application/json"
    }))
    .unwrap();

    assert_eq!(artifact.path.as_str(), "outputs/uncommitted.json");
    assert_eq!(
        artifact.content_hash,
        ContentHash::sha256(b"uncommitted artifact")
    );
    assert_eq!(artifact.integrity_commitment, None);
    let expected = format!(
        r#"{{"path":"outputs/uncommitted.json","content_hash":"{}","media_type":"application/json"}}"#,
        ContentHash::sha256(b"uncommitted artifact")
    );
    assert_eq!(serde_json::to_string(&artifact).unwrap(), expected);
}

#[test]
fn missing_integrity_commitment_uses_a_snake_case_json_token() {
    let serialized = serde_json::to_string(
        &hull_core::WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment,
    )
    .unwrap();

    assert_eq!(serialized, "\"missing_integrity_commitment\"");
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
fn timestamp_storage_order_matches_time_and_rejects_negative_years() {
    let times = [
        "0000-01-01T00:00:00Z",
        "1969-12-31T23:59:59.5Z",
        "1970-01-01T00:00:00Z",
        "1970-01-01T00:00:00.1Z",
        "9999-12-30T22:00:00.999999999Z",
    ];
    let timestamps: Vec<hull_core::Timestamp> = times
        .iter()
        .map(|text| serde_json::from_value(json!(text)).unwrap())
        .collect();
    for pair in timestamps.windows(2) {
        assert!(pair[0] < pair[1]);
        assert!(pair[0].to_string() < pair[1].to_string());
        assert!(
            serde_json::to_string(&pair[0]).unwrap() < serde_json::to_string(&pair[1]).unwrap()
        );
    }
    let negative = "-000001-01-01T00:00:00Z";
    assert!(hull_core::Timestamp::from_utc(negative.parse().unwrap()).is_none());
    assert!(serde_json::from_value::<hull_core::Timestamp>(json!(negative)).is_err());
    assert!(hull_core::Timestamp::from_utc(jiff::Timestamp::MAX).is_some());
}
