//! Where a slash command or skill comes from, shared by the composer suggestions and the palette.

use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

/// Higher scores appear first. Search only ranks visible entries, never resolves an invocation.
pub(crate) fn command_score(name: &str, description: &str, query: &str) -> Option<i32> {
    let query = query.trim().trim_start_matches('/').to_lowercase();
    let query = query.as_str();
    if query.is_empty() {
        return Some(0);
    }
    let name = name.to_lowercase();
    if name == query {
        return Some(500);
    }
    if name.starts_with(query) {
        return Some(400);
    }
    let description = description.to_lowercase();
    let separator = |c: char| !c.is_alphanumeric();
    let mut score = None;
    for word in query.split(separator).filter(|word| !word.is_empty()) {
        let rank = if name.contains(word) {
            300
        } else if description.contains(word) {
            200
        } else if word.chars().count() >= 5
            && name
                .split(separator)
                .chain(description.split(separator))
                .any(|part| one_typo(word, part))
        {
            100
        } else {
            return None;
        };
        score = Some(score.unwrap_or(rank).min(rank));
    }
    score
}

fn one_typo(word: &str, candidate: &str) -> bool {
    let mut a = word.chars();
    let mut b = candidate.chars();
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) => {
                return a.as_str() == b.as_str()
                    || a.as_str().strip_prefix(y) == Some(b.as_str())
                    || b.as_str().strip_prefix(x) == Some(a.as_str())
                    || (a.next() == Some(y) && b.next() == Some(x) && a.as_str() == b.as_str());
            }
            _ => return a.as_str().is_empty() && b.as_str().is_empty(),
        }
    }
}

/// Kind and scope of a definition, in the order both surfaces list them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandOrigin {
    ProjectCommand,
    UserCommand,
    ProjectSkill,
    UserSkill,
    HullSkill,
    BuiltIn,
}

impl CommandOrigin {
    pub(crate) const ORDER: [Self; 6] = [
        Self::ProjectCommand,
        Self::UserCommand,
        Self::ProjectSkill,
        Self::UserSkill,
        Self::HullSkill,
        Self::BuiltIn,
    ];

    pub(crate) fn of(entry: &CommandEntry) -> Self {
        match (entry.kind, entry.scope) {
            (CommandKind::BuiltIn, _) => Self::BuiltIn,
            (CommandKind::Custom, Some(CommandScope::Project)) => Self::ProjectCommand,
            (CommandKind::Custom, _) => Self::UserCommand,
            (CommandKind::Skill, Some(CommandScope::Project)) => Self::ProjectSkill,
            (CommandKind::Skill, Some(CommandScope::User)) => Self::UserSkill,
            (CommandKind::Skill, None) => Self::HullSkill,
        }
    }

    /// Group heading, such as `Project commands`.
    pub(crate) fn heading(self) -> &'static str {
        match self {
            Self::ProjectCommand => "Project commands",
            Self::UserCommand => "User commands",
            Self::ProjectSkill => "Project skills",
            Self::UserSkill => "User skills",
            Self::HullSkill => "Hull skills",
            Self::BuiltIn => "Built in",
        }
    }

    /// Per-row source, such as `Project command`.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ProjectCommand => "Project command",
            Self::UserCommand => "User command",
            Self::ProjectSkill => "Project skill",
            Self::UserSkill => "User skill",
            Self::HullSkill => "Hull skill",
            Self::BuiltIn => "Built in",
        }
    }
}

/// Tells the user that this definition won the name over others.
pub(crate) fn other_definitions_hint(entry: &CommandEntry) -> Option<String> {
    match entry.shadowed_sources.len() {
        0 => None,
        1 => Some("Also defined in 1 other place".to_owned()),
        count => Some(format!("Also defined in {count} other places")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_search_ranks_names_before_task_words_and_typos() {
        let score = |query| command_score("aside", "Drive a web-browser checkout", query);
        assert!(score("aside") > score("asi"));
        assert_eq!(score("/ASI"), score("asi"));
        assert!(score("asi") > score("browser"));
        assert_eq!(score("checkout-web"), score("web checkout"));
        assert!(score("browser") > score("broswer"));
        assert!(score("broswer").is_some() && score("brower").is_some());
        assert!(score("brother").is_none() && score("web tax").is_none());
    }

    #[test]
    fn project_command_wins_over_user_command_and_skill() {
        use hull_runtime::{commands::CommandRegistry, skills::SkillRegistry};
        use std::fs;

        let project = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        for root in [project.path(), user.path()] {
            let commands = root.join(".agents/commands");
            fs::create_dir_all(&commands).unwrap();
            fs::write(commands.join("inspect.md"), "Inspect the changes").unwrap();
        }
        let skill = project.path().join(".agents/skills/inspect");
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            "---\nname: inspect\ndescription: Inspect a project.\n---\nInspect",
        )
        .unwrap();
        let project_root = fs::canonicalize(project.path()).unwrap();
        let project = Some(project_root.as_path());
        let user = Some(user.path());
        let skills = SkillRegistry::discover(project, user);
        let commands = CommandRegistry::discover(project, user, &skills);
        let winner = commands
            .entries()
            .iter()
            .find(|e| e.name == "inspect")
            .unwrap();
        assert_eq!(CommandOrigin::of(winner), CommandOrigin::ProjectCommand);
        assert_eq!(
            other_definitions_hint(winner).as_deref(),
            Some("Also defined in 2 other places")
        );
    }
}
