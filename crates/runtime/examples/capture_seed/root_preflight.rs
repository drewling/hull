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


}
