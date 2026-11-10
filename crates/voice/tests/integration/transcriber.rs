use std::path::PathBuf;

use hull_core::{TranscribeError, VoiceUnavailable};
use hull_voice::ParakeetModelFiles;

#[test]
fn model_paths_debug_is_redacted() {
    let files = ParakeetModelFiles::new(
        "/private/model/encoder.onnx",
        "/private/model/decoder.onnx",
        "/private/model/joiner.onnx",
        "/private/model/tokens.txt",
    );
    let debug = format!("{files:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("/private/model"));
}

#[tokio::test]
async fn missing_models_fail_without_download_or_path_disclosure() {
    let root = PathBuf::from("target/hull-voice-test-missing-model-assets");
    let files = ParakeetModelFiles::new(
        root.join("encoder.onnx"),
        root.join("decoder.onnx"),
        root.join("joiner.onnx"),
        root.join("tokens.txt"),
    );
    let error = hull_voice::ParakeetTranscriber::load(files, 1)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TranscribeError::Unavailable(VoiceUnavailable::ModelMissing)
    );
    assert_eq!(format!("{error:?}"), "Unavailable(ModelMissing)");
}
