//! What Claude Code's instruction files add beyond one file per folder: `@path` imports and
//! `.claude/rules/`.

use crate::{commands::is_file_mention_start, skills::split_frontmatter};
use markdown::mdast::Node;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Claude Code's limit on an import importing another.
pub(super) const MAX_IMPORT_DEPTH: usize = 4;

/// The paths `text` imports with `@path`, resolved against `base`, its file's folder. Code spans,
/// code blocks and HTML comments do not import, and `\ ` is a space inside a path.
pub(super) fn imports(text: &str, base: &Path) -> Vec<PathBuf> {
    let Ok(tree) = markdown::to_mdast(text, &markdown::ParseOptions::default()) else {
        return Vec::new();
    };
    let mut literal = Vec::new();
    let mut nodes = vec![&tree];
    while let Some(node) = nodes.pop() {
        if matches!(node, Node::Code(_) | Node::InlineCode(_) | Node::Html(_))
            && let Some(position) = node.position()
        {
            literal.push(position.start.offset..position.end.offset);
        }
        nodes.extend(node.children().into_iter().flatten());
    }
    text.match_indices('@')
        .filter(|(at, _)| {
            is_file_mention_start(text, *at) && !literal.iter().any(|range| range.contains(at))
        })
        .filter_map(|(at, _)| {
            let mut path = String::new();
            let mut characters = text[at + 1..].chars().peekable();
            while let Some(character) = characters.next() {
                if character == '\\' && characters.peek() == Some(&' ') {
                    path.extend(characters.next());
                } else if character.is_whitespace() {
                    break;
                } else {
                    path.push(character);
                }
            }
            let path = path.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
            if path.is_empty() || path.starts_with('"') {
                return None;
            }
            match path.strip_prefix("~/") {
                Some(rest) => std::env::home_dir().map(|home| home.join(rest)),
                None => Some(base.join(path)),
            }
        })
        .collect()
}

/// The Markdown files under `directory/.claude/rules`, in name order. A linked folder that leads
/// outside `root` is listed, not walked, so the caller says it was left out.
pub(super) fn rule_files(directory: &Path, root: &Path) -> Vec<PathBuf> {
    fn walk(path: PathBuf, root: &Path, seen: &mut HashSet<PathBuf>, files: &mut Vec<PathBuf>) {
        let Ok(canonical) = std::fs::canonicalize(&path) else {
            return;
        };
        if !canonical.is_dir() {
            if path.extension().is_some_and(|extension| extension == "md") && canonical.is_file() {
                files.push(path);
            }
        } else if !canonical.starts_with(root) {
            files.push(path);
        } else if seen.insert(canonical) {
            let mut entries: Vec<_> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .collect();
            entries.sort();
            for entry in entries {
                walk(entry, root, seen, files);
            }
        }
    }
    let mut files = Vec::new();
    let rules = directory.join(".claude/rules");
    walk(rules, root, &mut HashSet::new(), &mut files);
    files
}

/// A rule without its frontmatter. Hull loads a path-scoped rule up front, saying which files it
/// is for.
pub(super) fn rule_text(text: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Rule {
        paths: Option<serde_yaml_ng::Value>,
    }
    let Some((yaml, body)) = split_frontmatter(text) else {
        return text.to_owned();
    };
    let paths = serde_yaml_ng::from_str::<Rule>(yaml)
        .ok()
        .and_then(|rule| rule.paths)
        .map(|paths| match paths {
            serde_yaml_ng::Value::String(paths) => paths,
            serde_yaml_ng::Value::Sequence(paths) => paths
                .iter()
                .filter_map(serde_yaml_ng::Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        })
        .filter(|paths| !paths.is_empty());
    match paths {
        Some(paths) => format!("These rules apply only to files matching: {paths}\n\n{body}"),
        None => body.to_owned(),
    }
}
