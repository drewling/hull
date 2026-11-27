use super::{latest, name};

#[test]
fn model_names_preserve_version_and_family() {
    assert_eq!(name("gpt-6.1-terra"), "GPT-6.1 Terra");
    assert_eq!(name("claude-haiku-5-5"), "Claude Haiku 5.5");
}

#[test]
fn claude_catalog_ranks_the_release_before_its_snapshot_date() {
    let ids = [
        "claude-sonnet-4-20250514",
        "claude-sonnet-4-5",
        "claude-sonnet-4-5-20250929",
        "claude-opus-4-20250514",
    ];
    assert_eq!(
        latest(ids),
        vec!["claude-sonnet-4-5-20250929", "claude-opus-4-20250514"]
    );
}

#[test]
fn latest_versions_keep_distinct_families_and_unknown_models() {
    let ids = [
        "claude-3-5-haiku",
        "claude-haiku-5-5",
        "claude-sonnet-5-5",
        "gpt-6-terra",
        "gpt-6.1-terra",
        "custom",
    ];
    assert_eq!(
        latest(ids),
        vec![
            "claude-haiku-5-5",
            "claude-sonnet-5-5",
            "gpt-6.1-terra",
            "custom"
        ]
    );
}
