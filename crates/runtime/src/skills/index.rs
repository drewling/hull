use std::fmt::Write as _;

use super::{
    MAX_INDEX_BYTES, MAX_SKILL_LIST_ENTRIES, SkillDiagnosticKind, SkillListEntry, SkillListPage,
    SkillRegistry, SkillScope,
};

impl SkillRegistry {
    /// Returns bounded metadata for skills that permit model invocation.
    #[must_use]
    pub fn list(&self) -> SkillListPage {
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

    /// Returns the bounded metadata-only index supplied to the model.
    #[must_use]
    pub fn model_index(&self) -> String {
        let mut index = String::from(
            "Available skills. When the user names one, as `/name` or just its name in a sentence (\"through aside\"), load it with the skill tool first and follow it. Use skill without a name to list metadata:\n",
        );
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .chain(
                self.entries
                    .iter()
                    .filter(|entry| entry.scope != SkillScope::BuiltIn),
            )
            .filter(|entry| !entry.disable_model_invocation)
            .collect();
        // A skill the user names must be matchable, so descriptions are written only while the
        // remaining names still fit. ponytail: 64 bytes is room for the omitted-count line.
        let budget = MAX_INDEX_BYTES - 64;
        let mut names_left: usize = entries.iter().map(|entry| entry.name.len() + 3).sum();
        let mut omitted = 0;
        for entry in entries {
            let name_only = format!("- {}\n", entry.name);
            names_left -= name_only.len();
            let line = format!("- {}: {}\n", entry.name, entry.description);
            if index.len() + line.len() + names_left <= budget {
                index.push_str(&line);
            } else if index.len() + name_only.len() <= budget {
                index.push_str(&name_only);
            } else {
                omitted += 1;
            }
        }
        if omitted > 0 {
            // Formatting into a String cannot fail.
            let _format_result = writeln!(
                index,
                "- {omitted} additional skills omitted from this index."
            );
        }
        let mut diagnostics_omitted = 0;
        let mut wrote_diagnostic_heading = false;
        for diagnostic in self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == SkillDiagnosticKind::Definition)
        {
            let line = format!(
                "- Skill definition at {}: {}\n",
                diagnostic.source.display(),
                diagnostic.message
            );
            let heading = if wrote_diagnostic_heading {
                ""
            } else {
                "\nSkill definition issues:\n"
            };
            if index.len().saturating_add(heading.len() + line.len()) > MAX_INDEX_BYTES {
                diagnostics_omitted += 1;
                continue;
            }
            index.push_str(heading);
            index.push_str(&line);
            wrote_diagnostic_heading = true;
        }
        if diagnostics_omitted > 0 {
            let line =
                format!("- {diagnostics_omitted} additional skill definition issues omitted.\n");
            if index.len().saturating_add(line.len()) <= MAX_INDEX_BYTES {
                index.push_str(&line);
            }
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
