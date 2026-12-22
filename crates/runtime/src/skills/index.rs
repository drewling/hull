use super::{
    MAX_MODEL_SKILL_INDEX_BYTES, MAX_SKILL_LIST_ENTRIES, MAX_SKILL_SEARCH_ENTRIES,
    SkillDiagnosticKind, SkillListEntry, SkillListPage, SkillRegistry, SkillScope,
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

    /// Returns a bounded metadata index supplied to the model. Larger catalogs remain searchable
    /// with the skill tool.
    #[must_use]
    pub fn model_index(&self) -> String {
        const ON_DEMAND_NOTICE: &str =
            "Installed skill metadata is available on demand through skill query.\n";
        let base = String::from(
            "Skills are available through the skill tool. Load and follow a skill the user names (including `/name`). For a task that may need an installed skill, call skill with query before guessing, then load the exact matching name. Omit name and query to browse pages. Skip weak matches and avoid guessing between ambiguous choices.\n",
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
    pub fn search(&self, query: &str) -> Vec<SkillListEntry> {
        let words = query
            .split(|character: char| {
                !character.is_alphanumeric() && character != '_' && character != '-'
            })
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if words.is_empty() {
            return Vec::new();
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
        matches
            .into_iter()
            .take(MAX_SKILL_SEARCH_ENTRIES)
            .map(|(_, entry)| SkillListEntry {
                name: entry.name.clone(),
                description: entry
                    .description
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                scope: entry.scope,
            })
            .collect()
    }
}
