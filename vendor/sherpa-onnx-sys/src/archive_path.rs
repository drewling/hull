use std::fs;
use std::io;
use std::path::Path;

pub(crate) fn same_existing_path(left: &Path, right: &Path) -> io::Result<bool> {
    Ok(fs::canonicalize(left)? == fs::canonicalize(right)?)
}

#[cfg(test)]
mod tests {
    use super::same_existing_path;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let count = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sherpa-archive-path-{}-{nonce}-{count}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create temporary test directory");
        path
    }

    #[test]
    fn identifies_the_same_archive_path() {
        let root = temp_dir();
        let archive = root.join("archive.tar.bz2");
        fs::write(&archive, b"archive").expect("create archive");

        assert!(same_existing_path(&archive, &archive).expect("compare archive path"));

        fs::remove_dir_all(root).expect("remove temporary test directory");
    }

    #[cfg(unix)]
    #[test]
    fn identifies_archive_paths_through_directory_symlink_aliases() {
        let root = temp_dir();
        let cache_dir = root.join("cache");
        let cache_alias = root.join("cache-alias");
        fs::create_dir(&cache_dir).expect("create cache directory");
        std::os::unix::fs::symlink(&cache_dir, &cache_alias).expect("create cache alias");

        let cache_archive = cache_dir.join("archive.tar.bz2");
        let caller_archive = cache_alias.join("archive.tar.bz2");
        fs::write(&cache_archive, b"archive").expect("create archive");

        assert!(
            same_existing_path(&caller_archive, &cache_archive)
                .expect("compare aliased archive paths")
        );

        fs::remove_dir_all(root).expect("remove temporary test directory");
    }
}
