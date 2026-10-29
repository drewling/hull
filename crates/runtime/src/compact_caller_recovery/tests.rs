//! Recovery rejects artifacts that do not prove the indexed exact request.

use super::{SavedRequest, decode_request, request_path};
use crate::CompactContextInput;
use hull_core::{ArtifactRef, CommandId, ContentHash, Generation, OwnerFence, ProjectId, SeatId};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::ManualCompactCallerRequest;
use tokio_util::sync::CancellationToken;

fn fixture() -> (CompactContextInput, Vec<u8>, ManualCompactCallerRequest) {
    let seat = SeatId::new();
    let input = CompactContextInput {
        command_id: CommandId::new(),
        project: ProjectId::new(),
        seat,
        owner: OwnerFence::new(seat, Generation::new(1).unwrap()),
        route: RouteId::from("original-route"),
        what_to_keep: Some("Keep the user's exact guidance.".to_owned()),
        effort: Some(ProviderEffort::Low),
        max_output_tokens: Some(512),
        cancellation: CancellationToken::new(),
    };
    let bytes = serde_json::to_vec(&SavedRequest::from_input(&input)).unwrap();
    let hash = ContentHash::sha256(&bytes);
    let binding = ManualCompactCallerRequest {
        command_id: input.command_id,
        project: input.project,
        seat,
        request_fingerprint: hash.clone(),
        artifact: ArtifactRef {
            path: request_path(input.project, seat, input.command_id, &hash).unwrap(),
            content_hash: hash,
            media_type: Some("application/json".to_owned()),
        },
    };
    (input, bytes, binding)
}

#[test]
fn recovery_preserves_original_payload_and_owner_and_rejects_changed_bytes() {
    let root = tempfile::tempdir().unwrap();
    let (input, bytes, binding) = fixture();
    crate::write_private_artifact_beneath(root.path(), &binding.artifact.path, &bytes).unwrap();
    let recovered = decode_request(root.path(), binding.clone(), CancellationToken::new()).unwrap();
    assert_eq!(recovered.command_id, input.command_id);
    assert_eq!(recovered.project, input.project);
    assert_eq!(recovered.seat, input.seat);
    assert_eq!(recovered.owner, input.owner);
    assert_eq!(recovered.route, input.route);
    assert_eq!(recovered.what_to_keep, input.what_to_keep);
    assert_eq!(recovered.effort, input.effort);
    assert_eq!(recovered.max_output_tokens, input.max_output_tokens);
    std::fs::write(root.path().join(binding.artifact.path.as_str()), b"changed").unwrap();
    assert!(decode_request(root.path(), binding, CancellationToken::new()).is_err());
}

#[test]
fn recovery_rejects_missing_and_cross_scope_request_bindings() {
    let root = tempfile::tempdir().unwrap();
    let (_, bytes, binding) = fixture();
    assert!(decode_request(root.path(), binding.clone(), CancellationToken::new()).is_err());
    crate::write_private_artifact_beneath(root.path(), &binding.artifact.path, &bytes).unwrap();
    let mut foreign = binding.clone();
    foreign.project = ProjectId::new();
    assert!(decode_request(root.path(), foreign, CancellationToken::new()).is_err());
    let mut foreign = binding;
    foreign.seat = SeatId::new();
    assert!(decode_request(root.path(), foreign, CancellationToken::new()).is_err());
}
