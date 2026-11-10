use hull_voice::{ParakeetTranscriber, VoiceError};

#[tokio::test]
async fn missing_model_fails_without_download() {
    let root = tempfile::tempdir().expect("scratch root");
    let result = ParakeetTranscriber::load(root.path()).await;
    assert!(matches!(result, Err(VoiceError::ModelMissing)));
}
