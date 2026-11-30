use hull_runtime::skills::discovery::GitHubSkillCandidate;

pub(super) fn valid_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn candidate_source_url(candidate: &GitHubSkillCandidate) -> Option<url::Url> {
    let path_parts = candidate.skill_path.split('/').collect::<Vec<_>>();
    if !safe_source_segment(&candidate.repository.owner)
        || !safe_source_segment(&candidate.repository.repo)
        || !valid_commit(&candidate.commit_sha)
        || candidate.skill_path.len() > 1024
        || path_parts.len() > 32
        || path_parts.iter().any(|part| !safe_source_segment(part))
    {
        return None;
    }
    let mut url = url::Url::parse("https://github.com/").ok()?;
    let mut segments = url.path_segments_mut().ok()?;
    segments
        .pop_if_empty()
        .push(&candidate.repository.owner)
        .push(&candidate.repository.repo)
        .push("tree")
        .push(&candidate.commit_sha);
    for part in path_parts {
        segments.push(part);
    }
    drop(segments);
    Some(url)
}

fn safe_source_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 1024
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains(':')
        && !segment
            .chars()
            .any(|character| !super::is_safe_display_character(character))
}
