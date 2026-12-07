use super::{SkillDiagnosticKind, SkillLoadError};
use hull_core::ContentHash;
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

#[derive(Debug)]
pub(super) enum MetadataReadError {
    Io(std::io::Error),
    MissingFrontmatter,
    TooLarge,
    Invalid {
        name: Option<String>,
        line: Option<usize>,
    },
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Frontmatter {
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
    #[serde(rename = "disable-model-invocation")]
    pub(super) disable_model_invocation: bool,
}

pub(super) fn metadata_read_diagnostic(
    error: MetadataReadError,
    invalid_definition_names: &mut Vec<String>,
) -> (String, SkillDiagnosticKind) {
    let kind = match &error {
        MetadataReadError::Io(_) | MetadataReadError::TooLarge => {
            SkillDiagnosticKind::IncompleteDiscovery
        }
        MetadataReadError::MissingFrontmatter | MetadataReadError::Invalid { .. } => {
            SkillDiagnosticKind::Definition
        }
    };
    let message = match error {
        MetadataReadError::Io(error) => format!("skill metadata could not be read: {error}"),
        MetadataReadError::MissingFrontmatter => "skill must start with YAML frontmatter".into(),
        MetadataReadError::TooLarge => "skill file is larger than the project file limit".into(),
        MetadataReadError::Invalid { name, line } => {
            if let Some(name) = name {
                invalid_definition_names.push(name);
            }
            line.map_or_else(
                || "skill frontmatter is invalid YAML".into(),
                |line| format!("skill frontmatter is invalid YAML at line {line}"),
            )
        }
    };
    (message, kind)
}

pub(super) fn read_frontmatter(
    path: &Path,
) -> Result<(Frontmatter, ContentHash), MetadataReadError> {
    let content = read_bounded_text(path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => MetadataReadError::Invalid {
                name: None,
                line: None,
            },
            _ => MetadataReadError::Io(error),
        })?
        .ok_or(MetadataReadError::TooLarge)?;
    let Some((yaml, _body)) = split_frontmatter(&content) else {
        return Err(MetadataReadError::MissingFrontmatter);
    };
    let definition_hash = ContentHash::sha256(content.as_bytes());
    let frontmatter = parse_frontmatter(yaml).map_err(|error| match error {
        Some(error) => MetadataReadError::Invalid {
            name: plain_value(yaml, "name")
                .filter(|name| valid_name(name))
                .map(str::to_owned),
            line: error
                .location()
                .map(|location| location.line().saturating_add(1)),
        },
        None => MetadataReadError::Invalid {
            name: plain_value(yaml, "name")
                .filter(|name| valid_name(name))
                .map(str::to_owned),
            line: None,
        },
    })?;
    Ok((frontmatter, definition_hash))
}

fn plain_value<'a>(yaml: &'a str, key: &str) -> Option<&'a str> {
    yaml.lines().find_map(|line| {
        let (candidate, value) = line.split_once(':')?;
        let value = value.trim();
        let unquoted = ['"', '\'']
            .into_iter()
            .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote));
        (candidate == key).then(|| unquoted.unwrap_or(value))
    })
}

fn parse_frontmatter(yaml: &str) -> Result<Frontmatter, Option<serde_yaml_ng::Error>> {
    match serde_yaml_ng::from_str(yaml) {
        Ok(frontmatter) => Ok(frontmatter),
        // Claude Code reads unquoted values such as `description: Modes: (1) ...`, so do the same.
        Err(error) => quote_plain_description(yaml)
            .and_then(|yaml| serde_yaml_ng::from_str(&yaml).ok())
            .ok_or(Some(error)),
    }
}

fn quote_plain_description(yaml: &str) -> Option<String> {
    let mut quoted = String::new();
    let mut found = false;
    for line in yaml.split_inclusive('\n') {
        let (key, value) = line.split_once(':')?;
        if key == "description" {
            let value = value.trim_end_matches(['\r', '\n']).trim();
            if value.starts_with(['"', '\'', '[', '{']) {
                return None;
            }
            quoted.push_str(key);
            quoted.push_str(": ");
            quoted.push_str(&serde_json::to_string(value).ok()?);
            quoted.push('\n');
            found = true;
        } else {
            quoted.push_str(line);
        }
    }
    found.then_some(quoted)
}

