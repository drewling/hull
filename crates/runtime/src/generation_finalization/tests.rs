use super::failure_detail;
use crate::RuntimeError;

fn detail(error: &RuntimeError) -> String {
    failure_detail(Some(error)).unwrap()
}

#[test]
fn failure_reasons_are_actionable_and_hide_hook_output_and_paths() {
    let hook = detail(&RuntimeError::HookFailed("token=fixture-secret".into()));
    assert!(hook.contains("hook failed") && !hook.contains("fixture-secret"));
    let write = detail(&RuntimeError::ArtifactWrite);
    assert!(write.contains("disk space"));
    assert!(detail(&RuntimeError::AttachmentUnavailable).contains("Attach it again"));
    let file = detail(&RuntimeError::UserFileRead(std::io::Error::other(
        "/Users/someone/private/notes.txt",
    )));
    assert!(!file.contains("/Users"));
    assert!(detail(&RuntimeError::EmptyResponse).contains("without an answer"));
}

#[test]
fn oversized_instruction_file_names_the_file_and_limit() {
    let detail = detail(&RuntimeError::PromptInstructionSourceTooLarge(
        "/project/AGENTS.md".into(),
    ));
    assert!(detail.contains("/project/AGENTS.md"));
    assert!(detail.contains("1 MiB"));
    assert!(detail.contains("Shorten"));
}
