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

    fn entry(kind: CommandKind, scope: Option<CommandScope>, shadowed: usize) -> CommandEntry {
        CommandEntry {
            name: "review".into(),
            description: String::new(),
            source: None,
            kind,
            scope,
            shadowed_sources: vec!["other".into(); shadowed],
        }
    }

    #[test]
    fn origin_follows_kind_and_scope_and_hint_counts_the_losing_definitions() {
        let project = entry(CommandKind::Custom, Some(CommandScope::Project), 1);
        assert_eq!(CommandOrigin::of(&project), CommandOrigin::ProjectCommand);
        assert_eq!(
            other_definitions_hint(&project).as_deref(),
            Some("Also defined in 1 other place")
        );
        let skill = entry(CommandKind::Skill, Some(CommandScope::User), 2);
        assert_eq!(CommandOrigin::of(&skill), CommandOrigin::UserSkill);
        assert_eq!(
            other_definitions_hint(&skill).as_deref(),
            Some("Also defined in 2 other places")
        );
        assert_eq!(
            other_definitions_hint(&entry(CommandKind::BuiltIn, None, 0)),
            None
        );
    }
}