pub(super) fn read_skill_body(
    path: &Path,
    skills_root: &Path,
    expected_name: &str,
) -> Result<String, SkillLoadError> {
    let canonical_root = fs::canonicalize(skills_root).map_err(SkillLoadError::Read)?;
    let skill_dir = path.parent().ok_or(SkillLoadError::Changed)?;
    let canonical_skill_dir = fs::canonicalize(skill_dir).map_err(SkillLoadError::Read)?;
    let canonical_source = fs::canonicalize(path).map_err(SkillLoadError::Read)?;
    if !canonical_skill_dir.starts_with(&canonical_root)
        || !canonical_source.starts_with(&canonical_skill_dir)
    {
        return Err(SkillLoadError::Changed);
    }
    let metadata = fs::metadata(&canonical_source).map_err(SkillLoadError::Read)?;
    if !metadata.is_file() {
        return Err(SkillLoadError::Changed);
    }
    let content = read_bounded_text(&canonical_source)
        .map_err(SkillLoadError::Read)?
        .ok_or(SkillLoadError::Changed)?;
    parse_skill_body(&content, expected_name).map(str::to_owned)
}

pub(super) fn parse_skill_body<'a>(
    content: &'a str,
    expected_name: &str,
) -> Result<&'a str, SkillLoadError> {
    let (frontmatter, body) = split_frontmatter(content).ok_or(SkillLoadError::Changed)?;
    let metadata = parse_frontmatter(frontmatter).map_err(|_| SkillLoadError::Changed)?;
    if metadata.name.as_deref() != Some(expected_name)
        || metadata.description.as_deref().is_none_or(str::is_empty)
    {
        return Err(SkillLoadError::Changed);
    }
    Ok(body)
}

fn read_bounded_text(path: &Path) -> std::io::Result<Option<String>> {
    let max_bytes = crate::MAX_PROJECT_FILE_BYTES as u64;
    let file = File::open(path)?;
    let mut content = String::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_string(&mut content)?;
    if content.len() as u64 > max_bytes {
        Ok(None)
    } else {
        Ok(Some(content))
    }
}

fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
    let first_line_end = content.find('\n')? + 1;
    if content[..first_line_end].trim_end_matches(['\r', '\n']) != "---" {
        return None;
    }
    let rest = &content[first_line_end..];
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let next_offset = offset + line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some((&rest[..offset], &rest[next_offset..]));
        }
        offset = next_offset;
    }
    if rest[offset..].trim_end_matches(['\r', '\n']) == "---" {
        return Some((&rest[..offset], ""));
    }
    None
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

#[cfg(test)]
mod tests {
    #[test]
    fn unquoted_colon_in_description_still_loads() {
        let directory = tempfile::TempDir::new().unwrap();
        let path = directory.path().join("SKILL.md");
        std::fs::write(
            &path,
            "---\nname: rory\ndescription: Four modes: (1) reframe \"this\"\n---\nbody",
        )
        .unwrap();
        let (frontmatter, _) = super::read_frontmatter(&path).unwrap();
        assert_eq!(frontmatter.name.as_deref(), Some("rory"));
        assert_eq!(
            frontmatter.description.as_deref(),
            Some("Four modes: (1) reframe \"this\"")
        );
        assert_eq!(
            super::parse_skill_body(
                "---\nname: rory\ndescription: Four modes: (1) reframe \"this\"\n---\nbody",
                "rory"
            )
            .unwrap(),
            "body"
        );
    }

    #[test]
    fn fallback_keeps_other_frontmatter_fields_typed() {
        let metadata = super::parse_frontmatter(
            "name: rory\ndescription: Four modes: (1) reframe\ndisable-model-invocation: true # opt out",
        )
        .unwrap();
        assert!(metadata.disable_model_invocation);
        assert!(super::parse_frontmatter(
            "name: rory\ndescription: Four modes: (1) reframe\ndisable-model-invocation: not-a-bool"
        )
        .is_err());
    }
}
