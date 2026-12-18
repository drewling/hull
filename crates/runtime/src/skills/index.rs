use std::fmt::Write as _;

use super::{
    MAX_SKILL_LIST_ENTRIES, SkillDiagnosticKind, SkillListEntry, SkillListPage, SkillRegistry,
    SkillScope,
};

impl SkillRegistry {
    /// Returns one bounded page of metadata for skills that permit model invocation, starting
    /// `offset` skills in.
    #[must_use]
    pub fn list(&self, offset: usize) -> SkillListPage {
        let mut entries = Vec::new();
        let mut omitted = 0;
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .chain(
                self.entries
                    .iter()
                    .filter(|entry| entry.scope != SkillScope::BuiltIn),
            )
            .filter(|entry| !entry.disable_model_invocation)
            .skip(offset)
        {
            if entries.len() == MAX_SKILL_LIST_ENTRIES {
                omitted += 1;
                continue;
            }
            let description = entry
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            entries.push(SkillListEntry {
                name: entry.name.clone(),
                description,
                scope: entry.scope,
            });
        }

        let discovery_incomplete = self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery);

        SkillListPage {
            entries,
            omitted,
            discovery_incomplete,
        }
    }

    /// Returns the metadata-only index supplied to the model: every skill's name and description,
    /// so a task can match a skill even when the user forgets its name.
    #[must_use]
    pub fn model_index(&self) -> String {
        let mut index = String::from(
            "Available skills. Load and follow skills the user names (including `/name`) or whose descriptions clearly fit the task. Use the skill tool first. Skip weak matches and avoid guessing between ambiguous choices.\n",
        );
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .chain(
                self.entries
                    .iter()
                    .filter(|entry| entry.scope != SkillScope::BuiltIn),
            )
            .filter(|entry| !entry.disable_model_invocation)
        {
            // Formatting into a String cannot fail.
            let _format_result = writeln!(index, "- {}: {}", entry.name, entry.description);
        }
        let mut definition_issues = self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == SkillDiagnosticKind::Definition)
            .peekable();
        if definition_issues.peek().is_some() {
            index.push_str("\nSkill definition issues:\n");
        }
        for diagnostic in definition_issues {
            let _format_result = writeln!(
                index,
                "- Skill definition at {}: {}",
                diagnostic.source.display(),
                diagnostic.message
            );
        }
        if self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
        {
            index.push_str(
                "- Skill discovery is incomplete; additional skills may be missing. Treat this index as partial.\n",
            );
        }
        index
    }
}
