//! Where a slash command or skill comes from, shared by the composer suggestions and the palette.

use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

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
        let project = Some(project.path());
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
