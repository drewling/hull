use super::super::{GitHubSkillRepository, GitHubSkillRepositoryId};
use url::Url;

pub(super) fn valid_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn git_blob_sha(bytes: &[u8]) -> String {
    let header = format!("blob {}\0", bytes.len());
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(header.as_bytes());
    hasher.update(bytes);
    hasher
        .digest()
        .bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn safe_git_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.starts_with('/')
        && !path.contains('\\')
        && path.split('/').count() <= 32
        && path.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 255
                && part != "."
                && part != ".."
                && !part.contains(':')
                && !part.chars().any(unsafe_path_character)
        })
}

fn unsafe_path_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn repository_view(id: GitHubSkillRepositoryId) -> GitHubSkillRepository {
    GitHubSkillRepository {
        canonical_url: id.canonical_url(),
        id,
    }
}

pub(crate) fn source_view(id: GitHubSkillRepositoryId) -> GitHubSkillRepository {
    repository_view(id)
}

pub(crate) fn valid_repository_id(id: &GitHubSkillRepositoryId) -> bool {
    valid_owner(&id.owner) && valid_repo(&id.repo)
}

pub(crate) fn parse_repository_input(input: &str) -> Option<GitHubSkillRepositoryId> {
    if input.is_empty() || input.chars().any(unsafe_path_character) {
        return None;
    }
    let (owner, repo) = if input.starts_with("https://") {
        let url = Url::parse(input).ok()?;
        if url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path().contains('%')
        {
            return None;
        }
        let path = url.path().strip_prefix('/')?;
        let path = path.strip_suffix('/').unwrap_or(path);
        let (owner, repo) = path.split_once('/')?;
        if repo.contains('/') {
            return None;
        }
        (
            owner.to_owned(),
            repo.strip_suffix(".git").unwrap_or(repo).to_owned(),
        )
    } else {
        let (owner, repo) = input.split_once('/')?;
        if repo.contains('/') {
            return None;
        }
        (
            owner.to_owned(),
            repo.strip_suffix(".git").unwrap_or(repo).to_owned(),
        )
    };
    let id = GitHubSkillRepositoryId {
        owner: owner.to_ascii_lowercase(),
        repo: repo.to_ascii_lowercase(),
    };
    valid_repository_id(&id).then_some(id)
}

fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && owner
            .bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn valid_repo(repo: &str) -> bool {
    !repo.is_empty()
        && repo.len() <= 100
        && repo
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && repo
            .bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && repo
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !repo.contains("..")
}
