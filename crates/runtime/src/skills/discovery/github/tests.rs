use super::super::GitHubSkillScanIssue;
use super::{
    PACKAGE_FILE_LIMIT, SKILL_FILE_BYTE_LIMIT, SOURCE_METADATA_BYTE_LIMIT,
    SOURCE_SKILL_ENTRY_LIMIT,
    client::{RequestFailure, TreeEntry, TreeResponse, validate_tree_response},
    scan::{package_files, parse_skill_metadata, source_skill_entries},
    validation::safe_git_path,
};

#[test]
fn skill_update_lists_both_sides_of_moves_and_mode_changes_from_the_pinned_trees() {
    use super::super::GitHubSkillFileChangeKind::{Added, Modified, Removed};
    let file = |path, mode| tree_entry(path, mode, "blob", Some(2));
    let installed = [
        file("old.md", "100644"),
        file("tool", "100644"),
        file("SKILL.md", "100644"),
    ];
    let latest = [
        file("demo/new.md", "100644"),
        file("demo/tool", "100755"),
        file("demo/SKILL.md", "100644"),
        file("other/old.md", "100644"),
    ];
    let changes = super::update::changed_files(&installed, &latest, "demo/");
    assert_eq!(
        changes.into_iter().collect::<Vec<_>>(),
        [("new.md", Added), ("old.md", Removed), ("tool", Modified)]
    );
}

#[test]
fn repository_paths_reject_traversal_controls_and_platform_separators() {
    assert!(safe_git_path("skills/demo/SKILL.md"));
    for path in [
        "",
        "/tmp/SKILL.md",
        "skills/../SKILL.md",
        "skills\\demo/SKILL.md",
        "skills/demo\u{200b}/SKILL.md",
        "skills/demo\u{202e}/SKILL.md",
        "skills/demo\u{feff}/SKILL.md",
    ] {
        assert!(!safe_git_path(path), "{path:?}");
    }
}

#[test]
fn package_tree_enforces_file_modes_and_aggregate_limits() {
    let skill_file = tree_entry("skills/demo/SKILL.md", "100644", "blob", Some(12));
    let entries = [
        skill_file.clone(),
        tree_entry("skills/demo/notes.md", "100644", "blob", Some(30)),
        tree_entry("skills/demo/assets", "040000", "tree", None),
    ];
    let summary = package_files(&entries, "skills/demo").unwrap();
    assert_eq!(summary.file_count, 2);
    assert_eq!(summary.total_bytes, 42);

    let symlink = tree_entry("skills/demo/link", "120000", "blob", Some(8));
    assert!(matches!(
        package_files(&[skill_file.clone(), symlink], "skills/demo"),
        Err(GitHubSkillScanIssue::UnsafePackage)
    ));
    let oversized = tree_entry(
        "skills/demo/large.bin",
        "100644",
        "blob",
        Some(SKILL_FILE_BYTE_LIMIT as u64 + 1),
    );
    assert!(matches!(
        package_files(&[skill_file.clone(), oversized], "skills/demo"),
        Err(GitHubSkillScanIssue::PackageLimitExceeded)
    ));
    let total_bytes_exceeded = (0..9)
        .map(|index| {
            tree_entry(
                &format!("skills/demo/file-{index}"),
                "100644",
                "blob",
                Some(SKILL_FILE_BYTE_LIMIT as u64),
            )
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        package_files(&total_bytes_exceeded, "skills/demo"),
        Err(GitHubSkillScanIssue::PackageLimitExceeded)
    ));
    let file_count_exceeded = (0..=PACKAGE_FILE_LIMIT)
        .map(|index| {
            tree_entry(
                &format!("skills/demo/file-{index}"),
                "100644",
                "blob",
                Some(1),
            )
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        package_files(&file_count_exceeded, "skills/demo"),
        Err(GitHubSkillScanIssue::PackageLimitExceeded)
    ));
}

#[test]
fn source_skill_entries_report_entry_and_metadata_limits_before_fetching() {
    let within_limit = (0..SOURCE_SKILL_ENTRY_LIMIT)
        .map(|index| {
            tree_entry(
                &format!("skills/skill-{index}/SKILL.md"),
                "100644",
                "blob",
                Some(1),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        source_skill_entries(&within_limit).unwrap().len(),
        SOURCE_SKILL_ENTRY_LIMIT
    );

    let too_many = (0..=SOURCE_SKILL_ENTRY_LIMIT)
        .map(|index| {
            tree_entry(
                &format!("skills/skill-{index}/SKILL.md"),
                "100644",
                "blob",
                Some(1),
            )
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        source_skill_entries(&too_many),
        Err(GitHubSkillScanIssue::SkillEntryLimitExceeded)
    ));

    let metadata_file_bytes = (SOURCE_METADATA_BYTE_LIMIT / 2) as u64;
    let metadata_too_large = vec![
        tree_entry(
            "skills/a/SKILL.md",
            "100644",
            "blob",
            Some(metadata_file_bytes),
        ),
        tree_entry(
            "skills/b/SKILL.md",
            "100644",
            "blob",
            Some(metadata_file_bytes),
        ),
        tree_entry("skills/c/SKILL.md", "100644", "blob", Some(1)),
    ];
    assert!(matches!(
        source_skill_entries(&metadata_too_large),
        Err(GitHubSkillScanIssue::MetadataLimitExceeded)
    ));
}

#[test]
fn git_tree_provenance_rejects_mismatches_invalid_shas_and_duplicate_paths() {
    let tree_sha = "a".repeat(40);
    let valid_tree = TreeResponse {
        sha: tree_sha.clone(),
        truncated: false,
        tree: vec![tree_entry(
            "skills/demo/SKILL.md",
            "100644",
            "blob",
            Some(1),
        )],
    };
    assert!(validate_tree_response(&valid_tree, &tree_sha).is_ok());
    assert!(matches!(
        validate_tree_response(&valid_tree, &"b".repeat(40)),
        Err(RequestFailure::InvalidResponse)
    ));

    let invalid_sha_tree = TreeResponse {
        sha: tree_sha.clone(),
        truncated: false,
        tree: vec![TreeEntry {
            path: "skills/demo/SKILL.md".into(),
            mode: "100644".into(),
            object_type: "blob".into(),
            sha: "not-a-git-sha".into(),
            size: Some(1),
        }],
    };
    assert!(matches!(
        validate_tree_response(&invalid_sha_tree, &tree_sha),
        Err(RequestFailure::InvalidResponse)
    ));

    let duplicate_paths = TreeResponse {
        sha: tree_sha.clone(),
        truncated: false,
        tree: vec![
            tree_entry("skills/demo/SKILL.md", "100644", "blob", Some(1)),
            tree_entry("skills/demo/SKILL.md", "100644", "blob", Some(1)),
        ],
    };
    assert!(matches!(
        validate_tree_response(&duplicate_paths, &tree_sha),
        Err(RequestFailure::InvalidResponse)
    ));
}

#[test]
fn remote_skill_metadata_requires_a_valid_definition() {
    let valid = b"---\nname: demo-skill\ndescription: A useful skill\n---\nbody";
    assert_eq!(
        parse_skill_metadata(valid).unwrap(),
        ("demo-skill".into(), "A useful skill".into())
    );
    assert!(parse_skill_metadata(b"name: missing frontmatter").is_err());
}

fn tree_entry(path: &str, mode: &str, object_type: &str, size: Option<u64>) -> TreeEntry {
    TreeEntry {
        path: path.into(),
        mode: mode.into(),
        object_type: object_type.into(),
        sha: "0".repeat(40),
        size,
    }
}
