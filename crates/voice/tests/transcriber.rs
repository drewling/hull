#![allow(dead_code, unused_imports)]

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


