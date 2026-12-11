use super::{FINDER_METADATA, git_object_sha};
use crate::{
    RuntimeError,
    project_root::windows::{open_directory, open_project_path, reject_reparse},
    skills::discovery::github::VerifiedSkillPackage,
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct ManifestFile {
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) sha256: [u8; 32],
}

pub(super) fn manifest(package: &VerifiedSkillPackage) -> Vec<ManifestFile> {
    package
        .files
        .iter()
        .map(|file| ManifestFile {
            path: file.relative_path.clone(),
            size: file.bytes.len() as u64,
            sha256: Sha256::digest(&file.bytes).into(),
        })
        .collect()
}

pub(super) fn matches_manifest(
    directory: &Path,
    manifest: &[ManifestFile],
) -> Result<bool, RuntimeError> {
    matches_manifest_impl(directory, manifest, false)
}

/// For a cleanup interrupted after some files were deleted. Every remaining file
/// must still match the journal, and no unlisted path may be present.
pub(super) fn matches_manifest_subset(
    directory: &Path,
    manifest: &[ManifestFile],
) -> Result<bool, RuntimeError> {
    matches_manifest_impl(directory, manifest, true)
}

fn matches_manifest_impl(
    directory: &Path,
    manifest: &[ManifestFile],
    allow_missing: bool,
) -> Result<bool, RuntimeError> {
    let mut ancestors = open_project_path(directory)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    let root = ancestors
        .pop()
        .ok_or_else(|| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    let expected = manifest
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect::<HashMap<_, _>>();
    let directories = manifest
        .iter()
        .flat_map(|file| {
            let parts = file.path.split('/').collect::<Vec<_>>();
            (1..parts.len()).map(move |count| parts[..count].join("/"))
        })
        .collect::<HashSet<_>>();
    let mut observed = HashSet::new();
    let matches = walk_digests(
        &root,
        PathBuf::new(),
        &expected,
        &directories,
        &mut observed,
    )
    .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    Ok(matches && (allow_missing || observed.len() == expected.len()))
}

fn walk_digests(
    dir: &Dir,
    prefix: PathBuf,
    expected: &HashMap<&str, &ManifestFile>,
    directories: &HashSet<String>,
    observed: &mut HashSet<String>,
) -> io::Result<bool> {
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().as_bytes() == FINDER_METADATA {
            continue;
        }
        let name = name.to_str().ok_or(io::ErrorKind::InvalidData)?;
        let relative = prefix.join(name);
        let path = relative
            .to_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .replace('\\', "/");
        let metadata = dir.symlink_metadata(name)?;
        if metadata.is_dir() {
            if !directories.contains(&path) {
                return Ok(false);
            }
            let child = open_directory(dir, Path::new(name), false)?;
            if !walk_digests(&child, relative, expected, directories, observed)? {
                return Ok(false);
            }
        } else if metadata.is_file() {
            let Some(file) = expected.get(path.as_str()) else {
                return Ok(false);
            };
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            let opened = dir.open_with(name, &options)?.into_std();
            reject_reparse(opened.metadata()?)?;
            let mut bytes = Vec::new();
            opened.take(file.size + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != file.size
                || <[u8; 32]>::from(Sha256::digest(&bytes)) != file.sha256
            {
                return Ok(false);
            }
            observed.insert(path);
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Windows does not retain POSIX executable bits. The verified old Git package supplies
/// those bits, while this walk compares every installed path and its actual bytes.
pub(super) fn edited_windows(
    directory: &Path,
    package: &VerifiedSkillPackage,
    expected_tree_sha: &str,
) -> Result<bool, RuntimeError> {
    if package_tree_sha(package)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?
        .as_str()
        != expected_tree_sha
    {
        return Err(RuntimeError::SkillDefinitionChanged(
            directory.to_path_buf(),
        ));
    }
    let mut ancestors = open_project_path(directory)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    let root = ancestors
        .pop()
        .ok_or_else(|| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    edited_windows_dir(&root, package, expected_tree_sha, directory)
}

pub(super) fn edited_windows_dir(
    root: &Dir,
    package: &VerifiedSkillPackage,
    expected_tree_sha: &str,
    directory: &Path,
) -> Result<bool, RuntimeError> {
    if package_tree_sha(package)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?
        .as_str()
        != expected_tree_sha
    {
        return Err(RuntimeError::SkillDefinitionChanged(
            directory.to_path_buf(),
        ));
    }
    let expected = package
        .files
        .iter()
        .map(|file| (file.relative_path.as_str(), file.bytes.as_slice()))
        .collect::<HashMap<_, _>>();
    let expected_directories = package
        .files
        .iter()
        .flat_map(|file| {
            let parts = file.relative_path.split('/').collect::<Vec<_>>();
            (1..parts.len()).map(move |count| parts[..count].join("/"))
        })
        .collect::<HashSet<_>>();
    let mut observed = HashSet::new();
    let matches = walk(
        root,
        PathBuf::new(),
        &expected,
        &expected_directories,
        &mut observed,
    )
    .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    Ok(!matches || observed.len() != expected.len())
}

fn walk(
    dir: &Dir,
    prefix: PathBuf,
    expected: &HashMap<&str, &[u8]>,
    expected_directories: &HashSet<String>,
    observed: &mut HashSet<String>,
) -> io::Result<bool> {
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().as_bytes() == FINDER_METADATA {
            continue;
        }
        let name = name.to_str().ok_or(io::ErrorKind::InvalidData)?;
        let relative = prefix.join(name);
        let path = relative
            .to_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .replace('\\', "/");
        let metadata = dir.symlink_metadata(name)?;
        if metadata.is_dir() {
            if !expected_directories.contains(&path) {
                return Ok(false);
            }
            let child = open_directory(dir, Path::new(name), false)?;
            if !walk(&child, relative, expected, expected_directories, observed)? {
                return Ok(false);
            }
        } else if metadata.is_file() {
            let Some(bytes) = expected.get(path.as_str()) else {
                return Ok(false);
            };
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            let file = dir.open_with(name, &options)?.into_std();
            reject_reparse(file.metadata()?)?;
            let mut actual = Vec::new();
            file.take((*bytes).len() as u64 + 1)
                .read_to_end(&mut actual)?;
            if actual != *bytes {
                return Ok(false);
            }
            observed.insert(path);
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Computes the Git tree from the authenticated package, including 100755 entries.
/// This is also useful when a cached manifest is read back after a restart.
pub(super) fn package_tree_sha(package: &VerifiedSkillPackage) -> io::Result<String> {
    #[derive(Default)]
    struct Node {
        files: BTreeMap<String, (bool, Vec<u8>)>,
        directories: BTreeMap<String, Node>,
    }
    fn tree(node: &Node) -> Option<sha1_smol::Digest> {
        let mut entries = Vec::new();
        for (name, (executable, bytes)) in &node.files {
            entries.push((
                name.as_bytes().to_vec(),
                if *executable { "100755" } else { "100644" },
                git_object_sha("blob", bytes),
            ));
        }
        for (name, child) in &node.directories {
            if let Some(sha) = tree(child) {
                let mut sort = name.as_bytes().to_vec();
                sort.push(b'/');
                entries.push((sort, "40000", sha));
            }
        }
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        if entries.is_empty() {
            return None;
        }
        let mut body = Vec::new();
        for (mut name, mode, sha) in entries {
            if mode == "40000" {
                name.pop();
            }
            body.extend_from_slice(mode.as_bytes());
            body.push(b' ');
            body.extend_from_slice(&name);
            body.push(0);
            body.extend_from_slice(&sha.bytes());
        }
        Some(git_object_sha("tree", &body))
    }
    let mut root = Node::default();
    for file in &package.files {
        let mut parts = file.relative_path.split('/').peekable();
        let mut node = &mut root;
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                node = node.directories.entry(part.to_owned()).or_default();
            } else if node
                .files
                .insert(part.to_owned(), (file.executable, file.bytes.clone()))
                .is_some()
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }
    tree(&root)
        .map(|sha| sha.to_string())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::discovery::install::PackageFile;
    use std::fs;

    fn package() -> VerifiedSkillPackage {
        VerifiedSkillPackage {
            files: vec![
                PackageFile {
                    relative_path: "SKILL.md".into(),
                    bytes: b"skill".to_vec(),
                    executable: false,
                },
                PackageFile {
                    relative_path: "bin/run.sh".into(),
                    bytes: b"run".to_vec(),
                    executable: true,
                },
            ],
        }
    }

    #[test]
    fn executable_mode_is_part_of_the_trusted_tree() {
        let mut package = package();
        let executable = package_tree_sha(&package).unwrap();
        package.files[1].executable = false;
        assert_ne!(executable, package_tree_sha(&package).unwrap());
    }

    #[test]
    fn edits_extra_paths_and_case_aliases_are_detected() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("skill");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("SKILL.md"), b"skill").unwrap();
        fs::write(root.join("bin/run.sh"), b"run").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let package = package();
        let tree = package_tree_sha(&package).unwrap();
        assert!(!edited_windows(&root, &package, &tree).unwrap());
        fs::write(root.join("SKILL.md"), b"edited").unwrap();
        assert!(edited_windows(&root, &package, &tree).unwrap());
        fs::write(root.join("SKILL.md"), b"skill").unwrap();
        fs::create_dir(root.join("extra")).unwrap();
        assert!(edited_windows(&root, &package, &tree).unwrap());
        fs::remove_dir(root.join("extra")).unwrap();
        fs::rename(root.join("SKILL.md"), root.join("skill.md")).unwrap();
        assert!(edited_windows(&root, &package, &tree).unwrap());
    }
}
