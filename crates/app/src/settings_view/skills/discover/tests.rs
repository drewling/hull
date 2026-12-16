use super::*;

#[test]
fn github_source_link_encodes_candidate_path_under_fixed_host() {
    let repository = GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    };
    let mut candidate = preview_candidate(repository);
    candidate.skill_path = "skills/skill name".to_owned();
    let Some(url) = super::source::candidate_source_url(&candidate) else {
        panic!("a validated candidate has a source URL");
    };
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("github.com"));
    assert_eq!(
        url.path(),
        format!(
            "/example-org/skills/tree/{}/skills/skill%20name",
            candidate.commit_sha
        )
    );
    candidate.skill_path = "skills/../private".to_owned();
    assert!(super::source::candidate_source_url(&candidate).is_none());
}

#[test]
fn destination_preview_strips_invisible_path_characters_from_root() {
    let invisible =
        "\u{200b}\u{200c}\u{200d}\u{2060}\u{2061}\u{2062}\u{2063}\u{2064}\u{2065}\u{feff}";
    let target = std::path::PathBuf::from(format!("/Skills{invisible}/Nested/skill"));

    assert_eq!(super::safe_path_text(&target), "/Skills/Nested/skill");
}

fn preview_candidate(repository: GitHubSkillRepositoryId) -> GitHubSkillCandidate {
    GitHubSkillCandidate {
        repository,
        commit_sha: "a".repeat(40),
        tree_sha: "b".repeat(40),
        directory_tree_sha: "c".repeat(40),
        skill_path: "example-skill".to_owned(),
        skill_blob_sha: "d".repeat(40),
        name: "example-skill".to_owned(),
        description: "A locally-previewed fixture candidate.".to_owned(),
        file_count: 1,
        total_bytes: 64,
    }
}
