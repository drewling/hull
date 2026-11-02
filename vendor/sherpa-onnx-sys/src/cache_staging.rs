use std::fs;
use std::io;
use std::path::Path;

pub(crate) fn prune_stale_staging_dirs(
    extracted_root: &Path,
    archive_stem: &str,
) -> io::Result<()> {
    let prefix = format!(".{archive_stem}.staging-");

    for entry in fs::read_dir(extracted_root)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        let Some(pid) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        if pid.is_empty() || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }

        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::prune_stale_staging_dirs;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sherpa-cache-staging-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create temporary test directory");
        path
    }

    #[test]
    fn prunes_only_numeric_matching_staging_directories() {
        let root = temp_dir();
        let stale = root.join(".archive.staging-12345");
        fs::create_dir_all(stale.join("nested")).expect("create stale staging tree");
        fs::create_dir(root.join(".archive.staging-not-a-pid"))
            .expect("create similarly named unrelated directory");
        fs::create_dir(root.join(".archive.staging-")).expect("create empty-suffix directory");
        fs::create_dir(root.join(".other.staging-12345"))
            .expect("create unrelated archive staging directory");
        fs::write(root.join(".archive.staging-456"), b"keep regular file")
            .expect("create similarly named regular file");

        #[cfg(unix)]
        {
            let target = root.join("symlink-target");
            fs::create_dir(&target).expect("create symlink target");
            let symlink = root.join(".archive.staging-789");
            std::os::unix::fs::symlink(&target, &symlink).expect("create staging symlink");
        }

        prune_stale_staging_dirs(&root, "archive").expect("prune stale staging directories");

        assert!(!stale.exists());
        assert!(root.join(".archive.staging-not-a-pid").is_dir());
        assert!(root.join(".archive.staging-").is_dir());
        assert!(root.join(".other.staging-12345").is_dir());
        assert!(root.join(".archive.staging-456").is_file());

        #[cfg(unix)]
        assert!(fs::symlink_metadata(root.join(".archive.staging-789"))
            .expect("read symlink metadata")
            .file_type()
            .is_symlink());

        fs::remove_dir_all(root).expect("remove temporary test directory");
    }
}
