use std::{fs, path::Path};

pub(super) fn validate(root: &Path) -> Result<(), String> {
    if fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(format!("capture_seed: {} is not empty", root.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_accepts_empty_roots_and_rejects_nonempty_roots_without_changing_them() {
        let scratch = tempfile::tempdir().expect("scratch directory is available");
        let existing_empty = scratch.path().join("existing-empty");
        fs::create_dir(&existing_empty).expect("empty root is created");
        let existing_nonempty = scratch.path().join("existing-nonempty");
        fs::create_dir(&existing_nonempty).expect("non-empty root is created");
        fs::write(existing_nonempty.join("preserve-me"), b"existing data")
            .expect("fixture data is written");

        assert!(validate(&existing_empty).is_ok());
        assert!(validate(&scratch.path().join("new-root")).is_ok());
        assert!(validate(&existing_nonempty).is_err());
        assert_eq!(
            fs::read(existing_nonempty.join("preserve-me")).expect("existing fixture stays intact"),
            b"existing data"
        );
    }
}
