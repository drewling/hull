//! Publishes the bundled Windows CLI while retaining existing destination files.

use super::{CLI_NAME, CliError, ErrorKind, Path, PathBuf, fs};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

pub(super) fn install_to_directory(source: &Path, bin_dir: &Path) -> Result<PathBuf, CliError> {
    let source_metadata = fs::symlink_metadata(source)
        .map_err(|error| CliError(format!("inspect bundled CLI {}: {error}", source.display())))?;
    if !source_metadata.file_type().is_file() {
        return Err(CliError(format!(
            "bundled CLI {} is not a regular file",
            source.display()
        )));
    }
    fs::create_dir_all(bin_dir)
        .map_err(|error| CliError(format!("create {}: {error}", bin_dir.display())))?;
    let target = bin_dir.join(CLI_NAME);
    if target_matches_source(source, &target)? {
        return Ok(target);
    }

    let mut input = File::open(source)
        .map_err(|error| CliError(format!("open bundled CLI {}: {error}", source.display())))?;
    let mut temporary = tempfile::NamedTempFile::new_in(bin_dir).map_err(|error| {
        CliError(format!(
            "create temporary CLI in {}: {error}",
            bin_dir.display()
        ))
    })?;
    let copied = io::copy(&mut input, temporary.as_file_mut())
        .map_err(|error| CliError(format!("copy bundled CLI: {error}")))?;
    temporary
        .as_file_mut()
        .flush()
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| CliError(format!("flush staged CLI: {error}")))?;
    if copied != source_metadata.len() {
        return Err(CliError(
            "the bundled CLI changed while it was copied".into(),
        ));
    }
    input
        .seek(SeekFrom::Start(0))
        .map_err(|error| CliError(format!("verify bundled CLI: {error}")))?;
    temporary
        .as_file_mut()
        .seek(SeekFrom::Start(0))
        .map_err(|error| CliError(format!("verify staged CLI: {error}")))?;
    if !same_file_contents(&mut input, temporary.as_file_mut())
        .map_err(|error| CliError(format!("verify staged CLI: {error}")))?
    {
        return Err(CliError(
            "the staged CLI does not match the bundled command".into(),
        ));
    }

    match temporary.persist_noclobber(&target) {
        Ok(_) => Ok(target),
        Err(error) => {
            if target_matches_source(source, &target)? {
                return Ok(target);
            }
            Err(CliError(format!(
                "publish {}: {}",
                target.display(),
                error.error
            )))
        }
    }
}

pub(super) fn target_matches_source(source: &Path, target: &Path) -> Result<bool, CliError> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_file() => {
            let mut source_file = File::open(source).map_err(|error| {
                CliError(format!("open bundled CLI {}: {error}", source.display()))
            })?;
            let mut target_file = File::open(target)
                .map_err(|error| CliError(format!("read {}: {error}", target.display())))?;
            let same = same_file_contents(&mut source_file, &mut target_file)
                .map_err(|error| CliError(format!("compare {}: {error}", target.display())))?;
            if same {
                Ok(true)
            } else {
                Err(existing_entry_error(target))
            }
        }
        Ok(_) => Err(existing_entry_error(target)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(CliError(format!("inspect {}: {error}", target.display()))),
    }
}

fn existing_entry_error(target: &Path) -> CliError {
    CliError(format!(
        "{} already exists and differs from the bundled CLI. Move it before installing Hull.",
        target.display()
    ))
}

fn same_file_contents(left: &mut File, right: &mut File) -> io::Result<bool> {
    let mut left_buffer = [0u8; 32 * 1024];
    let mut right_buffer = [0u8; 32 * 1024];
    loop {
        let left_read = left.read(&mut left_buffer)?;
        let right_read = right.read(&mut right_buffer)?;
        if left_read != right_read || left_buffer[..left_read] != right_buffer[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod windows_tests {
    use super::*;

    #[test]
    fn install_copies_complete_executable_and_is_idempotent() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("bundled-hull.exe");
        let bin_dir = directory.path().join("Hull/bin");
        let contents = (0..256 * 1024)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(&source, &contents).unwrap();

        let target = install_to_directory(&source, &bin_dir).unwrap();
        assert_eq!(target, bin_dir.join("hull.exe"));
        assert_eq!(fs::read(&target).unwrap(), contents);
        assert_eq!(install_to_directory(&source, &bin_dir).unwrap(), target);
    }

    #[test]
    fn install_reports_a_differing_existing_file_without_replacing_it() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("bundled-hull.exe");
        let bin_dir = directory.path().join("Hull/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(&source, b"bundled executable").unwrap();
        let target = bin_dir.join("hull.exe");
        fs::write(&target, b"user executable").unwrap();

        let error = install_to_directory(&source, &bin_dir).unwrap_err();
        assert!(error.to_string().contains("already exists and differs"));
        assert_eq!(fs::read(&target).unwrap(), b"user executable");
    }
}
