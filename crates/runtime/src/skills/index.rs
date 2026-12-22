use super::{
    MAX_MODEL_SKILL_INDEX_BYTES, MAX_SKILL_LIST_ENTRIES, SkillDiagnosticKind, SkillListEntry,
    SkillListPage, SkillMetadata, SkillRegistry, SkillScope,
};

impl SkillRegistry {
    /// Returns one bounded page of metadata for skills that permit model invocation, starting
    /// `offset` skills in.
    #[must_use]
    pub fn list(&self, offset: usize) -> SkillListPage {
        let entries = self
            .entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .chain(
                self.entries
                    .iter()
                    .filter(|entry| entry.scope != SkillScope::BuiltIn),
            )
            .filter(|entry| !entry.disable_model_invocation)
            .collect::<Vec<_>>();
        self.page(&entries, offset)
    }

    fn page(&self, source: &[&SkillMetadata], offset: usize) -> SkillListPage {
        let entries = source
            .iter()
            .skip(offset)
            .take(MAX_SKILL_LIST_ENTRIES)
            .map(|entry| {
                let description = entry
                    .description
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                SkillListEntry {
                    name: entry.name.clone(),
                    description,
                    scope: entry.scope,
                }
            })
            .collect::<Vec<_>>();

        let discovery_incomplete = self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery);

        let omitted = source.len().saturating_sub(offset + entries.len());
        SkillListPage {
            entries,
            omitted,
            discovery_incomplete,
        }
    }

    /// Returns a bounded metadata index supplied to the model. Larger catalogs remain searchable
    /// with the skill tool.
    #[must_use]
    pub fn model_index(&self) -> String {
        const ON_DEMAND_NOTICE: &str =
            "Installed skill metadata is available on demand through skill query.\n";
        let base = String::from(
            "Skills are available with skill. Load a user-named skill. Before searching files for unfamiliar procedures or references, use skill with query, then load the exact match. Reuse loaded material. Browse with neither name nor query.\n",
        );
        let mut builtins = String::new();
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .filter(|entry| !entry.disable_model_invocation)
        {
            let line = format!("- {}: {}\n", entry.name, entry.description);
            if base.len() + builtins.len() + line.len() + ON_DEMAND_NOTICE.len()
                > MAX_MODEL_SKILL_INDEX_BYTES
            {
                return format!("{base}{builtins}{ON_DEMAND_NOTICE}");
            }
            builtins.push_str(&line);
        }
        let mut index = format!("{base}{builtins}");
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.scope != SkillScope::BuiltIn)
            .filter(|entry| !entry.disable_model_invocation)
        {
            let line = format!("- {}: {}\n", entry.name, entry.description);
            if index.len() + line.len() + ON_DEMAND_NOTICE.len() > MAX_MODEL_SKILL_INDEX_BYTES {
                return format!("{base}{builtins}{ON_DEMAND_NOTICE}");
            }
            index.push_str(&line);
        }
        index
    }

    /// Returns the best metadata matches for an on-demand natural-language search.
    #[must_use]
    pub fn search(&self, query: &str, offset: usize) -> SkillListPage {
        let words = query
            .split(|character: char| {
                !character.is_alphanumeric() && character != '_' && character != '-'
            })
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if words.is_empty() {
            return self.page(&[], offset);
        }
        let query = query.trim().to_lowercase();
        let mut matches = self
            .entries
            .iter()
            .filter(|entry| !entry.disable_model_invocation)
            .filter_map(|entry| {
                let name = entry.name.to_lowercase();
                let description = entry.description.to_lowercase();
                let score = usize::from(name == query) * 100
                    + words.iter().fold(0usize, |score, word| {
                        score
                            + usize::from(name.contains(word)) * 2
                            + usize::from(description.contains(word))
                    });
                (score > 0).then_some((score, entry))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| left.name.cmp(&right.name))
        });
        let entries = matches
            .into_iter()
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>();
        self.page(&entries, offset)
    }
}
