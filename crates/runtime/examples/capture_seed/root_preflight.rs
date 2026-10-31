use std::{fs, path::Path};

pub(super) fn validate(root: &Path, require_nonexistent: bool) -> Result<(), String> {
    if require_nonexistent && root.exists() {
        return Err(format!(
            "capture_seed: {} must not already exist for --loop-stop-retry-fixture",
            root.display()
        ));
    }
    if fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(format!("capture_seed: {} is not empty", root.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_seed_requires_a_nonexistent_root_without_changing_other_fixtures() {
        let scratch = tempfile::tempdir().expect("scratch directory is available");
        let existing_empty = scratch.path().join("existing-empty");
        fs::create_dir(&existing_empty).expect("empty root is created");
        let existing_nonempty = scratch.path().join("existing-nonempty");
        fs::create_dir(&existing_nonempty).expect("non-empty root is created");
        fs::write(existing_nonempty.join("preserve-me"), b"existing data")
            .expect("fixture data is written");

        assert!(validate(&existing_empty, true).is_err());
        assert!(validate(&existing_empty, false).is_ok());
        assert!(validate(&scratch.path().join("new-root"), true).is_ok());
        assert!(validate(&existing_nonempty, true).is_err());
        assert!(validate(&existing_nonempty, false).is_err());
    }
}
