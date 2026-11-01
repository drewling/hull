use crate::RuntimeError;
use hull_core::ProjectRelativePath;
use std::path::{Path, PathBuf};

pub(super) async fn resolve_project_working_directory(
    root: &Path,
    selected: Option<&ProjectRelativePath>,
) -> Result<PathBuf, RuntimeError> {
    let root = tokio::fs::canonicalize(root)
        .await
        .map_err(super::context_source_error)?;
    let candidate = selected.map_or_else(|| root.clone(), |path| root.join(path.as_str()));
    let directory = tokio::fs::canonicalize(candidate)
        .await
        .map_err(super::context_source_error)?;
    if !directory.starts_with(&root) || !directory.is_dir() {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(directory)
}

pub(super) fn project_instruction_directories(
    root: &Path,
    effective: &Path,
) -> Result<Vec<PathBuf>, RuntimeError> {
    let relative = effective
        .strip_prefix(root)
        .map_err(|_| RuntimeError::ContextSourceUnavailable)?;
    let mut directories = vec![root.to_path_buf()];
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        directories.push(current.clone());
    }
    Ok(directories)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nested_directory_must_resolve_inside_project_and_be_a_directory() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        tokio::fs::create_dir(root.path().join("inside"))
            .await
            .unwrap();
        tokio::fs::write(root.path().join("file"), "not a directory")
            .await
            .unwrap();

        let inside = ProjectRelativePath::new("inside").unwrap();
        assert!(
            resolve_project_working_directory(root.path(), Some(&inside))
                .await
                .unwrap()
                .starts_with(root.path())
        );
        let file = ProjectRelativePath::new("file").unwrap();
        assert!(matches!(
            resolve_project_working_directory(root.path(), Some(&file)).await,
            Err(RuntimeError::ContextSourceUnavailable)
        ));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
            let escape = ProjectRelativePath::new("escape").unwrap();
            assert!(matches!(
                resolve_project_working_directory(root.path(), Some(&escape)).await,
                Err(RuntimeError::ContextSourceUnavailable)
            ));
        }
    }

    #[test]
    fn instruction_directory_chain_includes_only_root_through_effective_directory() {
        let root = Path::new("/project");
        let effective = root.join("src").join("module");
        assert_eq!(
            project_instruction_directories(root, &effective).unwrap(),
            [root.to_path_buf(), root.join("src"), effective]
        );
        assert!(matches!(
            project_instruction_directories(root, Path::new("/outside")),
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }
}
