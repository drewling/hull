use std::fmt::Write as _;

use super::{
    MAX_INDEX_BYTES, MAX_INDEX_DESCRIPTION_CHARS, MAX_SKILL_LIST_DESCRIPTION_CHARS,
    MAX_SKILL_LIST_ENTRIES, SkillDiagnosticKind, SkillListEntry, SkillListPage, SkillRegistry,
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
                .join(" ")
                .chars()
                .take(MAX_SKILL_LIST_DESCRIPTION_CHARS)
                .collect();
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
            "Available skills. Use skill without a name to list metadata or pass a name to load one explicitly:\n",
        );
        let mut omitted = 0;
        for entry in &self.entries {
            if entry.disable_model_invocation {
                continue;
            }
            let description = entry
                .description
                .chars()
                .take(MAX_INDEX_DESCRIPTION_CHARS)
                .collect::<String>();
            let line = format!("- {}: {}\n", entry.name, description);
            if index.len().saturating_add(line.len()) > MAX_INDEX_BYTES {
                omitted += 1;
                continue;
            }
            index.push_str(&line);
        }
        if omitted > 0 {
            let _ = writeln!(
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
