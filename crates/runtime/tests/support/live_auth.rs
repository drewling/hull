use std::{fs, io, path::Path};

/// Copies saved provider metadata into disposable test data and shares its OAuth refresh locks.
///
/// OAuth credentials remain in the current user's Keychain. A live test may refresh and rotate
/// the referenced credential, so the disposable Runtime must serialize with other Hull processes
/// using the same saved data directory's lock root. The metadata copy is restricted to the current
/// user on Unix.
pub fn copy_saved_oauth_metadata(source: &Path, destination: &Path) -> io::Result<()> {
    if !source.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "saved OAuth data directory must be absolute",
        ));
    }
    for name in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(source.join(name), destination.join(name))?;
    }
    restrict_auth_metadata(destination)?;
    share_oauth_refresh_locks(source, destination)?;
    Ok(())
}

#[cfg(unix)]
fn share_oauth_refresh_locks(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;

    let lock_root = source.join("oauth-refresh-locks");
    fs::create_dir_all(&lock_root)?;
    symlink(lock_root, destination.join("oauth-refresh-locks"))
}

#[cfg(not(unix))]
fn share_oauth_refresh_locks(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "live OAuth acceptance requires shared Unix refresh locks",
    ))
}

#[cfg(unix)]
fn restrict_auth_metadata(destination: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(
        destination.join("provider-auth.json"),
        fs::Permissions::from_mode(0o600),
    )
}

#[cfg(not(unix))]
fn restrict_auth_metadata(_destination: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::copy_saved_oauth_metadata;
    use std::{fs, path::Path};

    #[test]
    fn disposable_oauth_metadata_resolves_profile_lock_in_saved_data_root() {
        let saved = tempfile::tempdir().unwrap();
        let disposable = tempfile::tempdir().unwrap();
        fs::write(saved.path().join("provider-routes.json"), b"{}\n").unwrap();
        fs::write(saved.path().join("provider-auth.json"), b"{}\n").unwrap();
        assert!(!saved.path().join("oauth-refresh-locks").exists());

        copy_saved_oauth_metadata(saved.path(), disposable.path()).unwrap();

        let saved_lock_root = saved.path().join("oauth-refresh-locks");
        let disposable_lock_root = disposable.path().join("oauth-refresh-locks");
        assert!(saved_lock_root.is_dir());
        assert_eq!(
            fs::canonicalize(&saved_lock_root).unwrap(),
            fs::canonicalize(&disposable_lock_root).unwrap()
        );

        let profile_lock = Path::new("anthropic").join(format!("{}.lock", "a".repeat(64)));
        let saved_lock = saved_lock_root.join(&profile_lock);
        let disposable_lock = disposable_lock_root.join(profile_lock);
        fs::create_dir_all(saved_lock.parent().unwrap()).unwrap();
        fs::write(&saved_lock, b"").unwrap();
        assert_eq!(
            fs::canonicalize(saved_lock).unwrap(),
            fs::canonicalize(disposable_lock).unwrap()
        );
    }
}
