use super::{
    MAX_MODEL_SKILL_INDEX_BYTES, MAX_SKILL_LIST_ENTRIES, SkillDiagnosticKind, SkillListEntry,
    SkillListPage, SkillMetadata, SkillRegistry, SkillScope,
};

impl SkillRegistry {
    /// Returns one bounded page of metadata for skills that permit model invocation, starting
    /// `offset` skills in.
    #[must_use]
    pub fn list(&self, offset: usize) -> SkillListPage {
        self.page(self.model_entries(), offset)
    }

    fn model_entries(&self) -> impl Iterator<Item = &SkillMetadata> {
        self.entries
            .iter()
            .filter(|entry| entry.scope == SkillScope::BuiltIn)
            .chain(
                self.entries
                    .iter()
                    .filter(|entry| entry.scope != SkillScope::BuiltIn),
            )
            .filter(|entry| !entry.disable_model_invocation)
    }

    fn page<'a>(
        &self,
        source: impl Iterator<Item = &'a SkillMetadata>,
        offset: usize,
    ) -> SkillListPage {
        let mut remaining = source.skip(offset);
        let entries = remaining
            .by_ref()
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

        SkillListPage {
            entries,
            omitted: remaining.count(),
            discovery_incomplete,
        }
    }

    /// Returns a bounded metadata index supplied to the model. Larger catalogs remain searchable
    /// with the skill tool.
    #[must_use]
    pub fn model_index(&self) -> String {
        const INTRODUCTION: &str = "Use the skill tool to load and follow skills the user names (including `/name`) or that clearly fit the task. Reuse loaded instructions. Avoid guessing between ambiguous matches.";
        const NOTICE: &str = "More skills are available on demand. Search with skill query before searching files for unfamiliar procedures or references.\n";
        let mut index = format!("{INTRODUCTION}\n");
        let mut builtins_end = index.len();
        for entry in self.model_entries() {
            let line = format!("- {}: {}\n", entry.name, entry.description);
            if index.len() + line.len() + NOTICE.len() > MAX_MODEL_SKILL_INDEX_BYTES {
                index.truncate(builtins_end);
                index.push_str(NOTICE);
                break;
            }
            index.push_str(&line);
            if entry.scope == SkillScope::BuiltIn {
                builtins_end = index.len();
            }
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
            return self.page(std::iter::empty(), offset);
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
        self.page(matches.into_iter().map(|(_, entry)| entry), offset)
    }
}
