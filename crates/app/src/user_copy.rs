//! Guards the plain-words rule: user-facing strings never use Hull's internal vocabulary.

#[cfg(test)]
mod tests {
    /// Views and presenters that write text a person reads. Add a file here when it gains copy.
    const USER_COPY_FILES: [(&str, &str); 8] = [
        (
            "settings_view/providers.rs",
            include_str!("settings_view/providers.rs"),
        ),
        (
            "seat_view/provider_recovery.rs",
            include_str!("seat_view/provider_recovery.rs"),
        ),
        (
            "runtime_data/bootstrap/new_work.rs",
            include_str!("runtime_data/bootstrap/new_work.rs"),
        ),
        (
            "runtime_data/bootstrap/provider_routes.rs",
            include_str!("runtime_data/bootstrap/provider_routes.rs"),
        ),
        (
            "runtime_data/bootstrap/model_picker/choices.rs",
            include_str!("runtime_data/bootstrap/model_picker/choices.rs"),
        ),
        (
            "runtime_data/bootstrap/runtime_host.rs",
            include_str!("runtime_data/bootstrap/runtime_host.rs"),
        ),
        (
            "shell/project_active_work_rendering.rs",
            include_str!("shell/project_active_work_rendering.rs"),
        ),
        (
            "shell/project_home_rendering.rs",
            include_str!("shell/project_home_rendering.rs"),
        ),
    ];
    const INTERNAL_WORDS: [&str; 6] = [
        "route",
        "queue",
        "driver",
        "executor",
        "obligation",
        "admission",
    ];

    /// Sentences only: ids, file names and sentinels have no space, and logs or `expect` reasons
    /// are for developers.
    fn user_sentences(source: &str) -> Vec<&str> {
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        production
            .lines()
            .filter(|line| {
                let line = line.trim_start();
                !line.starts_with("//")
                    && !["tracing::", "reason =", ".expect(", "debug_selector"]
                        .iter()
                        .any(|developer_text| line.contains(developer_text))
            })
            .flat_map(|line| line.split('"').skip(1).step_by(2))
            .filter(|literal| literal.contains(' '))
            .collect()
    }

    #[test]
    fn user_facing_copy_has_no_internal_vocabulary() {
        let offenders: Vec<String> = USER_COPY_FILES
            .iter()
            .flat_map(|(file, source)| {
                user_sentences(source)
                    .into_iter()
                    .filter(|sentence| {
                        let lowered = sentence.to_lowercase();
                        INTERNAL_WORDS.iter().any(|word| lowered.contains(word))
                    })
                    .map(move |sentence| format!("{file}: {sentence}"))
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "internal words in user copy:\n{}",
            offenders.join("\n")
        );
    }
}
