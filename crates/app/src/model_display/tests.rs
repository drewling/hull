use super::name;

#[test]
fn model_names_preserve_version_and_family() {
    assert_eq!(name("gpt-6.1-terra"), "GPT-6.1 Terra");
    assert_eq!(name("claude-haiku-5-5"), "Claude Haiku 5.5");
}
